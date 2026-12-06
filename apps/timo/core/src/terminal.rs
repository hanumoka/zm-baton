//! The terminal: one shell in a PTY, the record of its output, and the clients watching it.
//!
//! Three threads serve each shell:
//! - input: writes keyboard bytes to the PTY, so a full PTY never blocks the core;
//! - output (`read_output`): reads the PTY, rewrites C1 controls (`stream::SevenBit`), passes
//!   the bytes to the clients and the record at once, and lets the screen parser read what is
//!   finished. When the PTY has no more output, what `SevenBit` still holds goes on as it is.
//!   A read that was interrupted is tried again; one that fails otherwise ends the reading,
//!   and the clients are told that output from there on is not shown;
//! - wait (`shell_ended`): waits for the shell to end. Once the OS has said so, it closes the
//!   PTY, waits for the output thread to read the PTY to its end, however long a program the
//!   shell left keeps the terminal, and then tells the clients, at that place in the output
//!   and in the record (`Step::Exited`). If the OS cannot say whether the shell ended, the
//!   clients are told so and the shell is kept as one that runs: no new shell starts.
//!
//! A client that attaches gets the record (`restore::Record`) and then the live output, both
//! from one locked moment, so nothing is lost or sent twice. Size changes reach every client
//! the same way, between the output they came between (`Event::Resized`): a window changes its
//! size only when the core tells it, so it reads every byte at the size the record has for it.
//!
//! The core answers the terminal queries it knows itself, attached window or not (see
//! `replies`); the window leaves those to the core. So an answer never depends on a window
//! that may close before it answers.
//!
//! Restarting the shell bumps a generation number; threads of an older shell then stop
//! touching the shared state. The output thread keeps reading until the PTY closes, because
//! on Windows closing the PTY can wait until its output has been read.
//!
//! Ending the terminal (`Terminal::begin_end`) checks what runs and takes the shell in one
//! step that a restart cannot come between, and holds keys back while it checks.

use std::io::{self, Read, Write};
use std::num::NonZeroU16;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use bytes::Bytes;
#[cfg(windows)]
use portable_pty::ChildKiller;
use portable_pty::{CommandBuilder, MasterPty, PtySize, native_pty_system};
use timo_ipc::{Agreed, ProgramInfo, Programs};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

use crate::procs::{self, Found, Liveness};
use crate::replies::Replies;
use crate::restore::{Record, Screens};
use crate::stream::{CANCEL, Held, SevenBit};

/// Lines kept above the screen. The window keeps the same number.
pub const SCROLLBACK_LINES: usize = 2000;

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Output(Bytes),
    /// The terminal has this size from here on.
    Resized {
        rows: u16,
        cols: u16,
    },
    /// The OS said the shell ended, with its exit code if it gave one; the terminal's output
    /// has all been sent.
    ShellExited(Option<u32>),
    /// A new shell runs after a restart; the terminal was reset just before.
    ShellStarted,
    /// Something went wrong with the shell that the core cannot repair.
    Problem(String),
}

/// What a client gets when it attaches.
pub struct Attachment {
    /// The record of the output; send it before any event. It ends with `Step::Exited` if
    /// the shell has ended.
    pub record: Record,
    pub events: UnboundedReceiver<Event>,
    /// What went wrong with this shell so far (`Event::Problem`). Send it after the record.
    pub problems: Vec<String>,
}

pub type ShellCommand = Arc<dyn Fn() -> CommandBuilder + Send + Sync>;

type ShellChild = Box<dyn portable_pty::Child + Send + Sync>;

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
    /// The exit of the last shell, once the OS said it ended and the terminal's output has
    /// all been sent. None while it runs, and while a program it left still holds the
    /// terminal.
    ended: Option<Option<u32>>,
    /// What went wrong with this shell, for clients that attach later.
    problems: Vec<String>,
    /// How many shutdown checks run (`Terminal::begin_end`). Meanwhile keys wait in
    /// `held_input` and no new shell starts.
    checks: usize,
    held_input: Vec<u8>,
    generation: u64,
}

/// Where the programs that run in the terminal are looked for.
enum Root {
    /// No shell runs and nothing holds the terminal.
    Nothing,
    Shell(ProgramInfo),
    /// What runs cannot be found out: the shell's process could not be read when it started,
    /// or the shell ended while a program it left may still hold the terminal.
    Unknown,
}

