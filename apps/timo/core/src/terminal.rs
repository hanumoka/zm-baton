//! The terminal: one shell in a PTY, its screen state, and the clients watching it.
//!
//! Three threads serve each shell:
//! - input: writes keyboard bytes to the PTY, so a full PTY never blocks the core;
//! - output: reads the PTY, updates the screen state and passes the bytes to clients;
//! - wait: waits for the shell to end and tells the clients.
//!
//! The core answers the terminal queries it knows itself, attached window or not (see
//! `replies`); the window leaves those to the core. So an answer never depends on a window
//! that may close before it answers.
//!
//! A read can end inside a character or a control sequence; that tail is held back until it
//! is finished (see `stream`), so the screen state is never taken in the middle of one.
//!
//! Restarting the shell bumps a generation number; threads of an older shell then stop
//! touching the shared state. The output thread keeps reading until the PTY closes, because
//! on Windows closing the PTY can wait until its output has been read.

use std::io::{self, Read, Write};
use std::num::NonZeroU16;
use std::sync::{Arc, Mutex, MutexGuard, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use bytes::Bytes;
#[cfg(windows)]
use portable_pty::ChildKiller;
use portable_pty::{CommandBuilder, MasterPty, PtySize, native_pty_system};
use timo_ipc::{ProgramInfo, Programs};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

use crate::procs;
use crate::replies::Replies;
use crate::restore::Screens;
use crate::stream::Held;

/// Lines kept above the screen. The window keeps the same number.
pub const SCROLLBACK_LINES: usize = 2000;

#[derive(Debug, Clone)]
pub enum Event {
    Output(Bytes),
    ShellExited(Option<u32>),
    /// A new shell runs after a restart; the screen was reset just before.
    ShellStarted,
}

/// What a client gets when it attaches.
pub struct Attachment {
    /// Redraws the current screen; send it before any event.
    pub screen: Vec<u8>,
    pub events: UnboundedReceiver<Event>,
    pub shell_running: bool,
}

pub type ShellCommand = Arc<dyn Fn() -> CommandBuilder + Send + Sync>;

pub struct Terminal {
    shared: Arc<Mutex<Inner>>,
    command: ShellCommand,
}

struct Inner {
    screens: Screens<Replies>,
    held: Held,
    rows: u16,
    cols: u16,
    subscribers: Vec<UnboundedSender<Event>>,
    session: Option<Session>,
    generation: u64,
}

impl Inner {
    fn broadcast(&mut self, event: Event) {
        self.subscribers
            .retain(|subscriber| subscriber.send(event.clone()).is_ok());
    }
}

struct Session {
    master: Box<dyn MasterPty + Send>,
    input: mpsc::Sender<Vec<u8>>,
    /// Ends the shell through its process handle. Unix has no such handle: there the core
    /// closes the PTY, then ends the shell like the programs under it (`Terminal::end`).
    #[cfg(windows)]
    killer: Box<dyn ChildKiller + Send + Sync>,
    /// The shell's process, if it could be read when it started.
    shell: Option<ProgramInfo>,
}

fn lock(shared: &Mutex<Inner>) -> MutexGuard<'_, Inner> {
    shared
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn other(error: impl std::fmt::Display) -> io::Error {
    io::Error::other(error.to_string())
}

fn non_zero(n: u16) -> NonZeroU16 {
    NonZeroU16::new(n).unwrap_or(NonZeroU16::MIN)
}

fn new_screens(rows: u16, cols: u16) -> Screens<Replies> {
    Screens::new(vt100::Parser::new_with_callbacks(
        non_zero(rows),
        non_zero(cols),
        SCROLLBACK_LINES,
        Replies::default(),
    ))
}

fn pty_size(rows: u16, cols: u16) -> PtySize {
    PtySize {
        rows,
        cols,
        pixel_width: 0,
        pixel_height: 0,
    }
}

fn spawn_session(
    shared: &Arc<Mutex<Inner>>,
    generation: u64,
    rows: u16,
    cols: u16,
    command: CommandBuilder,
) -> io::Result<Session> {
    let pair = native_pty_system()
        .openpty(pty_size(rows, cols))
        .map_err(other)?;
    let mut child = pair.slave.spawn_command(command).map_err(other)?;
    // Keep no slave handle here, so the PTY ends when the shell's side closes.
    drop(pair.slave);
    let shell = child.process_id().and_then(procs::lookup);
    #[cfg(windows)]
    let killer = child.clone_killer();
    let mut reader = pair.master.try_clone_reader().map_err(other)?;
    let mut writer = pair.master.take_writer().map_err(other)?;

    let (input, input_rx) = mpsc::channel::<Vec<u8>>();
    thread::Builder::new()
        .name("timo-pty-input".into())
        .spawn(move || {
            for chunk in input_rx {
                if writer
                    .write_all(&chunk)
                    .and_then(|()| writer.flush())
                    .is_err()
                {
                    break;
                }
            }
        })?;

    let output_shared = Arc::clone(shared);
    thread::Builder::new()
        .name("timo-pty-output".into())
        .spawn(move || {
            let mut buf = vec![0u8; 64 * 1024];
            loop {
                let n = match reader.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => n,
                };
                let mut inner = lock(&output_shared);
                if inner.generation != generation {
                    continue;
                }
                let ready = inner.held.pass(&buf[..n]);
                if ready.is_empty() {
                    continue;
                }
                inner.screens.process(&ready);
                let replies = inner.screens.parser.callbacks_mut().take();
                inner.broadcast(Event::Output(Bytes::from(ready)));
                if !replies.is_empty()
                    && let Some(session) = &inner.session
                {
                    let _ = session.input.send(replies);
                }
            }
        })?;

    let exit_shared = Arc::clone(shared);
    thread::Builder::new()
        .name("timo-shell-wait".into())
        .spawn(move || {
            let code = child.wait().ok().map(|status| status.exit_code());
            let ended = {
                let mut inner = lock(&exit_shared);
                if inner.generation != generation {
                    return;
                }
                inner.broadcast(Event::ShellExited(code));
                inner.session.take()
            };
            // Close the PTY outside the lock: the output thread needs the lock to finish.
            drop(ended);
        })?;

    Ok(Session {
        master: pair.master,
        input,
        #[cfg(windows)]
        killer,
        shell,
    })
}

