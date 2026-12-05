//! Commands the web page calls. The page draws the terminal; this side holds the connection.
//!
//! `attach` connects to the core (starting it if needed), asks for the screen and then
//! streams the output to the page over a Tauri channel as raw bytes. Input, resize and
//! restart go back over the same connection.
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
use timo_ipc::{Control, Frame};
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};

use crate::core_client;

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
}

struct Link {
    outgoing: UnboundedSender<Frame>,
    task: JoinHandle<()>,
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
        if let Some(link) = state.link.take() {
            link.task.abort();
        }
        state.generation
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
    ShellExited { code: Option<u32> },
    ShellStarted,
    Disconnected,
    CoreError { message: String },
}

#[tauri::command]
pub async fn attach(
    session: State<'_, Session>,
    cols: u16,
    rows: u16,
    on_output: Channel<Response>,
    on_event: Channel<TermEvent>,
) -> Result<(), String> {
    let generation = session.stop();
    let mut core = core_client::connect_or_start().await?;
    core.send(Control::Attach { cols, rows })
        .await
        .map_err(|e| format!("티모 코어에 붙지 못했습니다. ({e})"))?;

    // Checked and stored under one lock, so a stop cannot come between.
    let mut state = session.state();
    if state.generation != generation {
        return Err("창이 닫히거나 다시 붙어, 이 연결은 쓰지 않았습니다.".into());
    }
    let (outgoing, mut queue) = unbounded_channel::<Frame>();
    let mut conn = core.conn;
    let task = tauri::async_runtime::spawn(async move {
        loop {
            tokio::select! {
                frame = queue.recv() => match frame {
                    Some(frame) => {
                        if conn.send(frame).await.is_err() {
                            let _ = on_event.send(TermEvent::Disconnected);
                            return;
                        }
                    }
                    None => return,
                },
                incoming = conn.next() => match incoming {
                    Some(Ok(Frame::Output(bytes))) => {
                        if on_output.send(Response::new(bytes.to_vec())).is_err() {
                            return;
                        }
                    }
                    Some(Ok(Frame::Control(Control::ShellExited { code }))) => {
                        let _ = on_event.send(TermEvent::ShellExited { code });
                    }
                    Some(Ok(Frame::Control(Control::ShellStarted))) => {
                        let _ = on_event.send(TermEvent::ShellStarted);
                    }
                    Some(Ok(Frame::Control(Control::Error { message }))) => {
                        let _ = on_event.send(TermEvent::CoreError { message });
                    }
                    Some(Ok(_)) => {}
                    None | Some(Err(_)) => {
                        let _ = on_event.send(TermEvent::Disconnected);
                        return;
                    }
                },
            }
        }
    });
    state.link = Some(Link { outgoing, task });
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