impl Inner {
    fn new(rows: u16, cols: u16) -> Self {
        Self {
            seven_bit: SevenBit::default(),
            held: Held::default(),
            screens: new_screens(rows, cols),
            record: Record::new(rows, cols),
            rows,
            cols,
            subscribers: Vec::new(),
            session: None,
            ended: None,
            problems: Vec::new(),
            checks: 0,
            held_input: Vec::new(),
            generation: 0,
        }
    }

    fn broadcast(&mut self, event: Event) {
        self.subscribers
            .retain(|subscriber| subscriber.send(event.clone()).is_ok());
    }

    /// Takes one read of the PTY. Returns the answers to the queries in it.
    fn output(&mut self, read: &[u8]) -> Vec<u8> {
        let sent = self.seven_bit.convert(read);
        self.pass_on(sent)
    }

    /// The PTY has no more output: what `SevenBit` holds goes on as it is.
    fn output_end(&mut self) -> Vec<u8> {
        let rest = self.seven_bit.finish();
        self.pass_on(rest)
    }

    /// Sends converted output to the clients and the record, and lets the screen parser read
    /// what is finished. Returns the answers to the queries in it.
    fn pass_on(&mut self, mut sent: Vec<u8>) -> Vec<u8> {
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

    /// Sends the terminal's answers to queries to the shell.
    fn reply(&self, replies: Vec<u8>) {
        if !replies.is_empty()
            && let Some(session) = &self.session
        {
            let _ = session.input.send(replies);
        }
    }

    fn problem(&mut self, message: String) {
        self.problems.push(message.clone());
        self.broadcast(Event::Problem(message));
    }

    fn shell_exited(&mut self, code: Option<u32>) {
        self.ended = Some(code);
        self.record.push_exit(code);
        self.broadcast(Event::ShellExited(code));
    }

    /// Whether a new shell may start now: false if one runs; an error while the last one
    /// has not been seen to end with all its output, or while Timo checks what to end.
    fn may_restart(&self) -> io::Result<bool> {
        if self.session.is_some() {
            return Ok(false);
        }
        if self.ended.is_none() {
            return Err(io::Error::other(
                "the shell ended, but the terminal still has output to give, from a program the \
                 shell left; a new shell can start once that has ended",
            ));
        }
        if self.checks > 0 {
            return Err(io::Error::other(
                "Timo is checking what to end before it quits",
            ));
        }
        Ok(true)
    }

    fn root(&self) -> Root {
        match (&self.session, self.ended) {
            (Some(session), _) => match &session.shell {
                Some(shell) => Root::Shell(shell.clone()),
                None => Root::Unknown,
            },
            (None, Some(_)) => Root::Nothing,
            (None, None) => Root::Unknown,
        }
    }

    /// Forgets everything shown so far: the terminal starts again empty, with a shell
    /// running.
    fn reset(&mut self) {
        self.seven_bit = SevenBit::default();
        self.held = Held::default();
        self.screens = new_screens(self.rows, self.cols);
        self.record = Record::new(self.rows, self.cols);
        self.ended = None;
        self.problems.clear();
    }
}

/// What the terminal needs of the core's side of a PTY. Dropping it closes that side.
trait Pty: Send {
    fn resize(&self, rows: u16, cols: u16) -> io::Result<()>;
}

impl Pty for Box<dyn MasterPty + Send> {
    fn resize(&self, rows: u16, cols: u16) -> io::Result<()> {
        MasterPty::resize(&**self, pty_size(rows, cols)).map_err(other)
    }
}

struct Session {
    pty: Box<dyn Pty>,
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

/// The shell's pid, and whether a signal may still go to it. That stops when the wait thread
/// collects the shell, which frees the pid for other processes, and when the OS cannot say
/// whether the shell ended. Collecting happens only while `collected` is locked, so a signal
/// sent while it is locked and false reaches the shell and nothing else.
#[cfg(unix)]
struct Reaper {
    pid: Option<i32>,
    collected: Mutex<bool>,
}

#[cfg(unix)]
impl Reaper {
    /// Waits until the shell has ended, without collecting it. Err if the OS cannot say.
    fn wait_for_end(&self, pid: i32) -> io::Result<()> {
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
            if result == 0 {
                return Ok(());
            }
            let e = io::Error::last_os_error();
            if e.kind() != io::ErrorKind::Interrupted {
                return Err(e);
            }
        }
    }