fn resize_locked(inner: &mut Inner, rows: u16, cols: u16) {
    let (rows, cols) = (rows.max(1), cols.max(1));
    if (rows, cols) == (inner.rows, inner.cols) {
        return;
    }
    inner.rows = rows;
    inner.cols = cols;
    inner.screens.set_size(non_zero(rows), non_zero(cols));
    if let Some(session) = &inner.session {
        let _ = session.master.resize(pty_size(rows, cols));
    }
}

impl Terminal {
    pub fn start(rows: u16, cols: u16, command: ShellCommand) -> io::Result<Self> {
        let (rows, cols) = (rows.max(1), cols.max(1));
        let shared = Arc::new(Mutex::new(Inner {
            screens: new_screens(rows, cols),
            held: Held::default(),
            rows,
            cols,
            subscribers: Vec::new(),
            session: None,
            generation: 0,
        }));
        {
            let mut inner = lock(&shared);
            inner.session = Some(spawn_session(&shared, 0, rows, cols, command())?);
        }
        Ok(Self { shared, command })
    }

    /// Sizes the terminal to the client, then hands it the screen and the live output.
    /// Both come from one locked moment, so no output is lost or sent twice.
    pub fn attach(&self, rows: u16, cols: u16) -> Attachment {
        let mut inner = lock(&self.shared);
        resize_locked(&mut inner, rows, cols);
        let screen = inner.screens.restore_bytes();
        let (sender, events) = unbounded_channel();
        inner.subscribers.push(sender);
        Attachment {
            screen,
            events,
            shell_running: inner.session.is_some(),
        }
    }

    pub fn resize(&self, rows: u16, cols: u16) {
        resize_locked(&mut lock(&self.shared), rows, cols);
    }

    pub fn input(&self, bytes: &[u8]) {
        if let Some(session) = &lock(&self.shared).session {
            let _ = session.input.send(bytes.to_vec());
        }
    }

    /// Starts a new shell if the last one ended. Attached clients get a reset and then
    /// `ShellStarted`. Returns false if a shell was already running: then nothing is sent.
    pub fn restart(&self) -> io::Result<bool> {
        let mut inner = lock(&self.shared);
        if inner.session.is_some() {
            return Ok(false);
        }
        inner.generation += 1;
        inner.screens = new_screens(inner.rows, inner.cols);
        inner.held = Held::default();
        let session = spawn_session(
            &self.shared,
            inner.generation,
            inner.rows,
            inner.cols,
            (self.command)(),
        )?;
        inner.session = Some(session);
        inner.broadcast(Event::Output(Bytes::from_static(b"\x1bc")));
        inner.broadcast(Event::ShellStarted);
        Ok(true)
    }

    /// Programs running besides the shell (zm-docs DEC-0290 2): every process under it, the
    /// same set `end` ends. Unknown if the shell's process or the process list cannot be read.
    pub fn running_programs(&self) -> Programs {
        let shell = lock(&self.shared)
            .session
            .as_ref()
            .map(|session| session.shell.clone());
        let unknown = Programs {
            known: false,
            programs: Vec::new(),
        };
        match shell {
            None => Programs {
                known: true,
                programs: Vec::new(),
            },
            Some(None) => unknown,
            Some(Some(shell)) => match procs::descendants(&shell) {
                Some(programs) => Programs {
                    known: true,
                    programs,
                },
                None => unknown,
            },
        }
    }

    /// Every process under the shell, for the shutdown report.
    pub fn programs_under_shell(&self) -> Vec<ProgramInfo> {
        let shell = lock(&self.shared)
            .session
            .as_ref()
            .and_then(|session| session.shell.clone());
        shell
            .and_then(|shell| procs::descendants(&shell))
            .unwrap_or_default()
    }

    /// Ends the shell and the given programs under it. Blocks for up to about two seconds.
    pub fn end(&self, programs: &[ProgramInfo]) {
        let session = {
            let mut inner = lock(&self.shared);
            inner.generation += 1;
            inner.session.take()
        };
        let Some(session) = session else {
            return;
        };
        #[cfg_attr(windows, allow(unused_mut))]
        let mut to_end = programs.to_vec();
        // Windows: end the shell through its process handle. Unix: closing the PTY below hangs
        // up the shell and its jobs, and a shell that stays is ended with the programs, by
        // pid and start time.
        #[cfg(windows)]
        {
            let mut session = session;
            let _ = session.killer.kill();
            drop(session);
        }
        #[cfg(not(windows))]
        {
            to_end.extend(session.shell.clone());
            drop(session);
        }
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline && to_end.iter().any(procs::is_running) {
            thread::sleep(Duration::from_millis(100));
        }
        for program in &to_end {
            procs::kill(program);
        }
    }
}
