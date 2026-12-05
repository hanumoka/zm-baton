//! One client connection: the handshake, then input, attach, resize, queries and shutdown.

use std::sync::Arc;

use futures_util::{SinkExt, StreamExt};
use timo_ipc::{BoxConn, Control, Frame, FrameCodec, PROTOCOL_VERSION};
use tokio::sync::Notify;
use tokio::sync::mpsc::UnboundedReceiver;
use tokio_util::codec::Framed;

use crate::restore::Step;
use crate::terminal::{Event, Terminal};

/// Output is sent in pieces this large or smaller.
const CHUNK: usize = 64 * 1024;

type Conn = Framed<BoxConn, FrameCodec>;

async fn send(conn: &mut Conn, control: Control) -> std::io::Result<()> {
    conn.send(Frame::Control(control)).await
}

async fn send_output(conn: &mut Conn, bytes: &[u8]) -> std::io::Result<()> {
    for piece in bytes.chunks(CHUNK) {
        conn.feed(Frame::Output(bytes::Bytes::copy_from_slice(piece)))
            .await?;
    }
    conn.flush().await
}

async fn next_event(events: &mut Option<UnboundedReceiver<Event>>) -> Option<Event> {
    match events {
        Some(events) => events.recv().await,
        None => std::future::pending().await,
    }
}

pub async fn handle(conn: BoxConn, terminal: Arc<Terminal>, stop: Arc<Notify>) {
    let mut conn = Framed::new(conn, FrameCodec::new());
    if handshake(&mut conn).await.is_err() {
        return;
    }
    let mut events: Option<UnboundedReceiver<Event>> = None;
    loop {
        tokio::select! {
            frame = conn.next() => {
                let frame = match frame {
                    Some(Ok(frame)) => frame,
                    _ => return,
                };
                let result = match frame {
                    Frame::Input(bytes) => {
                        terminal.input(&bytes);
                        Ok(())
                    }
                    Frame::Control(Control::Attach {}) => {
                        let attachment = terminal.attach();
                        let (record, shell_running) = (attachment.record, attachment.shell_running);
                        events = Some(attachment.events);
                        send_record(&mut conn, record, shell_running).await
                    }
                    Frame::Control(Control::Resize { cols, rows }) => {
                        terminal.resize(rows, cols);
                        Ok(())
                    }
                    Frame::Control(Control::Restart) => match terminal.restart() {
                        // Attached clients, this one too, get `ShellStarted` with the output.
                        Ok(true) => Ok(()),
                        // Already running: this client missed that it started.
                        Ok(false) => send(&mut conn, Control::ShellStarted).await,
                        Err(e) => {
                            send(&mut conn, Control::Error { message: format!("cannot start the shell: {e}") }).await
                        }
                    },
                    Frame::Control(Control::QueryPrograms) => {
                        let query = Arc::clone(&terminal);
                        let programs = tokio::task::spawn_blocking(move || query.running_programs())
                            .await
                            .unwrap_or(timo_ipc::Programs { known: false, programs: Vec::new() });
                        send(&mut conn, Control::Programs(programs)).await
                    }
                    Frame::Control(Control::Shutdown) => {
                        shutdown(&mut conn, &terminal).await;
                        stop.notify_one();
                        return;
                    }
                    // Unknown and unexpected messages are ignored, so newer clients still work.
                    _ => Ok(()),
                };
                if result.is_err() {
                    return;
                }
            }
            event = next_event(&mut events) => {
                let result = match event {
                    Some(Event::Output(bytes)) => send_output(&mut conn, &bytes).await,
                    Some(Event::ShellExited(code)) => send(&mut conn, Control::ShellExited { code }).await,
                    Some(Event::ShellStarted) => send(&mut conn, Control::ShellStarted).await,
                    None => {
                        events = None;
                        Ok(())
                    }
                };
                if result.is_err() {
                    return;
                }
            }
        }
    }
}

/// The answer to `Attach`: the record, then `Live`, then whether the shell has ended.
/// Events that came meanwhile wait in the client's queue and follow.
async fn send_record(
    conn: &mut Conn,
    record: crate::restore::Record,
    shell_running: bool,
) -> std::io::Result<()> {
    send(
        conn,
        Control::Attached {
            cols: record.cols,
            rows: record.rows,
        },
    )
    .await?;
    send_output(conn, &record.base).await?;
    for step in record.steps {
        match step {
            Step::Output(bytes) => send_output(conn, &bytes).await?,
            Step::Resize { rows, cols } => send(conn, Control::Resized { cols, rows }).await?,
        }
    }
    send(conn, Control::Live).await?;
    if !shell_running {
        send(conn, Control::ShellExited { code: None }).await?;
    }
    Ok(())
}

async fn handshake(conn: &mut Conn) -> std::io::Result<()> {
    let refuse = || std::io::Error::other("no hello");
    match conn.next().await {
        Some(Ok(Frame::Control(Control::Hello { protocol, .. })))
            if protocol == PROTOCOL_VERSION =>
        {
            send(
                conn,
                Control::Welcome {
                    protocol: PROTOCOL_VERSION,
                    core_pid: std::process::id(),
                },
            )
            .await
        }
        Some(Ok(Frame::Control(Control::Hello { protocol, .. }))) => {
            let message = format!(
                "this core speaks protocol {PROTOCOL_VERSION}, the client speaks {protocol}"
            );
            let _ = send(conn, Control::Error { message }).await;
            Err(refuse())
        }
        _ => Err(refuse()),
    }
}

/// Tells the client what is running, then ends the shell and those programs.
async fn shutdown(conn: &mut Conn, terminal: &Arc<Terminal>) {
    let list = Arc::clone(terminal);
    let programs = tokio::task::spawn_blocking(move || list.running_programs().programs)
        .await
        .unwrap_or_default();
    let _ = send(
        conn,
        Control::ShuttingDown {
            programs: programs.clone(),
        },
    )
    .await;
    let end = Arc::clone(terminal);
    let _ = tokio::task::spawn_blocking(move || end.end(&programs)).await;
}