    /// Sends `signal` to the shell if it has not been collected.
    fn signal(&self, signal: libc::c_int) {
        let Some(pid) = self.pid else {
            return;
        };
        let collected = lock(&self.collected);
        if !*collected {
            // SAFETY: the shell is not collected, so `pid` is still the shell's.
            unsafe { libc::kill(pid, signal) };
        }
    }
}

fn lock<T>(shared: &Mutex<T>) -> MutexGuard<'_, T> {
    shared
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Set when the output thread of one shell has read its PTY to the end.
#[derive(Default)]
struct Drained {
    done: Mutex<bool>,
    changed: Condvar,
}

impl Drained {
    fn set(&self) {
        *lock(&self.done) = true;
        self.changed.notify_all();
    }

    /// Waits until it is set.
    fn wait(&self) {
        let done = lock(&self.done);
        drop(
            self.changed
                .wait_while(done, |done| !*done)
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
        );
    }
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
    let child = pair.slave.spawn_command(command).map_err(other)?;
    // Keep no slave handle here, so the PTY ends when the shell's side closes.
    drop(pair.slave);
    serve_session(shared, generation, pair.master, child).map_err(|(e, child)| {
        // The shell started but cannot be served: end it and collect it, on a thread of its
        // own so nothing waits here. Until it is collected its pid is its own.
        if let Some(mut child) = child {
            let _ = thread::Builder::new()
                .name("timo-shell-cleanup".into())
                .spawn(move || {
                    let _ = child.kill();
                    let _ = child.wait();
                });
        }
        e
    })
}

/// Starts the threads of one shell (see the module comment). On failure the shell is handed
/// back, if it was not handed to a thread yet, to be ended.
fn serve_session(
    shared: &Arc<Mutex<Inner>>,
    generation: u64,
    master: Box<dyn MasterPty + Send>,
    child: ShellChild,
) -> Result<Session, (io::Error, Option<ShellChild>)> {
    let shell = child.process_id().and_then(procs::lookup);
    #[cfg(windows)]
    let killer = child.clone_killer();
    #[cfg(unix)]
    let reaper = Arc::new(Reaper {
        pid: child.process_id().and_then(|pid| i32::try_from(pid).ok()),
        collected: Mutex::new(false),
    });
    let mut reader = match master.try_clone_reader() {
        Ok(reader) => reader,
        Err(e) => return Err((other(e), Some(child))),
    };
    let mut writer = match master.take_writer() {
        Ok(writer) => writer,
        Err(e) => return Err((other(e), Some(child))),
    };
    let drained = Arc::new(Drained::default());

    let (input, input_rx) = mpsc::channel::<Vec<u8>>();
    let started = thread::Builder::new()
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
        });
    if let Err(e) = started {
        return Err((e, Some(child)));
    }

    let output_shared = Arc::clone(shared);
    let output_drained = Arc::clone(&drained);
    let started = thread::Builder::new()
        .name("timo-pty-output".into())
        .spawn(move || {
            read_output(&mut *reader, &output_shared, generation);
            output_drained.set();
        });
    if let Err(e) = started {
        return Err((e, Some(child)));
    }

    let exit_shared = Arc::clone(shared);
    #[cfg(unix)]
    let wait_reaper = Arc::clone(&reaper);
    let mut child = child;
    thread::Builder::new()
        .name("timo-shell-wait".into())
        .spawn(move || {
            #[cfg(unix)]
            let end = wait_for_shell(&mut child, &wait_reaper);
            #[cfg(windows)]
            let end = wait_for_shell(&mut child);
            shell_ended(&exit_shared, generation, end, &drained);
        })
        .map_err(|e| (e, None))?;

    Ok(Session {
        pty: Box::new(master),
        input,
        #[cfg(windows)]
        killer,
        #[cfg(unix)]
        reaper,
        shell,
    })
}

/// The output thread: reads the PTY until it has no more output, and passes what it reads
/// on; then sends on what `SevenBit` held. A read that was interrupted is tried again. A read
/// that fails otherwise ends the reading, and the clients are told that output from there on
/// is not shown. (portable-pty reads a PTY whose other side closed as having no more output:
/// EIO on Unix, a broken pipe on Windows.)
fn read_output(reader: &mut dyn Read, shared: &Mutex<Inner>, generation: u64) {
    let mut buf = vec![0u8; 64 * 1024];
    let failed = loop {
        let n = match reader.read(&mut buf) {
            Ok(0) => break None,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => break Some(e),
        };
        let mut inner = lock(shared);
        if inner.generation == generation {
            let replies = inner.output(&buf[..n]);
            inner.reply(replies);
        }
    };
    let mut inner = lock(shared);
    if inner.generation != generation {
        return;
    }
    let replies = inner.output_end();
    inner.reply(replies);
    if let Some(e) = failed {
        inner.problem(format!(
            "the terminal's output can no longer be read ({e}); what the shell writes from here \
             on is not shown"
        ));
    }
}

