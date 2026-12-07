//! Commands the web page calls. The page draws the terminal; this side holds the connection.
//!
//! `attach` connects to the core (starting it if needed), asks for the record of the output
//! and then streams everything to the page over one Tauri channel, in the order the core sent
//! it. A Tauri channel keeps the order of its own messages only, so output and events share
//! one: each message is a kind byte and then its body (`OUTPUT`: the bytes as they came;
//! `EVENT`: a `TermEvent` as JSON). Input, resize and restart go back over the connection.
//!
//! Each attach and each closing of the window gets a new number. An attach keeps its
//! connection only if no newer one came while it connected, so a slow attach from a window
//! that has closed never replaces the connection of the window that is open now.

use std::sync::{Mutex, MutexGuard};

use futures_util::{SinkExt, StreamExt};
use serde::Serialize;
use tauri::State;
use tauri::async_runtime::JoinHandle;
use tauri::ipc::{Channel, Response};
use timo_ipc::{ATTACH_WHILE_ENDING, Control, Frame};
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};

use crate::core_client;

/// The first byte of a message to the page (src/terminal.ts reads the same values).
const OUTPUT: u8 = 0;
const EVENT: u8 = 1;

/// The window's connection to the core, if attached.
#[derive(Default)]
pub struct Session {
    state: Mutex<Attachment>,
}

#[derive(Default)]
struct Attachment {
    /// Bumped by every attach and every stop.
    generation: u64,
    link: Option<Link>,
    /// 「완전히 종료」 let go of the terminal to end it (`Session::let_go_to_end`): no attach
    /// until it goes back (`Session::reopen`).
    let_go: bool,
    /// Connections `stop` let go of whose tasks may not have ended yet: `let_go_to_end` waits
    /// for them too (round 17 of the PR #64 review, finding 199).
    stopping: Vec<JoinHandle<()>>,
}

struct Link {
    outgoing: UnboundedSender<Frame>,
    task: JoinHandle<()>,
    /// The page's channel, to tell it why it no longer gets the terminal.
    page: Channel<Response>,
}

impl Session {
    fn state(&self) -> MutexGuard<'_, Attachment> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Drops the connection, and makes an attach still on its way drop its own. The terminal
    /// keeps running in the core. Returns the new number.
    pub fn stop(&self) -> u64 {
        let mut state = self.state();
        state.generation += 1;
        state.stopping.retain(|task| !task.inner().is_finished());
        if let Some(link) = state.link.take() {
            link.task.abort();
            state.stopping.push(link.task);
        }
        state.generation
    }

    /// For 「완전히 종료」, before it asks the core to end: drops the connection and returns once
    /// it is closed, and lets no attach in until `reopen`. Destroying the window only queues
    /// it, and may fail: the connection would stay attached until the window is gone, and
    /// get only part of the last output (round 16 of the PR #64 review, finding 189). A page
    /// still open is told why it gets no more. Connections `stop` let go of are waited for too
    /// (round 17, finding 199). An attach still on its way drops its connection itself, when it
    /// sees the number changed or `let_go`, before any page gets it; the core then sends that
    /// connection the rest of the output until it closes (round 17, finding 197).
    pub async fn let_go_to_end(&self) {
        let (link, stopping) = {
            let mut state = self.state();
            state.generation += 1;
            state.let_go = true;
            (state.link.take(), std::mem::take(&mut state.stopping))
        };
        for task in stopping {
            let _ = task.await;
        }
        let Some(link) = link else {
            return;
        };
        link.task.abort();
        // Returns once the task's future, and the connection it holds, were dropped.
        let _ = link.task.await;
        let _ = link.page.send(event(&TermEvent::LetGo {
            message: LET_GO.into(),
        }));
        let _ = link.page.send(event(&TermEvent::Disconnected));
    }

    /// 「완전히 종료」 went back without ending the core: the window may attach again. Not to
    /// a core it asked to end (`core_client::Core::was_asked_to_end`).
    pub fn reopen(&self) {
        self.state().let_go = false;
    }

    fn send(&self, frame: Frame) -> Result<(), String> {
        match &self.state().link {
            Some(link) => link
                .outgoing
                .send(frame)
                .map_err(|_| "티모 코어와 연결이 끊겼습니다.".to_string()),
            None => Err("티모 코어에 붙어 있지 않습니다.".into()),
        }
    }
}

