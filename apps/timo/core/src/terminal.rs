//! The terminal: one shell in a PTY, the record of its output, and the clients watching it.
//!
//! Three threads serve each shell (`session`):
//! - input: writes keyboard bytes to the PTY, so a full PTY never blocks the core;
//! - output (`read_output`): reads the PTY, rewrites C1 controls (`stream::SevenBit`), passes
//!   the bytes to the clients and the record at once, and lets the screen parser read what is
//!   finished. When the PTY has no more output, what `SevenBit` still holds goes on as it is.
//!   A read that was interrupted is tried again; one that fails otherwise ends the reading,
//!   and the clients are told that output from there on is not shown;
//! - wait (`shell_ended`): waits for the shell to end. Once the OS has said so, the terminal
//!   stays as it is for the programs the shell left, which still get keys and the size:
//!   - Unix: until the PTY has no more output;
//!   - Windows: until none of them runs, since closing the console ends each program still
//!     attached to it (`ClosePseudoConsole`); then it closes the console and waits for the
//!     output to end.
//!
//!   Then it tells the clients, at that place in the output and in the record
//!   (`Step::Exited`). If the OS cannot say whether the shell ended, the clients are told so
//!   and the shell is kept as one that runs: no new shell starts.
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
//! Each attempt to start a shell, and each end Timo takes, gets a generation number of its
//! own; threads of any other generation do not touch the shared state. The output thread
//! keeps reading until the PTY closes, because on Windows closing the PTY can wait until its
//! output has been read.
//!
//! Ending the terminal (`Terminal::begin_end`) holds the shell still, checks what runs and
//! takes the shell in one step that a restart cannot come between, and holds keys back while
//! it checks. Once an end is taken, no shell starts and every later request waits for it.

use std::io::{self, Read};
use std::num::NonZeroU16;
use std::sync::{Arc, Mutex, MutexGuard};
#[cfg(windows)]
use std::thread;
#[cfg(windows)]
use std::time::Duration;

use bytes::Bytes;
use portable_pty::CommandBuilder;
use timo_ipc::{Agreed, ProgramInfo, Programs};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

use crate::procs::{self, Found};
use crate::replies::Replies;
use crate::restore::{Record, Screens};
use crate::stream::{CANCEL, Held, SevenBit};

mod session;

pub use session::Ending;
use session::{Drained, Process, Quit, Session, Still, spawn_session};

/// Lines kept above the screen. The window keeps the same number.
pub const SCROLLBACK_LINES: usize = 2000;

/// How often the wait thread looks whether the programs a shell left still run (Windows).
#[cfg(all(windows, not(test)))]
const LEFT_POLL: Duration = Duration::from_millis(500);
#[cfg(all(windows, test))]
const LEFT_POLL: Duration = Duration::from_millis(20);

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
    /// The OS said the shell ended, and its session is kept for the programs it left (see the
    /// module comment).
    left: bool,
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
    /// The end Timo took, once one was (`Terminal::begin_end`).
    quit: Option<Arc<Quit>>,
    generation: u64,
    /// The last generation given out, to a shell started or not.
    attempts: u64,
}