/// Waits for the shell to end. Ok with its exit code, None if the OS gave none, once the OS
/// said it ended; Err if the OS cannot say.
#[cfg(unix)]
fn wait_for_shell(child: &mut ShellChild, reaper: &Reaper) -> io::Result<Option<u32>> {
    if let Some(pid) = reaper.pid
        && let Err(e) = reaper.wait_for_end(pid)
    {
        // Not known to have ended; and the pid may no longer be the shell's.
        *lock(&reaper.collected) = true;
        return Err(e);
    }
    let mut collected = lock(&reaper.collected);
    let status = child.wait();
    *collected = true;
    match status {
        Ok(status) => Ok(Some(status.exit_code())),
        // waitid said it ended; only the code is missing.
        Err(_) if reaper.pid.is_some() => Ok(None),
        Err(e) => Err(e),
    }
}

#[cfg(windows)]
fn wait_for_shell(child: &mut ShellChild) -> io::Result<Option<u32>> {
    child.wait().map(|status| Some(status.exit_code()))
}

/// The wait thread, once the wait for the shell returned (see the module comment).
fn shell_ended(
    shared: &Mutex<Inner>,
    generation: u64,
    end: io::Result<Option<u32>>,
    drained: &Drained,
) {
    let code = match end {
        Ok(code) => code,
        Err(e) => {
            // The shell is kept as one that runs: keys still reach the terminal, no new
            // shell starts, and quitting Timo ends it as one that runs.
            let mut inner = lock(shared);
            if inner.generation == generation {
                inner.problem(format!(
                    "whether the shell ended cannot be found out ({e}); a new shell cannot be \
                     started in this terminal"
                ));
            }
            return;
        }
    };
    let session = {
        let mut inner = lock(shared);
        if inner.generation != generation {
            return;
        }
        inner.session.take()
    };
    // Close the PTY outside the lock: on Windows closing it can wait until its output has
    // been read, which the output thread needs the lock for.
    drop(session);
    // Every byte of the terminal goes out before the news that the shell ended, however long
    // a program the shell left keeps the terminal. Until then no new shell starts.
    drained.wait();
    let mut inner = lock(shared);
    if inner.generation == generation {
        inner.shell_exited(code);
    }
}

/// A terminal whose shell was taken to be ended (`Terminal::begin_end`).
pub struct Ending {
    session: Option<Session>,
    /// What ran under the shell when it was checked.
    pub programs: Programs,
}