/// Events for the page besides output.
#[derive(Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TermEvent {
    /// Reset the terminal and size it to this: the record of the output follows.
    Attached {
        cols: u16,
        rows: u16,
    },
    /// In the record and live: the terminal has this size from here on.
    Resized {
        cols: u16,
        rows: u16,
    },
    /// The record has been sent; what follows is live.
    Live,
    ShellExited {
        code: Option<u32>,
    },
    ShellStarted,
    /// The core's answer to this window's `Restart`: no shell could be started.
    RestartFailed {
        message: String,
    },
    Disconnected,
    CoreError {
        message: String,
    },
    /// The core did not attach the window because it is ending its terminal: why, in Korean.
    /// The page keeps it to say again if the connection then closes (round 14 of the PR #64
    /// review, finding 172).
    Refused {
        message: String,
    },
    /// The window let go of the terminal to end it, and the connection closes next: why, in
    /// Korean, kept for the warning like a refusal (round 16, finding 189).
    LetGo {
        message: String,
    },
    /// The core ended the terminal and said this connection had all of its output; the
    /// connection closes next (round 17 of the PR #64 review, finding 197). Kept for the
    /// warning like a refusal.
    Ended {
        message: String,
    },
}

/// What a window attached when the terminal ended says: the core sent it everything first.
const ENDED: &str = "티모 코어가 「완전히 종료」 요청을 받아 끝나면서 이 창의 연결을 닫았습니다. \
     코어가 이 창에 보낼 출력은 모두 받았습니다.";

/// Why a window still open after 「완전히 종료」 let go of the terminal gets no more of it.
const LET_GO: &str = "「완전히 종료」가 이 터미널을 끝내려고 이 창을 터미널에서 뗐습니다. \
     그 뒤에 나온 출력은 이 창에 보이지 않습니다.";

/// What pressing 「완전히 종료」 again does: a request that went back keeps what it could not
/// check for the next one (`quit::keep_for_later`, round 14 of the PR #64 review, finding 174;
/// round 15, findings 182 and 183).
const AGAIN: &str = "트레이의 「완전히 종료」를 다시 누르면 다시 묻고, 동의하면 다시 끝내라고 합니다. \
     그때 앞서 읽어 둔 프로그램 가운데 아직 도는 것과, 앞서 확인하지 못한 것도 함께 알립니다.";

/// What the page says when the core does not attach it because it is ending its terminal
/// (round 13 of the PR #64 review, finding 156).
fn ending_text() -> String {
    format!(
        "이 터미널을 끝내는 중이라 다시 붙지 않았습니다. \
         끝내라고 한 뒤에 나온 출력은 이 창에 보이지 않습니다. {AGAIN}"
    )
}

/// What the window says when it does not attach to a core it asked to end, which may not have
/// read the request yet (round 15 of the PR #64 review, finding 177).
fn asked_text() -> String {
    format!(
        "이 창이 이 터미널을 끝내라고 요청한 뒤라 다시 붙지 않았습니다. \
         티모 코어는 아직 돌고 있습니다. \
         끝내라고 한 뒤에 나온 출력은 이 창에 보이지 않습니다. {AGAIN}"
    )
}

fn message(kind: u8, body: &[u8]) -> Response {
    let mut bytes = Vec::with_capacity(body.len() + 1);
    bytes.push(kind);
    bytes.extend_from_slice(body);
    Response::new(bytes)
}

fn event(event: &TermEvent) -> Response {
    message(EVENT, &serde_json::to_vec(event).unwrap_or_default())
}

/// The event for a message from the core, if the page needs one.
fn event_for(control: Control) -> Option<TermEvent> {
    Some(match control {
        Control::Attached { cols, rows } => TermEvent::Attached { cols, rows },
        Control::Resized { cols, rows } => TermEvent::Resized { cols, rows },
        Control::Live => TermEvent::Live,
        Control::ShellExited { code } => TermEvent::ShellExited { code },
        Control::ShellStarted => TermEvent::ShellStarted,
        Control::RestartFailed { message } => TermEvent::RestartFailed { message },
        Control::Error { message } if message == ATTACH_WHILE_ENDING => TermEvent::Refused {
            message: ending_text(),
        },
        Control::Error { message } => TermEvent::CoreError { message },
        _ => return None,
    })
}

