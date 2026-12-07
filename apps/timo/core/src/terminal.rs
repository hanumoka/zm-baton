//! The terminal: one shell in a PTY, the record of its output, and the clients watching it.
//!
//! Three threads serve each shell (`session`):
//! - input: writes keyboard bytes to the PTY, so a full PTY never blocks the core;
//! - output (`read_output`): reads the PTY, rewrites C1 controls (`stream::SevenBit`), passes
//!   the bytes to the clients and the record at once, and lets the screen parser read what is
//!   finished. When the PTY has no more output, what `SevenBit` still holds goes on as it is.
//!   A read that was interrupted is tried again; one that fails otherwise ends the reading,
//!   and the clients are told that output from there on is not shown;
//! - wait (`shell_ended`): waits for the shell to end. Once Windows has said so, the terminal
//!   stays as it is for the programs the shell left on its console, which still get keys and
//!   the size, until none is attached to it: closing the console tells each program still
//!   attached to close (`ClosePseudoConsole`). Then it closes the console, waits for the
//!   output to end, and tells the clients, at that place in the output and in the record
//!   (`Step::Exited`). A shell that ended is kept, with the core's handle on it, as long as a
//!   program it started still runs outside its console (`Earlier`), so that program is still
//!   listed. If the OS cannot say whether the shell ended, the clients are told so and the
//!   shell is kept as one that runs: no new shell starts.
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
//! Each attempt to start a shell gets a generation number of its own; threads of any other
//! generation do not touch the shared state. The output thread keeps reading until the PTY
//! closes, because closing the PTY can wait until its output has been read.
//!
//! Ending the terminal (`Terminal::begin_end`) takes the shell at once, under the lock, so no
//! restart and no key comes after it, and then lists what runs, to tell the window. The
//! person agreed to end everything that runs in the terminal (zm-docs DEC-0300). Once an end
//! is taken, no shell starts and every later request waits for it. The wait thread then
//! leaves the shell to the end (`Inner::serves`), and the output thread goes on passing what
//! the terminal writes to the clients and the record until the PTY closes, so they get the
//! last of it.

use std::io::{self, Read};
use std::num::NonZeroU16;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::Duration;

use bytes::Bytes;
use portable_pty::CommandBuilder;
use timo_ipc::{ProgramInfo, Programs};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

use crate::procs::{self, Found};
use crate::replies::Replies;
use crate::restore::{Record, Screens};
use crate::stream::{CANCEL, Held, SevenBit};

mod session;

pub use session::Ending;
use session::{Drained, Listing, Process, Quit, Session, spawn_session};

/// Lines kept above the screen. The window keeps the same number.
pub const SCROLLBACK_LINES: usize = 2000;

/// How often the wait thread looks whether the programs a shell left are still attached.
#[cfg(not(test))]
const LEFT_POLL: Duration = Duration::from_millis(500);
#[cfg(test)]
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
    /// The `timo-core` that counts what is attached to the console (`console_clients`).
    counter: Option<PathBuf>,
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
    /// The end Timo took, once one was (`Terminal::begin_end`).
    quit: Option<Arc<Quit>>,
    /// Shells that ended, kept for the programs they started that still run (`Earlier`).
    earlier: Vec<Earlier>,
    generation: u64,
    /// The last generation given out, to a shell started or not.
    attempts: u64,
}

/// A shell that ended while a program it started still ran outside its console, such as a
/// window it opened. The core's handle on it keeps its pid its own, so what is found under it
/// has that shell for its parent (`procs::under_held`).
#[derive(Clone)]
struct Earlier {
    shell: ProgramInfo,
    /// Held only so the shell's pid stays its own.
    _process: Arc<Process>,
}