impl Ending {
    /// Ends the shell that was taken and, on Windows, the programs listed under it. Blocks
    /// for up to about two seconds.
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
    pub fn finish(self) {
        let Some(session) = self.session else {
            return;
        };
        #[cfg(windows)]
        let Session {
            pty,
            input,
            mut killer,
            ..
        } = session;
        #[cfg(windows)]
        let _ = killer.kill();
        #[cfg(unix)]
        let Session {
            pty,
            input,
            reaper,
            shell,
            ..
        } = session;
        #[cfg(unix)]
        reaper.signal(libc::SIGHUP);
        drop(input);
        drop(pty);

        let programs = &self.programs.programs;
        #[cfg_attr(windows, allow(unused_mut))]
        let mut watched = programs.clone();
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

impl Terminal {
    pub fn start(rows: u16, cols: u16, command: ShellCommand) -> io::Result<Self> {
        let (rows, cols) = (rows.max(1), cols.max(1));
        let shared = Arc::new(Mutex::new(Inner::new(rows, cols)));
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
            problems: inner.problems.clone(),
        }
    }

    /// Changes the size, and tells every client at this place in the output. The programs
    /// in the terminal get the size first: if the PTY cannot take it, nothing changes, and
    /// the same size asked for again is tried again.
    pub fn resize(&self, rows: u16, cols: u16) -> io::Result<()> {
        let mut inner = lock(&self.shared);
        let (rows, cols) = (rows.max(1), cols.max(1));
        if (rows, cols) == (inner.rows, inner.cols) {
            return Ok(());
        }
        if let Some(session) = &inner.session {
            session.pty.resize(rows, cols)?;
        }
        inner.rows = rows;
        inner.cols = cols;
        inner.screens.set_size(non_zero(rows), non_zero(cols));
        inner.record.push_resize(rows, cols);
        inner.broadcast(Event::Resized { rows, cols });
        Ok(())
    }

    /// Keys for the shell. While Timo checks what to end before it quits, they wait, and go
    /// on if nothing is ended.
    pub fn input(&self, bytes: &[u8]) {
        let mut inner = lock(&self.shared);
        if inner.checks > 0 {
            inner.held_input.extend_from_slice(bytes);
        } else if let Some(session) = &inner.session {
            let _ = session.input.send(bytes.to_vec());
        }
    }

    /// Starts a new shell if the last one ended (`Inner::may_restart`). Attached clients get a
    /// reset and then `ShellStarted`. Returns false if a shell was already running: then
    /// nothing is sent. If no shell can be started, nothing changes: the record and the
    /// screen stay.
    pub fn restart(&self) -> io::Result<bool> {
        let mut inner = lock(&self.shared);
        if !inner.may_restart()? {
            return Ok(false);
        }
        // The new shell's threads wait for this lock, so they start with the new generation.
        let next = inner.generation + 1;
        let session = spawn_session(&self.shared, next, inner.rows, inner.cols, (self.command)())?;
        inner.generation = next;
        inner.reset();
        inner.session = Some(session);
        // Clients that stay attached reset their terminal; the new record starts empty,
        // which a client that attaches later reads as a reset terminal.
        inner.broadcast(Event::Output(Bytes::from_static(b"\x1bc")));
        inner.broadcast(Event::ShellStarted);
        Ok(true)
    }

    /// Programs running besides the shell (zm-docs DEC-0290 2): every process under it.
    /// Unknown if the shell's process, the process list or a process that may be under the
    /// shell cannot be read, or if the shell ended while the terminal still has output to
    /// give (a program it left may still run).
    pub fn running_programs(&self) -> Programs {
        let root = lock(&self.shared).root();
        programs(walk(root, &[]))
    }

    /// Starts ending the terminal, if the person agreed to end what runs now (zm-docs
    /// DEC-0290 2):
    /// 1. Keys wait and no new shell starts, so nothing typed now starts a program the check
    ///    does not see.
    /// 2. List what runs, outside the lock (it takes a while).
    /// 3. If each program is one they agreed to or runs under one (or they agreed to
    ///    anything), and the shell is still the one listed (the same generation): take the
    ///    shell, so `Ending::finish` ends that shell and nothing that replaced it. Keys that
    ///    waited go with it. Otherwise end nothing, let the keys that waited go on, and
    ///    answer what runs, to ask again with.
    ///
    /// What a program that already runs starts by itself after the list is not seen.
    pub fn begin_end(&self, agreed: &Agreed) -> Result<Ending, Programs> {
        self.begin_end_with(agreed, walk)
    }

    fn begin_end_with(
        &self,
        agreed: &Agreed,
        walk: impl FnOnce(Root, &[ProgramInfo]) -> Option<Vec<Found>>,
    ) -> Result<Ending, Programs> {
        let (anything, list) = match agreed {
            Agreed::Anything => (true, &[][..]),
            Agreed::Only(list) => (false, list.as_slice()),
        };
        let (generation, root) = {
            let mut inner = lock(&self.shared);
            inner.checks += 1;
            (inner.generation, inner.root())
        };
        let found = walk(root, list);
        let all_agreed = anything
            || found
                .as_ref()
                .is_some_and(|found| found.iter().all(|f| f.agreed));
        let programs = programs(found);

        let mut inner = lock(&self.shared);
        inner.checks -= 1;
        if all_agreed && inner.generation == generation {
            inner.generation += 1;
            inner.held_input.clear();
            let session = inner.session.take();
            return Ok(Ending { session, programs });
        }
        if inner.checks == 0 {
            let held = std::mem::take(&mut inner.held_input);
            if !held.is_empty()
                && let Some(session) = &inner.session
            {
                let _ = session.input.send(held);
            }
        }
        Err(programs)
    }
}

/// The programs under `root`, each marked whether it is one of `agreed` or under one. None if
/// that cannot be found out.
fn walk(root: Root, agreed: &[ProgramInfo]) -> Option<Vec<Found>> {
    match root {
        Root::Nothing => Some(Vec::new()),
        Root::Shell(shell) => procs::walk(&shell, agreed),
        Root::Unknown => None,
    }
}

fn programs(found: Option<Vec<Found>>) -> Programs {
    match found {
        Some(found) => Programs {
            known: true,
            programs: found.into_iter().map(|f| f.program).collect(),
        },
        None => Programs {
            known: false,
            programs: Vec::new(),
        },
    }
}

#[cfg(test)]
mod tests;
