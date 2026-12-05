//! The terminal: one shell in a PTY, the record of its output, and the clients watching it.
//!
//! Three threads serve each shell:
//! - input: writes keyboard bytes to the PTY, so a full PTY never blocks the core;
//! - output: reads the PTY, rewrites C1 controls (`stream::SevenBit`), passes the bytes to
//!   the clients and the record at once, and lets the screen parser read what is finished;
//! - wait: waits for the shell to end and tells the clients.
//!
//! A client that attaches gets the record (`restore::Record`) and then the live output, both
//! from one locked moment, so nothing is lost or sent twice.
//!
//! The core answers the terminal queries it knows itself, attached window or not (see
//! `replies`); the window leaves those to the core. So an answer never depends on a window
//! that may close before it answers.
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

use crate::procs::{self, Liveness};
use crate::replies::Replies;
use crate::restore::{Record, Screens};
use crate::stream::{CANCEL, Held, SevenBit};

/// Lines kept above the screen. The window keeps the same number.
pub const SCROLLBACK_LINES: usize = 2000;

#[derive(Debug, Clone)]
pub enum Event {
    Output(Bytes),
    ShellExited(Option<u32>),
    /// A new shell runs after a restart; the terminal was reset just before.
    ShellStarted,
}

/// What a client gets when it attaches.
pub struct Attachment {
    /// The record of the output; send it before any event.
    pub record: Record,
    pub events: UnboundedReceiver<Event>,
    pub shell_running: bool,
}

pub type ShellCommand = Arc<dyn Fn() -> CommandBuilder + Send + Sync>;

pub struct Terminal {
    shared: Arc<Mutex<Inner>>,
    command: ShellCommand,
}

struct Inner {
    seven_bit: SevenBit,
    held: Held,
    screens: Screens<Replies>,
    record: Record,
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

    /// Takes one read of the PTY. Returns the answers to the queries in it.
    fn output(&mut self, read: &[u8]) -> Vec<u8> {
        let mut sent = self.seven_bit.convert(read);
        if sent.is_empty() {
            return Vec::new();
        }
        let (ready, cancelled) = self.held.pass(&sent);
        if cancelled {
            // The screen parser drops the unfinished sequence; so do the clients.
            sent.extend_from_slice(CANCEL);
        }
        self.record.push_output(&sent);
        self.broadcast(Event::Output(Bytes::from(sent)));
        if !ready.is_empty() {
            self.screens.process(&ready);
        }
        if self.record.is_full() {
            let base = self.screens.restore_bytes();
            let (rows, cols) = (self.rows, self.cols);
            let unread = self.held.tail().to_vec();
            self.record.restart_from(rows, cols, base, &unread);
        }
        self.screens.parser.callbacks_mut().take()
    }

    /// Forgets everything shown so far: the terminal starts again empty.
    fn reset(&mut self) {
        self.seven_bit = SevenBit::default();
        self.held = Held::default();
        self.screens = new_screens(self.rows, self.cols);
        self.record = Record::new(self.rows, self.cols);
    }
}

struct Session {
    master: Box<dyn MasterPty + Send>,
    input: mpsc::Sender<Vec<u8>>,
    /// Ends the shell through its process handle.
    #[cfg(windows)]
    killer: Box<dyn ChildKiller + Send + Sync>,
    /// Ends the shell while it has not been collected, so its pid is still its own.
    #[cfg(unix)]
    reaper: Arc<Reaper>,
    /// The shell's process, if it could be read when it started.
    shell: Option<ProgramInfo>,
}

/// The shell's pid, and whether the wait thread has collected the shell. Collecting frees
/// the pid for other processes; it happens only while `collected` is locked, so a signal
/// sent while it is locked and false reaches the shell and nothing else.
#[cfg(unix)]
struct Reaper {
    pid: Option<i32>,
    collected: Mutex<bool>,
}

#[cfg(unix)]
impl Reaper {
    /// Waits until the shell has ended, without collecting it.
    fn wait_for_end(&self) {
        let Some(pid) = self.pid else {
            return;
        };
        loop {
            // SAFETY: siginfo_t is plain data; zero is a valid value.
            let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
            // SAFETY: waits for this child of the core; WNOWAIT leaves it uncollected.
            let result = unsafe {
                libc::waitid(
                    libc::P_PID,
                    pid as libc::id_t,
                    &mut info,
                    libc::WEXITED | libc::WNOWAIT,
                )
            };
            if result == 0 || io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
                return;
            }
        }
    }

    /// Sends `signal` to the shell if it has not been collected.
    fn signal(&self, signal: libc::c_int) {
        let collected = self
            .collected
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(pid) = self.pid
            && !*collected
        {
            // SAFETY: the shell is not collected, so `pid` is still the shell's.
            unsafe { libc::kill(pid, signal) };
        }
    }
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
    #[cfg(unix)]
    let reaper = Arc::new(Reaper {
        pid: child.process_id().and_then(|pid| i32::try_from(pid).ok()),
        collected: Mutex::new(false),
    });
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
                let replies = inner.output(&buf[..n]);
                if !replies.is_empty()
                    && let Some(session) = &inner.session
                {
                    let _ = session.input.send(replies);
                }
            }
        })?;

    let exit_shared = Arc::clone(shared);
    #[cfg(unix)]
    let wait_reaper = Arc::clone(&reaper);
    thread::Builder::new()
        .name("timo-shell-wait".into())
        .spawn(move || {
            #[cfg(unix)]
            let code = {
                wait_reaper.wait_for_end();
                let mut collected = wait_reaper
                    .collected
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                let code = child.wait().ok().map(|status| status.exit_code());
                *collected = true;
                code
            };
            #[cfg(windows)]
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
        #[cfg(unix)]
        reaper,
        shell,
    })
}