#[tauri::command]
pub async fn attach(
    session: State<'_, Session>,
    on_message: Channel<Response>,
) -> Result<(), String> {
    if session.state().let_go {
        return Err(LET_GO.into());
    }
    let generation = session.stop();
    let mut core = core_client::connect_or_start().await?;
    if core.was_asked_to_end() {
        return Err(asked_text());
    }
    core.send(Control::Attach {})
        .await
        .map_err(|e| format!("티모 코어에 붙지 못했습니다. ({e})"))?;

    // Checked and stored under one lock, so a stop or a let go cannot come between: one
    // that came meanwhile changed the number.
    let mut state = session.state();
    if state.let_go {
        return Err(LET_GO.into());
    }
    if state.generation != generation {
        return Err("창이 닫히거나 다시 붙어, 이 연결은 쓰지 않았습니다.".into());
    }
    let (outgoing, mut queue) = unbounded_channel::<Frame>();
    let mut conn = core.conn;
    let page = on_message.clone();
    let task = tauri::async_runtime::spawn(async move {
        loop {
            tokio::select! {
                frame = queue.recv() => match frame {
                    Some(frame) => {
                        if conn.send(frame).await.is_err() {
                            let _ = on_message.send(event(&TermEvent::Disconnected));
                            return;
                        }
                    }
                    None => return,
                },
                incoming = conn.next() => {
                    let sent = match incoming {
                        Some(Ok(Frame::Output(bytes))) => on_message.send(message(OUTPUT, &bytes)),
                        // The core waits for this connection to close before it exits.
                        Some(Ok(Frame::Control(Control::Ended))) => {
                            let _ = on_message.send(event(&TermEvent::Ended {
                                message: ENDED.into(),
                            }));
                            let _ = on_message.send(event(&TermEvent::Disconnected));
                            return;
                        }
                        Some(Ok(Frame::Control(control))) => match event_for(control) {
                            Some(term_event) => on_message.send(event(&term_event)),
                            None => Ok(()),
                        },
                        Some(Ok(_)) => Ok(()),
                        None | Some(Err(_)) => {
                            let _ = on_message.send(event(&TermEvent::Disconnected));
                            return;
                        }
                    };
                    if sent.is_err() {
                        return;
                    }
                }
            }
        }
    });
    state.link = Some(Link {
        outgoing,
        task,
        page,
    });
    Ok(())
}

#[tauri::command]
pub fn send_input(session: State<'_, Session>, data: Vec<u8>) -> Result<(), String> {
    session.send(Frame::Input(data.into()))
}

#[tauri::command]
pub fn resize(session: State<'_, Session>, cols: u16, rows: u16) -> Result<(), String> {
    session.send(Frame::Control(Control::Resize { cols, rows }))
}