/// Where the programs that run in the terminal are looked for.
enum Root {
    /// No shell runs and nothing holds the terminal.
    Nothing,
    /// The shell runs; its process tells which console it is attached to.
    Shell(ProgramInfo, Arc<Process>),
    /// The shell ended and the terminal is kept for what it left; the core's handle on it
    /// keeps its pid its own (`procs::walk_ended_in`).
    Left(ProgramInfo, Arc<Process>),
    /// What runs cannot be found out: the shell's process could not be read when it started.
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
            quit: None,
            earlier: Vec::new(),
            generation: 0,
            attempts: 0,
        }
    }

    /// Whether the shell of `generation` is the terminal's and Timo has not taken its end.
    /// Once Timo has, only the output thread goes on (see the module comment).
    fn serves(&self, generation: u64) -> bool {
        self.generation == generation && self.quit.is_none()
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
    /// or while the last shell has not been seen to end with all its output.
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
        Ok(true)
    }

    fn root(&self) -> Root {
        match (&self.session, self.ended) {
            (Some(session), _) if !self.left => match &session.shell {
                Some(shell) => Root::Shell(shell.clone(), Arc::clone(&session.process)),
                None => Root::Unknown,
            },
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
/// is not shown. (portable-pty reads a pseudoconsole that closed, a broken pipe, as having no
/// more output.) Returns true if the PTY had no more output, false if reading it failed.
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
/// `left_running` says how many programs the shell left are attached to the console, None if
/// that cannot be found out.
fn shell_ended(
    shared: &Mutex<Inner>,
    generation: u64,
    end: io::Result<Option<u32>>,
    drained: &Drained,
    mut left_running: impl FnMut() -> Option<usize>,
) {
    let code = match end {
        Ok(code) => code,
        Err(e) => {
            // The shell is kept as one that runs: keys still reach the terminal, no new
            // shell starts, and quitting Timo ends it as one that runs.
            let mut inner = lock(shared);
            if inner.serves(generation) {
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
        if !inner.serves(generation) {
            return;
        }
        inner.left = true;
    }
    // Every byte of the terminal goes out before the news that the shell ended, however long
    // a program the shell left keeps the terminal. Until then no new shell starts.
    if !wait_until_nothing_left(shared, generation, &mut left_running) {
        return;
    }
    let (session, earlier) = {
        let mut inner = lock(shared);
        if !inner.serves(generation) {
            return;
        }
        inner.left = false;
        (inner.session.take(), inner.earlier.clone())
    };
    let ended = session.as_ref().and_then(|session| {
        Some(Earlier {
            shell: session.shell.clone()?,
            _process: Arc::clone(&session.process),
        })
    });
    // Close the PTY outside the lock: closing it can wait until its output has been read,
    // which the output thread needs the lock for.
    drop(session);
    let _ = drained.wait();
    let earlier = still_starting_programs(earlier.into_iter().chain(ended));
    let mut inner = lock(shared);
    if inner.serves(generation) {
        inner.earlier = earlier;
        inner.shell_exited(code);
    }
}

/// The shells under which a program may still run: those with a program under them, and
/// those under which that cannot be found out.
fn still_starting_programs(shells: impl Iterator<Item = Earlier>) -> Vec<Earlier> {
    shells
        .filter(|earlier| procs::under_held(&earlier.shell).is_none_or(|under| !under.is_empty()))
        .collect()
}

/// Waits until none of the programs the shell left is attached to the console. Returns false
/// if Timo took the terminal meanwhile (another generation). If that cannot be found out, the
/// clients are told once, and the console stays open: closing it would end what still runs
/// in it.
fn wait_until_nothing_left(
    shared: &Mutex<Inner>,
    generation: u64,
    left_running: &mut impl FnMut() -> Option<usize>,
) -> bool {
    let mut told = false;
    loop {
        let running = left_running();
        let mut inner = lock(shared);
        if !inner.serves(generation) {
            return false;
        }
        match running {
            Some(0) => return true,
            Some(_) => {}
            None if !told => {
                told = true;
                inner.problem(
                    "the shell ended, and whether a program it started is still attached to the \
                     terminal cannot be found out; the terminal stays open, since closing it \
                     would end what still runs in it"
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
    /// Starts the shell `command` gives. `counter` is the `timo-core` executable, started in
    /// the console to count what is attached to it (`console_clients`); without it, a shell
    /// that ended leaves the terminal open whenever the core itself finds nothing attached.
    pub fn start(
        rows: u16,
        cols: u16,
        command: ShellCommand,
        counter: Option<PathBuf>,
    ) -> io::Result<Self> {
        let (rows, cols) = (rows.max(1), cols.max(1));
        let shared = Arc::new(Mutex::new(Inner::new(rows, cols)));
        let started = {
            let mut inner = lock(&shared);
            match spawn_session(&shared, 0, rows, cols, command(), counter.clone()) {
                Ok(session) => {
                    inner.session = Some(session);
                    Ok(())
                }
                Err(failed) => Err(failed),
            }
        };
        started.map_err(session::Failed::close)?;
        Ok(Self {
            shared,
            command,
            counter,
        })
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

    /// Keys for the shell, or for what it left. Once Timo took the end, they are dropped.
    pub fn input(&self, bytes: &[u8]) {
        let inner = lock(&self.shared);
        if inner.quit.is_some() {
            return;
        }
        if let Some(session) = &inner.session {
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
        let started = spawn_session(
            &self.shared,
            next,
            inner.rows,
            inner.cols,
            (self.command)(),
            self.counter.clone(),
        );
        let session = match started {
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
    /// under the shell that ended, or under an earlier shell (`Earlier`), and every other
    /// process attached to its console. Unknown if the shell's process, its console, the
    /// process list, or a process that may be under a shell or attached to its console cannot
    /// be read.
    pub fn running_programs(&self) -> Programs {
        let (root, earlier) = {
            let inner = lock(&self.shared);
            (inner.root(), inner.earlier.clone())
        };
        programs(walk(root, &earlier).as_deref())
    }

    /// Starts ending the terminal (zm-docs DEC-0300): the person agreed to end everything
    /// that runs in it.
    /// 1. Take the shell under the lock, so no restart and no key comes after it: from then on
    ///    no shell starts, keys are dropped, and every later request waits for this one.
    /// 2. List what runs, outside the lock (it takes a while), to tell the window, and to know
    ///    which programs are under the shell (`session::end_session`).
    ///
    /// `Ending::finish` then ends what was taken. A request that comes once an end was taken
    /// waits for that end.
    pub fn begin_end(&self) -> Ending {
        self.begin_end_with(walk)
    }

    fn begin_end_with(&self, walk: impl FnOnce(Root, &[Earlier]) -> Option<Vec<Found>>) -> Ending {
        let (root, session, earlier, listing) = {
            let mut inner = lock(&self.shared);
            if let Some(quit) = &inner.quit {
                let quit = Arc::clone(quit);
                drop(inner);
                return Ending::joined(&quit);
            }
            let root = inner.root();
            let quit = Quit::new();
            inner.quit = Some(Arc::clone(&quit));
            let earlier = std::mem::take(&mut inner.earlier);
            (root, inner.session.take(), earlier, Listing::new(&quit))
        };
        let found = walk(root, &earlier);
        Ending::owner(session, found, earlier, listing)
    }

    /// Lets go of every client: each one gets the events it has not had yet, and then no more.
    /// Called once the terminal was ended, so the windows still attached get the last of its
    /// output before the core ends.
    pub fn close_clients(&self) {
        lock(&self.shared).subscribers.clear();
    }
}

/// The programs in the terminal, found from `root` and under each shell in `earlier`. None if
/// that cannot be found out.
fn walk(root: Root, earlier: &[Earlier]) -> Option<Vec<Found>> {
    let mut found = match root {
        Root::Nothing => Some(Vec::new()),
        Root::Shell(shell, process) => procs::walk_in(&shell, process.console()),
        Root::Left(shell, process) => procs::walk_ended_in(&shell, process.console()),
        Root::Unknown => None,
    }?;
    for shell in earlier {
        for program in procs::under_held(&shell.shell)? {
            if !found.iter().any(|f| f.program == program) {
                found.push(Found {
                    program,
                    descendant: true,
                });
            }
        }
    }
    Some(found)
}

fn programs(found: Option<&[Found]>) -> Programs {
    match found {
        Some(found) => Programs {
            known: true,
            programs: found.iter().map(|f| f.program.clone()).collect(),
        },
        None => Programs {
            known: false,
            programs: Vec::new(),
        },
    }
}

#[cfg(test)]
mod tests;