impl Terminal {
    pub fn start(rows: u16, cols: u16, command: ShellCommand) -> io::Result<Self> {
        let (rows, cols) = (rows.max(1), cols.max(1));
        let shared = Arc::new(Mutex::new(Inner {
            seven_bit: SevenBit::default(),
            held: Held::default(),
            screens: new_screens(rows, cols),
            record: Record::new(rows, cols),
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

    /// Hands the client the record and the live output after it. Does not change the size.
    pub fn attach(&self) -> Attachment {
        let mut inner = lock(&self.shared);
        let record = inner.record.clone();
        let (sender, events) = unbounded_channel();
        inner.subscribers.push(sender);
        Attachment {
            record,
            events,
            shell_running: inner.session.is_some(),
        }
    }

    pub fn resize(&self, rows: u16, cols: u16) {
        let mut inner = lock(&self.shared);
        let (rows, cols) = (rows.max(1), cols.max(1));
        if (rows, cols) == (inner.rows, inner.cols) {
            return;
        }
        inner.rows = rows;
        inner.cols = cols;
        inner.screens.set_size(non_zero(rows), non_zero(cols));
        inner.record.push_resize(rows, cols);
        if let Some(session) = &inner.session {
            let _ = session.master.resize(pty_size(rows, cols));
        }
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
        inner.reset();
        let session = spawn_session(
            &self.shared,
            inner.generation,
            inner.rows,
            inner.cols,
            (self.command)(),
        )?;
        inner.session = Some(session);
        // Clients that stay attached reset their terminal; the new record starts empty,
        // which a client that attaches later reads as a reset terminal.
        inner.broadcast(Event::Output(Bytes::from_static(b"\x1bc")));
        inner.broadcast(Event::ShellStarted);
        Ok(true)
    }

    /// Programs running besides the shell (zm-docs DEC-0290 2): every process under it.
    /// Unknown if the shell's process or a process that may be under it cannot be read.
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

    /// Ends the shell and, on Windows, the given programs under it. Blocks for up to about
    /// two seconds.
    ///
    /// 1. Windows: end the shell through its process handle. Unix: hang up the shell
    ///    (SIGHUP), as a terminal that closes does; a shell passes it on to its jobs and
    ///    ends. Closing the PTY here does not do that on Unix: the output thread still holds
    ///    a copy of it until the shell's side closes.
    /// 2. Close the core's side of the PTY.
    /// 3. Wait up to two seconds for them to end.
    /// 4. Windows: end those still running, each through a handle its start time was
    ///    checked on. Unix: end the shell (SIGKILL) if it has not ended; when it ends, the
    ///    OS hangs up the programs in the foreground of its terminal. The other programs
    ///    are not the core's children, so the core cannot end them by pid safely; what is
    ///    left is reported by the window (`src-tauri/src/quit.rs`).
    ///
    /// Both signals go only to the shell while it is not collected (`Reaper`).
    pub fn end(&self, programs: &[ProgramInfo]) {
        let session = {
            let mut inner = lock(&self.shared);
            inner.generation += 1;
            inner.session.take()
        };
        let Some(session) = session else {
            return;
        };
        #[cfg(windows)]
        let Session {
            master,
            input,
            mut killer,
            ..
        } = session;
        #[cfg(windows)]
        let _ = killer.kill();
        #[cfg(unix)]
        let Session {
            master,
            input,
            reaper,
            shell,
            ..
        } = session;
        #[cfg(unix)]
        reaper.signal(libc::SIGHUP);
        drop(input);
        drop(master);

        #[cfg_attr(windows, allow(unused_mut))]
        let mut watched = programs.to_vec();
        #[cfg(unix)]
        watched.extend(shell);
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline
            && watched
                .iter()
                .any(|program| procs::liveness(program) != Liveness::Ended)
        {
            thread::sleep(Duration::from_millis(100));
        }
        #[cfg(windows)]
        for program in programs {
            procs::kill(program);
        }
        #[cfg(unix)]
        reaper.signal(libc::SIGKILL);
    }
}