#[tauri::command]
pub fn restart_shell(session: State<'_, Session>) -> Result<(), String> {
    session.send(Frame::Control(Control::Restart))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use futures_util::FutureExt;
    use tauri::ipc::InvokeResponseBody;
    use tokio::io::AsyncReadExt;

    use super::*;

    /// 「완전히 종료」 lets go of the terminal before it asks the core to end: once
    /// `let_go_to_end` returns, the connection is closed, also while the window is still open
    /// (its destruction is only queued, or failed); the page is told why and then that the
    /// connection closed; and no attach gets in until the flow goes back (round 16 of the
    /// PR #64 review, finding 189).
    #[tokio::test]
    async fn the_connection_is_closed_before_the_core_is_asked_to_end() {
        let session = Session::default();
        let (held, mut core_side) = tokio::io::duplex(64);
        let (outgoing, _queue) = unbounded_channel::<Frame>();
        let task = tauri::async_runtime::spawn(async move {
            let _held = held;
            std::future::pending::<()>().await;
        });
        let told = Arc::new(Mutex::new(Vec::<String>::new()));
        let seen = Arc::clone(&told);
        let page = Channel::<Response>::new(move |body| {
            if let InvokeResponseBody::Raw(bytes) = body {
                let text = String::from_utf8_lossy(&bytes[1..]).into_owned();
                seen.lock().unwrap().push(text);
            }
            Ok(())
        });
        let before = {
            let mut state = session.state();
            state.link = Some(Link {
                outgoing,
                task,
                page,
            });
            state.generation
        };

        session.let_go_to_end().await;
        let mut byte = [0u8; 1];
        let read = core_side.read(&mut byte).now_or_never();
        assert!(
            matches!(read, Some(Ok(0))),
            "the connection was open: {read:?}"
        );
        let told = told.lock().unwrap().clone();
        assert_eq!(told.len(), 2, "{told:?}");
        assert!(
            told[0].starts_with(r#"{"type":"let_go","message":"#),
            "{told:?}"
        );
        assert!(told[0].contains("뗐습니다"), "{told:?}");
        assert_eq!(told[1], r#"{"type":"disconnected"}"#);
        {
            let state = session.state();
            assert!(state.let_go && state.link.is_none());
            assert!(state.generation > before, "an attach on its way is dropped");
        }
        assert!(!LET_GO.contains("  "));

        session.reopen();
        assert!(!session.state().let_go);
    }

    /// A connection `stop` let go of, whose task had not returned yet, is closed too once
    /// `let_go_to_end` returns (round 17 of the PR #64 review, finding 199).
    #[tokio::test]
    async fn a_connection_stop_let_go_of_is_closed_before_the_core_is_asked_to_end() {
        let session = Session::default();
        let (held, mut core_side) = tokio::io::duplex(64);
        let (outgoing, _queue) = unbounded_channel::<Frame>();
        let (started, running) = tokio::sync::oneshot::channel();
        let task = tauri::async_runtime::spawn(async move {
            let _held = held;
            let _ = started.send(());
            // Busy where an abort cannot stop it, as a task in the middle of a call is.
            std::thread::sleep(std::time::Duration::from_millis(300));
            std::future::pending::<()>().await;
        });
        let page = Channel::<Response>::new(|_| Ok(()));
        session.state().link = Some(Link {
            outgoing,
            task,
            page,
        });
        running.await.unwrap();
        session.stop();

        session.let_go_to_end().await;
        let mut byte = [0u8; 1];
        let read = core_side.read(&mut byte).now_or_never();
        assert!(
            matches!(read, Some(Ok(0))),
            "the connection was open: {read:?}"
        );
        assert!(session.state().stopping.is_empty());
    }

    /// `Ended` closes the window's connection, after the page was told why (round 17 of the
    /// PR #64 review, finding 197).
    #[test]
    fn the_end_of_the_output_is_handled_by_the_link_and_said_plainly() {
        assert!(!ENDED.contains("  "));
        assert!(event_for(Control::Ended).is_none(), "handled by the link");
    }

    #[test]
    fn events_are_json_after_their_kind_byte() {
        let json = serde_json::to_string(&TermEvent::Attached { cols: 80, rows: 24 }).unwrap();
        assert_eq!(json, r#"{"type":"attached","cols":80,"rows":24}"#);
        let json = serde_json::to_string(&TermEvent::Live).unwrap();
        assert_eq!(json, r#"{"type":"live"}"#);
        assert!(event_for(Control::QueryPrograms).is_none());
    }

    /// A core that is ending its terminal does not attach the window, and the page says why
    /// in Korean (round 13, finding 156), as an event of its own, which the page keeps (round
    /// 14, finding 172).
    #[test]
    fn an_attach_refused_while_the_terminal_ends_is_said_in_korean() {
        let refused = Control::Error {
            message: ATTACH_WHILE_ENDING.into(),
        };
        let Some(event) = event_for(refused) else {
            panic!("no notice");
        };
        let json = serde_json::to_string(&event).unwrap();
        assert!(
            json.starts_with(r#"{"type":"refused","message":"#),
            "{json}"
        );
        let TermEvent::Refused { message } = event else {
            panic!("not a refusal");
        };
        assert!(message.contains("끝내는 중이라"), "{message}");
        // One space between words (round 15, finding 184).
        for text in [message, asked_text()] {
            assert!(!text.contains("  "), "{text}");
            assert!(text.contains("앞서 확인하지 못한 것"), "{text}");
        }
        let other = Control::Error {
            message: "cannot resize".into(),
        };
        assert!(matches!(
            event_for(other),
            Some(TermEvent::CoreError { message }) if message == "cannot resize"
        ));
    }

    /// The answer to a restart that failed reaches the page as an event of its own, apart from
    /// the `Error` of another request (round 22 of the PR #64 review, finding 245).
    #[test]
    fn a_restart_that_failed_is_told_apart_from_another_error() {
        let failed = Control::RestartFailed {
            message: "no shell".into(),
        };
        let json = serde_json::to_string(&event_for(failed).unwrap()).unwrap();
        assert_eq!(json, r#"{"type":"restart_failed","message":"no shell"}"#);
    }
}
