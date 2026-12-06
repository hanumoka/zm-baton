//! One client connection: the handshake, then input, attach, resize, queries and shutdown.

use std::sync::Arc;

use futures_util::{SinkExt, StreamExt};
use timo_ipc::{Agreed, BoxConn, Control, Frame, FrameCodec, PROTOCOL_VERSION, Programs};
use tokio::sync::Notify;
use tokio::sync::mpsc::UnboundedReceiver;
use tokio_util::codec::Framed;

use crate::restore::Step;
use crate::stream;
use crate::terminal::{Event, Terminal};

/// Output is sent in pieces this large or smaller, cut between characters.
const CHUNK: usize = 64 * 1024;

type Conn = Framed<BoxConn, FrameCodec>;

async fn send(conn: &mut Conn, control: Control) -> std::io::Result<()> {
    conn.send(Frame::Control(control)).await
}

async fn send_output(conn: &mut Conn, bytes: &[u8]) -> std::io::Result<()> {
    for piece in stream::pieces(bytes, CHUNK) {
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
                        events = Some(attachment.events);
                        send_record(&mut conn, attachment.record, attachment.problems).await
                    }
                    Frame::Control(Control::Resize { cols, rows }) => match terminal.resize(rows, cols) {
                        Ok(()) => Ok(()),
                        Err(e) => {
                            send(&mut conn, Control::Error { message: format!("cannot resize the terminal: {e}") }).await
                        }
                    },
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
                            .unwrap_or(Programs { known: false, programs: Vec::new() });
                        send(&mut conn, Control::Programs(programs)).await
                    }
                    Frame::Control(Control::Shutdown { agreed }) => {
                        match shutdown(&mut conn, &terminal, agreed).await {
                            Ok(true) => {
                                stop.notify_one();
                                return;
                            }
                            Ok(false) => Ok(()),
                            Err(e) => Err(e),
                        }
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
                    Some(Event::Resized { rows, cols }) => send(&mut conn, Control::Resized { cols, rows }).await,
                    Some(Event::ShellExited(code)) => send(&mut conn, Control::ShellExited { code }).await,
                    Some(Event::ShellStarted) => send(&mut conn, Control::ShellStarted).await,
                    Some(Event::Problem(message)) => send(&mut conn, Control::Error { message }).await,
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

/// The answer to `Attach`: the record, with the shell's end at its place if it ended, then
/// `Live`, then what went wrong with the shell. Events that came meanwhile wait in the
/// client's queue and follow.
async fn send_record(
    conn: &mut Conn,
    record: crate::restore::Record,
    problems: Vec<String>,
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
            Step::Exited(code) => send(conn, Control::ShellExited { code }).await?,
        }
    }
    send(conn, Control::Live).await?;
    for message in problems {
        send(conn, Control::Error { message }).await?;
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

/// Ends the shell, the programs under it and then the core, if the person agreed to end what
/// runs now (zm-docs DEC-0290 2). The check and the shell it ends are one step
/// (`Terminal::begin_end`). Tells the client what runs either way: `ShuttingDown`, or
/// `ProgramsChanged` and nothing is ended. Returns whether it ended them.
async fn shutdown(
    conn: &mut Conn,
    terminal: &Arc<Terminal>,
    agreed: Agreed,
) -> std::io::Result<bool> {
    let check = Arc::clone(terminal);
    let checked = tokio::task::spawn_blocking(move || check.begin_end(&agreed))
        .await
        .unwrap_or_else(|_| {
            Err(Programs {
                known: false,
                programs: Vec::new(),
            })
        });
    let ending = match checked {
        Ok(ending) => ending,
        Err(programs) => {
            send(conn, Control::ProgramsChanged(programs)).await?;
            return Ok(false);
        }
    };
    let _ = send(conn, Control::ShuttingDown(ending.programs.clone())).await;
    let _ = tokio::task::spawn_blocking(move || ending.finish()).await;
    Ok(true)
}