/// Where the programs that run in the terminal are looked for.
enum Root {
    /// No shell runs and nothing holds the terminal.
    Nothing,
    /// The shell runs; its process tells which console it is attached to (Windows).
    Shell(
        ProgramInfo,
        #[cfg_attr(unix, allow(dead_code))] Arc<Process>,
    ),
    /// Windows: the shell ended and the terminal is kept for what it left; the core's handle
    /// on it keeps its pid its own (`procs::walk_ended_in`).
    #[cfg(windows)]
    Left(ProgramInfo, Arc<Process>),
    /// What runs cannot be found out: the shell's process could not be read when it started,
    /// or (Unix) the shell ended while a program it left may still hold the terminal.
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
            left: false,
            ended: None,
            problems: Vec::new(),
            checks: 0,
            held_input: Vec::new(),
            quit: None,
            generation: 0,
            attempts: 0,
        }
    }

    /// A generation no shell had before.
    fn next_generation(&mut self) -> u64 {
        self.attempts += 1;
        self.attempts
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

    /// Whether a new shell may start now: false if one runs; an error once Timo took its end,
    /// while the last shell has not been seen to end with all its output, or while Timo
    /// checks what to end.
    fn may_restart(&self) -> io::Result<bool> {
        if self.quit.is_some() {
            return Err(io::Error::other("Timo is quitting"));
        }
        if self.session.is_some() && !self.left {
            return Ok(false);
        }
        if self.left || self.ended.is_none() {
            return Err(io::Error::other(
                "the shell ended, but a program it left still holds the terminal; a new shell \
                 can start once that has ended",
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
            (Some(session), _) if !self.left => match &session.shell {
                Some(shell) => Root::Shell(shell.clone(), Arc::clone(&session.process)),
                None => Root::Unknown,
            },
            #[cfg(windows)]
            (
                Some(Session {
                    shell: Some(shell),
                    process,
                    ..
                }),
                _,
            ) => Root::Left(shell.clone(), Arc::clone(process)),
            (None, Some(_)) => Root::Nothing,
            _ => Root::Unknown,
        }
    }

    /// Forgets everything shown so far: the terminal starts again empty, with a shell
    /// running.
    fn reset(&mut self) {
        self.seven_bit = SevenBit::default();
        self.held = Held::default();
        self.screens = new_screens(self.rows, self.cols);
        self.record = Record::new(self.rows, self.cols);
        self.left = false;
        self.ended = None;
        self.problems.clear();
    }
}

fn lock<T>(shared: &Mutex<T>) -> MutexGuard<'_, T> {
    shared
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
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

/// The output thread: reads the PTY until it has no more output, and passes what it reads
/// on; then sends on what `SevenBit` held. A read that was interrupted is tried again. A read
/// that fails otherwise ends the reading, and the clients are told that output from there on
/// is not shown. (portable-pty reads a PTY whose other side closed as having no more output:
/// EIO on Unix, a broken pipe on Windows.) Returns true if the PTY had no more output, false
/// if reading it failed: then a program may still hold its other side.
fn read_output(reader: &mut dyn Read, shared: &Mutex<Inner>, generation: u64) -> bool {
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
    let ended = failed.is_none();
    let mut inner = lock(shared);
    if inner.generation != generation {
        return ended;
    }
    let replies = inner.output_end();
    inner.reply(replies);
    if let Some(e) = failed {
        inner.problem(format!(
            "the terminal's output can no longer be read ({e}); what the shell writes from here \
             on is not shown"
        ));
    }
    ended
}

/// The wait thread, once the wait for the shell returned (see the module comment).
/// `left_running` says how many programs the shell left still run, None if that cannot be
/// found out (asked on Windows only).
fn shell_ended(
    shared: &Mutex<Inner>,
    generation: u64,
    end: io::Result<Option<u32>>,
    drained: &Drained,
    #[cfg_attr(unix, allow(unused_mut, unused_variables))] mut left_running: impl FnMut()
        -> Option<usize>,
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
    {
        let mut inner = lock(shared);
        if inner.generation != generation {
            return;
        }
        inner.left = true;
    }
    // Every byte of the terminal goes out before the news that the shell ended, however long
    // a program the shell left keeps the terminal. Until then no new shell starts. If its
    // output could not be read to the end, a program the shell left may still use it: closing
    // the PTY would send it an end of input (VEOF) and hang it up, so the terminal stays as
    // it is until Timo quits.
    #[cfg(unix)]
    if !drained.wait() {
        let mut inner = lock(shared);
        if inner.generation == generation {
            inner.problem(
                "the shell ended, but the terminal's output could not be read to its end, so \
                 whether a program the shell started still uses the terminal cannot be found \
                 out; the terminal stays open and no new shell starts in it until Timo quits"
                    .into(),
            );
        }
        return;
    }
    #[cfg(windows)]
    if !wait_until_nothing_left(shared, generation, &mut left_running) {
        return;
    }
    let session = {
        let mut inner = lock(shared);
        if inner.generation != generation {
            return;
        }
        inner.left = false;
        inner.session.take()
    };
    // Close the PTY outside the lock: on Windows closing it can wait until its output has
    // been read, which the output thread needs the lock for.
    drop(session);
    #[cfg(windows)]
    let _ = drained.wait();
    let mut inner = lock(shared);
    if inner.generation == generation {
        inner.shell_exited(code);
    }
}

/// Windows: waits until none of the programs the shell left runs. Returns false if Timo took
/// the terminal meanwhile (another generation). If what runs cannot be found out, the clients
/// are told once, and the console stays open: closing it would end what still runs in it.
#[cfg(windows)]
fn wait_until_nothing_left(
    shared: &Mutex<Inner>,
    generation: u64,
    left_running: &mut impl FnMut() -> Option<usize>,
) -> bool {
    let mut told = false;
    loop {
        let running = left_running();
        let mut inner = lock(shared);
        if inner.generation != generation {
            return false;
        }
        match running {
            Some(0) => return true,
            Some(_) => {}
            None if !told => {
                told = true;
                inner.problem(
                    "the shell ended, and whether what it started still runs cannot be found \
                     out; the terminal stays open, since closing it would end what still runs \
                     in it"
                        .into(),
                );
            }
            None => {}
        }
        drop(inner);
        thread::sleep(LEFT_POLL);
    }
}

impl Terminal {
    pub fn start(rows: u16, cols: u16, command: ShellCommand) -> io::Result<Self> {
        let (rows, cols) = (rows.max(1), cols.max(1));
        let shared = Arc::new(Mutex::new(Inner::new(rows, cols)));
        let started = {
            let mut inner = lock(&shared);
            match spawn_session(&shared, 0, rows, cols, command()) {
                Ok(session) => {
                    inner.session = Some(session);
                    Ok(())
                }
                Err(failed) => Err(failed),
            }
        };
        started.map_err(session::Failed::close)?;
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
    /// in the terminal, the shell's or those it left, get the size first: if the PTY cannot
    /// take it, nothing changes, and the same size asked for again is tried again.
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

    /// Keys for the shell, or for what it left. While Timo checks what to end before it
    /// quits, they wait, and go on if nothing is ended; once it took the end, they are
    /// dropped.
    pub fn input(&self, bytes: &[u8]) {
        let mut inner = lock(&self.shared);
        if inner.quit.is_some() {
            return;
        }
        if inner.checks > 0 {
            inner.held_input.extend_from_slice(bytes);
        } else if let Some(session) = &inner.session {
            let _ = session.input.send(bytes.to_vec());
        }
    }

    /// Starts a new shell if the last one ended (`Inner::may_restart`). Attached clients get a
    /// reset and then `ShellStarted`. Returns false if a shell was already running: then
    /// nothing is sent. If no shell can be started, nothing changes: the record and the
    /// screen stay, and the attempt's threads, if any started, change nothing either.
    pub fn restart(&self) -> io::Result<bool> {
        let mut inner = lock(&self.shared);
        if !inner.may_restart()? {
            return Ok(false);
        }
        let next = inner.next_generation();
        // The new shell's threads wait for this lock, so they start with the new generation.
        let session =
            match spawn_session(&self.shared, next, inner.rows, inner.cols, (self.command)()) {
                Ok(session) => session,
                Err(failed) => {
                    drop(inner);
                    return Err(failed.close());
                }
            };
        inner.generation = next;
        inner.reset();
        inner.session = Some(session);
        // Clients that stay attached reset their terminal; the new record starts empty,
        // which a client that attaches later reads as a reset terminal.
        inner.broadcast(Event::Output(Bytes::from_static(b"\x1bc")));
        inner.broadcast(Event::ShellStarted);
        Ok(true)
    }

    /// Programs running besides the shell (zm-docs DEC-0290 2): every process under it, or
    /// under the shell that ended (Windows). Unknown if the shell's process, the process list
    /// or a process that may be under the shell cannot be read, or (Unix) if the shell ended
    /// while the terminal still has output to give (a program it left may still run).
    pub fn running_programs(&self) -> Programs {
        let root = lock(&self.shared).root();
        programs(walk(root, &[]))
    }

    /// Starts ending the terminal, if the person agreed to end what runs now (zm-docs
    /// DEC-0290 2):
    /// 1. Keys wait and no new shell starts, so nothing typed now starts a program the check
    ///    does not see.
    /// 2. Hold the shell still (`Process::hold_still`): it starts nothing, so no program the
    ///    person was not asked about, such as the next of programs given to it before, can
    ///    start until it is ended. If it cannot be held still, what runs is answered as not
    ///    known, and only agreeing to end anything ends it.
    /// 3. List what runs, outside the lock (it takes a while). A program that runs may still
    ///    start others; they run under it.
    /// 4. If each program is one they agreed to or runs under one (or they agreed to
    ///    anything), and the shell is still the one listed (the same generation): take the
    ///    shell, held still, so `Ending::finish` ends that shell and nothing that replaced
    ///    it. No shell starts from then on. Otherwise end nothing, let the shell go on and
    ///    the keys that waited go to it, and answer what runs, to ask again with.
    ///
    /// A request that comes once an end was taken waits for that end (`Ending::finish`).
    pub fn begin_end(&self, agreed: &Agreed) -> Result<Ending, Programs> {
        self.begin_end_with(agreed, Process::hold_still, walk)
    }

    fn begin_end_with(
        &self,
        agreed: &Agreed,
        hold_still: impl FnOnce(&Arc<Process>) -> io::Result<Still>,
        walk: impl FnOnce(Root, &[ProgramInfo]) -> Option<Vec<Found>>,
    ) -> Result<Ending, Programs> {
        let (anything, list) = match agreed {
            Agreed::Anything => (true, &[][..]),
            Agreed::Only(list) => (false, list.as_slice()),
        };
        let (generation, running) = {
            let mut inner = lock(&self.shared);
            if let Some(quit) = &inner.quit {
                return Ok(Ending::joined(quit));
            }
            inner.checks += 1;
            let running = match &inner.session {
                Some(session) if !inner.left => Some(Arc::clone(&session.process)),
                _ => None,
            };
            (inner.generation, running)
        };
        let still = match running {
            Some(process) => hold_still(&process).map(Some),
            None => Ok(None),
        };
        let held = still.is_ok();
        let still = still.ok().flatten();
        let root = lock(&self.shared).root();
        let found = walk(root, list);
        let all_agreed = anything
            || (held
                && found
                    .as_ref()
                    .is_some_and(|found| found.iter().all(|f| f.agreed)));
        let mut programs = programs(found);
        programs.known &= held;

        let mut inner = lock(&self.shared);
        inner.checks -= 1;
        if let Some(quit) = &inner.quit {
            let joined = Ending::joined(quit);
            drop(inner);
            drop(still);
            return Ok(joined);
        }
        if all_agreed && inner.generation == generation {
            let quit = Quit::new(programs);
            inner.quit = Some(Arc::clone(&quit));
            inner.generation = inner.next_generation();
            inner.held_input.clear();
            let session = inner.session.take();
            return Ok(Ending::owner(session, still, &quit));
        }
        if inner.checks == 0 {
            let held = std::mem::take(&mut inner.held_input);
            if !held.is_empty()
                && let Some(session) = &inner.session
            {
                let _ = session.input.send(held);
            }
        }
        drop(inner);
        drop(still);
        Err(programs)
    }
}

/// The programs under `root`, each marked whether it is one of `agreed` or under one. None if
/// that cannot be found out.
fn walk(root: Root, agreed: &[ProgramInfo]) -> Option<Vec<Found>> {
    match root {
        Root::Nothing => Some(Vec::new()),
        #[cfg(windows)]
        Root::Shell(shell, process) => procs::walk_in(&shell, process.console(), agreed),
        #[cfg(unix)]
        Root::Shell(shell, _) => procs::walk(&shell, agreed),
        #[cfg(windows)]
        Root::Left(shell, process) => procs::walk_ended_in(&shell, process.console(), agreed),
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
