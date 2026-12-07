//! One client connection: the handshake, then input, attach, resize, queries and shutdown.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use futures_util::stream::FuturesOrdered;
use futures_util::{SinkExt, StreamExt};
use timo_ipc::{
    ATTACH_WHILE_ENDING, BoxConn, Control, Frame, FrameCodec, PROTOCOL_VERSION, Programs,
};
use tokio::sync::Notify;
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::sync::watch;
use tokio_util::codec::Framed;

use crate::restore::Step;
use crate::stream;
use crate::terminal::{Event, TakenEnd, Terminal};

/// Output is sent in pieces this large or smaller, cut between characters.
const CHUNK: usize = 64 * 1024;

/// How long the answer to `Shutdown` may take to send: a client that does not read it does not
/// hold up the end.
const ANSWER_WAIT: Duration = Duration::from_secs(1);

type Conn = Framed<BoxConn, FrameCodec>;

/// How many connections are attached to the terminal. The core's end waits until it is
/// zero: each attached connection gets the rest of the output and `Ended`, and lets go once
/// the client closed it, so the last output is known to have reached every window attached
/// (round 17 of the PR #64 review, finding 197).
pub(crate) type Attached = Arc<watch::Sender<usize>>;

pub(crate) fn attached() -> Attached {
    Arc::new(watch::Sender::new(0))
}

/// The answer to a `QueryPrograms`, in its turn.
type List = Pin<Box<dyn Future<Output = Programs> + Send>>;

fn unknown() -> Programs {
    Programs {
        known: false,
        programs: Vec::new(),
    }
}

/// Whether a connection's list is being made, cleared when it is made, also if making it
/// panicked.
struct Listing(Arc<AtomicBool>);

impl Drop for Listing {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// Held by a connection while it is attached.
struct Subscribed(Attached);

impl Subscribed {
    fn new(attached: &Attached) -> Self {
        attached.send_modify(|count| *count += 1);
        Self(Arc::clone(attached))
    }
}

impl Drop for Subscribed {
    fn drop(&mut self) {
        self.0.send_modify(|count| *count -= 1);
    }
}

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

pub async fn handle(conn: BoxConn, terminal: Arc<Terminal>, stop: Arc<Notify>, attached: Attached) {
    let mut conn = Framed::new(conn, FrameCodec::new());
    if handshake(&mut conn).await.is_err() {
        return;
    }
    let mut events: Option<UnboundedReceiver<Event>> = None;
    let mut subscribed: Option<Subscribed> = None;
    let mut lists: FuturesOrdered<List> = FuturesOrdered::new();
    let listing = Arc::new(AtomicBool::new(false));
    loop {
        tokio::select! {
            Some(programs) = lists.next(), if !lists.is_empty() => {
                if send(&mut conn, Control::Programs(programs)).await.is_err() {
                    return;
                }
            }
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
                    // Counted before the terminal can attach it, so an end that lets go of the
                    // clients after this attach waits for this connection too. Counted after,
                    // an end could take place in between, find no connection counted and exit
                    // before this window had the rest (round 18 of the PR #64 review, finding
                    // 207). A connection that is refused, and was not attached before, gives
                    // its count back.
                    Frame::Control(Control::Attach {}) => {
                        subscribed.get_or_insert_with(|| Subscribed::new(&attached));
                        match terminal.attach() {
                            Some(attachment) => {
                                events = Some(attachment.events);
                                send_record(&mut conn, attachment.record, attachment.problems).await
                            }
                            // The terminal is being ended: the client is told why, and is not
                            // attached (round 13 of the PR #64 review, finding 156). It gets
                            // no output. What it may still send (round 14, finding 170): keys,
                            // which are dropped; a size, which changes nothing;
                            // `QueryPrograms`, which is answered unknown; `Attach`, which gets
                            // this answer again; and `Shutdown`, which waits for the same end
                            // and gets its answers.
                            None => {
                                if events.is_none() {
                                    subscribed = None;
                                }
                                let message = ATTACH_WHILE_ENDING.into();
                                send(&mut conn, Control::Error { message }).await
                            }
                        }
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
                    // Listed on a thread of its own while the next requests are read, and
                    // answered in turn below: a `Shutdown` sent behind a slow list is read, and
                    // its end taken, when it comes, and a list that cannot be sent any more
                    // does not drop it (round 16 of the PR #64 review, findings 188 and 190).
                    // One list at a time: one asked for while the last is being made is
                    // answered unknown, in its turn. A list that started reads the OS to its
                    // end, so a connection that ends leaves at most one running (round 17,
                    // finding 205).
                    Frame::Control(Control::QueryPrograms) => {
                        if listing.swap(true, Ordering::SeqCst) {
                            lists.push_back(Box::pin(async { unknown() }));
                        } else {
                            let query = Arc::clone(&terminal);
                            let made = Listing(Arc::clone(&listing));
                            let list = tokio::task::spawn_blocking(move || {
                                let _made = made;
                                query.running_programs()
                            });
                            lists.push_back(Box::pin(async move { list.await.unwrap_or_else(|_| unknown()) }));
                        }
                        Ok(())
                    }
                    Frame::Control(Control::Shutdown) => {
                        // Taken as the request is read, under the terminal's lock: no window
                        // attaches after it, also while what runs is listed (round 15 of the
                        // PR #64 review, finding 177). Lists not answered yet are not: the
                        // end tells what ran.
                        let taken = terminal.take_end();
                        shutdown(&mut conn, taken).await;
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
                    Some(Event::Resized { rows, cols }) => send(&mut conn, Control::Resized { cols, rows }).await,
                    Some(Event::ShellExited(code)) => send(&mut conn, Control::ShellExited { code }).await,
                    Some(Event::ShellStarted) => send(&mut conn, Control::ShellStarted).await,
                    Some(Event::Problem(message)) => send(&mut conn, Control::Error { message }).await,
                    // The terminal was ended and let go of its clients (`Terminal::close_clients`):
                    // this one has had all of its output. It is told so, and let go of once the
                    // client closed the connection, which it does only after it read the rest:
                    // a write that returned may still be on its way (round 17 of the PR #64
                    // review, finding 197).
                    None => {
                        if send(&mut conn, Control::Ended).await.is_ok() {
                            while let Some(Ok(_)) = conn.next().await {}
                        }
                        return;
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

/// Ends the terminal, everything that runs in it, and then the core (zm-docs DEC-0300): the
/// window sends `Shutdown` only after the person agreed. Tells the client what ran
/// (`ShuttingDown`) before ending it, and once it ended whether its output was read to the end
/// (`Finished`), waiting at most `ANSWER_WAIT` for each. The window has closed its own attached
/// client by then, so this is where it learns that (round 11 of the PR #64 review, finding
/// 138). The core stops afterwards even if taking the terminal failed: no shell can start in
/// it any more.
async fn shutdown(conn: &mut Conn, taken: TakenEnd) {
    let ending = tokio::task::spawn_blocking(move || taken.list()).await;
    let programs = match &ending {
        Ok(ending) => ending.programs.clone(),
        Err(_) => unknown(),
    };
    let _ = tokio::time::timeout(ANSWER_WAIT, send(conn, Control::ShuttingDown(programs))).await;
    let output_read_to_end = match ending {
        Ok(ending) => tokio::task::spawn_blocking(move || ending.finish())
            .await
            .unwrap_or(false),
        Err(_) => false,
    };
    let finished = Control::Finished { output_read_to_end };
    let _ = tokio::time::timeout(ANSWER_WAIT, send(conn, finished)).await;
}
