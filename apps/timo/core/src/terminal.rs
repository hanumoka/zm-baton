//! The terminal: one shell in a pseudoconsole, the record of its output, and the clients
//! watching it.
//!
//! Every shell of the terminal starts in the terminal's job (`procs::Job`), which holds every
//! program started in the terminal for as long as it runs, whatever happened to its parent.
//!
//! Three threads serve each shell (`session`):
//! - input: writes keyboard bytes to the console, so a full pipe never blocks the core;
//! - output (`read_output`): waits until the console wrote something, then takes it under the
//!   lock (`Source`), rewrites C1 controls (`stream::SevenBit`), passes the bytes to the
//!   clients and the record at once, and lets the screen parser read what is finished. When
//!   the console has no more output, what `SevenBit` still holds goes on as it is. A read that
//!   was interrupted is tried again; one that fails otherwise ends the reading, and the clients
//!   are told that output from there on is not shown;
//! - wait (`shell_ended`): waits for the shell to end. Once Windows has said so, the terminal
//!   stays as it is for the programs the shell left on its console, which still get keys; a
//!   size asked for from then on waits for the next shell (`Terminal::resize`). Windows closes the console once no program is attached to it (`conpty`), and
//!   its output then ends. Once it has been read to the end, the wait thread takes the
//!   session and tells the clients, at that place in the output and in the record
//!   (`Step::Exited`), under one lock. If the OS cannot say whether the shell ended, the
//!   clients are told so and the shell is kept as one that runs: no new shell starts.
//!
//! A client that attaches gets the record (`restore::Record`) and then the live output, both
//! from one locked moment, so nothing is lost or sent twice. Size changes reach every client
//! the same way, between the output they came between (`Event::Resized`): a window changes its
//! size only when the core tells it, so it reads every byte at the size the record has for it.
//! Once the OS said the shell ended, a size asked for waits for the next shell: the last screen
//! stays at the size it was written at (`Terminal::resize`).
//!
//! The core answers the terminal queries it knows itself, attached window or not (see
//! `replies`); the window leaves those to the core. So an answer never depends on a window
//! that may close before it answers.
//!
//! Each attempt to start a shell gets a generation number of its own; threads of any other
//! generation do not touch the shared state.
//!
//! Ending the terminal (`Terminal::take_end`, then `TakenEnd::list`) takes the shell at
//! once, under the lock, so no restart, no key, no size and no window comes after it, and then
//! lists what runs, to tell the window. The
//! person agreed to end everything that runs in the terminal (zm-docs DEC-0300). Once an end
//! is taken, no shell starts and every later request waits for it. The wait thread then
//! leaves the shell to the end (`Inner::serves`), and the output thread goes on passing what
//! the terminal writes to the clients and the record until the console's output ends, which
//! the end waits for, so they get the last of it.

use std::io;
use std::num::NonZeroU16;
use std::sync::{Arc, Mutex, MutexGuard};

use bytes::Bytes;
use timo_ipc::Programs;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

use crate::conpty::Command;
use crate::pipe::Output;
use crate::procs::{self, Found, Job};
use crate::replies::Replies;
use crate::restore::{Record, Screens};
use crate::stream::{CANCEL, Held, SevenBit};

mod session;

pub use session::Ending;
use session::{Drained, Listing, Process, Quit, Session, spawn_session, unknown};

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

pub type ShellCommand = Arc<dyn Fn() -> Command + Send + Sync>;

pub struct Terminal {
    shared: Arc<Mutex<Inner>>,
    command: ShellCommand,
    /// The job every shell of this terminal starts in.
    job: Arc<Job>,
    /// How long `running_programs` waits before it lists: a slow list, in tests.
    #[cfg(test)]
    list_pause: std::time::Duration,
    /// How many lists `running_programs` began, in tests.
    #[cfg(test)]
    lists_made: std::sync::atomic::AtomicUsize,
    /// In tests, where `attach` stops once it attached the client, before it returns: it says
    /// so on the sender and goes on once the receiver gets a message (round 19 of the PR #64
    /// review, finding 223: the test of finding 207 timed this with sleeps).
    #[cfg(test)]
    attach_gate: Option<(
        std::sync::mpsc::Sender<()>,
        Mutex<std::sync::mpsc::Receiver<()>>,
    )>,
}

struct Inner {
    seven_bit: SevenBit,
    held: Held,
    screens: Screens<Replies>,
    record: Record,
    rows: u16,
    cols: u16,
    /// The size a window asked for last, applied or not: the next shell starts at it.
    wanted: Option<(u16, u16)>,
    subscribers: Vec<UnboundedSender<Event>>,
    session: Option<Session>,
    /// The OS said the shell ended, and its console is kept for the programs it left (see the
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
    generation: u64,
    /// The last generation given out, to a shell started or not.
    attempts: u64,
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
            wanted: None,
            subscribers: Vec::new(),
            session: None,
            left: false,
            ended: None,
            problems: Vec::new(),
            quit: None,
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

    /// Takes one read of the console. Returns the answers to the queries in it.
    fn output(&mut self, read: &[u8]) -> Vec<u8> {
        let sent = self.seven_bit.convert(read);
        self.pass_on(sent)
    }

    /// The console has no more output: what `SevenBit` holds goes on as it is.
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

    /// `problem`, unless the same was told already: a window that is dragged asks for many
    /// sizes.
    fn problem_once(&mut self, message: String) {
        if !self.problems.contains(&message) {
            self.problem(message);
        }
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

/// Where the output thread reads the console's output: for a console, the pipe it writes to
/// (`pipe::Output`). Output leaves it only under the terminal's lock (`take`), so no output is
/// out of it and not yet on the screen while the lock is free: a size is judged on all the
/// console wrote (round 26 of the PR #64 review, finding 278; `Terminal::resize`).
pub(super) trait Source {
    /// Waits until there is output to take, and takes none. False once there is none left and
    /// no more comes.
    fn wait(&mut self) -> io::Result<bool>;
    /// Takes what there is now, up to `buf`'s length, without waiting for more: `Some(0)` if
    /// there is nothing now, `None` once there is nothing left and no more comes.
    fn take(&mut self, buf: &mut [u8]) -> io::Result<Option<usize>>;
}

impl Source for Arc<Output> {
    fn wait(&mut self) -> io::Result<bool> {
        Output::wait(self)
    }

    fn take(&mut self, buf: &mut [u8]) -> io::Result<Option<usize>> {
        Output::take(self, buf)
    }
}

/// The console's pipe as a size takes what is left in it (`catch_up`): `Output::take`. Tests
/// stand in a pipe that fails or never runs dry.
pub(super) trait Left: Send + Sync {
    /// As `Source::take`.
    fn take_left(&self, buf: &mut [u8]) -> io::Result<Option<usize>>;
}

impl Left for Output {
    fn take_left(&self, buf: &mut [u8]) -> io::Result<Option<usize>> {
        Output::take(self, buf)
    }
}

/// Reads taken onto the screen at most, before a size is judged (`catch_up`): the programs are
/// held still then, and the console writes only what they wrote before. A pipe that still has
/// output after them is taken as not read to its end.
const CATCH_UP_READS: usize = 256;

/// How long fewer rows or columns wait, once the programs are held still, for the console to
/// write to its pipe what they wrote before: it wrote each of 100 lines within 3.1 ms, half of
/// them within 0.14 ms (measured on Windows 26300).
const SETTLE: std::time::Duration = std::time::Duration::from_millis(10);

/// The output thread: waits until the console wrote something, takes it under the lock and
/// passes it on, until the console has no more output; then sends on what `SevenBit` held. A
/// read that was interrupted is tried again. A read that fails otherwise ends the reading, and
/// the clients are told that output from there on is not shown. Returns true if the console
/// had no more output, false if reading it failed.
fn read_output(source: &mut dyn Source, shared: &Mutex<Inner>, generation: u64) -> bool {
    let mut buf = vec![0u8; 64 * 1024];
    let failed = loop {
        match source.wait() {
            Ok(true) => {}
            Ok(false) => break None,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => break Some(e),
        }
        let mut inner = lock(shared);
        match source.take(&mut buf) {
            Ok(Some(0)) => {}
            Ok(Some(n)) => {
                if inner.generation == generation {
                    let replies = inner.output(&buf[..n]);
                    inner.reply(replies);
                }
            }
            Ok(None) => break None,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => break Some(e),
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

/// Takes onto the screen what the console wrote and the output thread did not take yet, so a
/// size is judged on all of it (round 26 of the PR #64 review, finding 278). The output thread
/// takes output only under the terminal's lock too (`read_output`): once this returns, the
/// screen has all the console wrote. An error stops it; the output thread meets that too, and
/// tells it.
/// Returns whether the pipe was read to its end: it had nothing more, or the console closed
/// it. A read that failed, or output still there after `CATCH_UP_READS` reads, is not
/// (round 27 of the PR #64 review, finding 291). Output that a read failed to take is left to
/// the output thread, which tells a failure of its own.
fn catch_up(inner: &mut Inner) -> bool {
    let Some(output) = inner
        .session
        .as_ref()
        .and_then(|session| session.output.clone())
    else {
        return true;
    };
    let mut buf = vec![0u8; 64 * 1024];
    for _ in 0..CATCH_UP_READS {
        match output.take_left(&mut buf) {
            Ok(Some(0) | None) => return true,
            Ok(Some(n)) => {
                let replies = inner.output(&buf[..n]);
                inner.reply(replies);
            }
            Err(_) => return false,
        }
    }
    false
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
    // Windows closes the console once no program the shell left is attached to it, however
    // long that takes; then its output ends. Until then no new shell starts.
    let closed = drained.wait();
    let session = {
        let mut inner = lock(shared);
        if !inner.serves(generation) {
            return;
        }
        if !closed {
            // The output ending is how the core learns the console closed: the console is
            // kept, since closing it would end what may still run in it.
            inner.problem(
                "the shell ended, and since the terminal's output can no longer be read, whether \
                 a program it started still holds the terminal cannot be found out; a new shell \
                 cannot be started in this terminal"
                    .into(),
            );
            return;
        }
        // Every byte of the terminal went out before the news that the shell ended.
        inner.left = false;
        inner.shell_exited(code);
        inner.session.take()
    };
    // The console closed already; its handle is let go of outside the lock.
    drop(session);
}

impl Terminal {
    /// Starts the shell `command` gives, in a new job of the terminal's own.
    pub fn start(rows: u16, cols: u16, command: ShellCommand) -> io::Result<Self> {
        let (rows, cols) = (rows.max(1), cols.max(1));
        let job = Arc::new(Job::new()?);
        let shared = Arc::new(Mutex::new(Inner::new(rows, cols)));
        let started = {
            let mut inner = lock(&shared);
            match spawn_session(&shared, 0, rows, cols, &command(), &job) {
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
            job,
            #[cfg(test)]
            list_pause: std::time::Duration::ZERO,
            #[cfg(test)]
            lists_made: std::sync::atomic::AtomicUsize::new(0),
            #[cfg(test)]
            attach_gate: None,
        })
    }

    /// Hands the client the record and the live output after it. Does not change the size.
    /// None once a request to end the terminal was accepted: a client attached then could not
    /// be given the output to its end, since the core lets go of its clients soon after (round
    /// 13 of the PR #64 review, finding 156).
    pub fn attach(&self) -> Option<Attachment> {
        let attachment = {
            let mut inner = lock(&self.shared);
            if inner.quit.is_some() {
                return None;
            }
            let record = inner.record.clone();
            let (sender, events) = unbounded_channel();
            inner.subscribers.push(sender);
            Attachment {
                record,
                events,
                problems: inner.problems.clone(),
            }
        };
        #[cfg(test)]
        if let Some((attached, go)) = &self.attach_gate {
            let _ = attached.send(());
            let _ = lock(go).recv();
        }
        Some(attachment)
    }

    /// Changes the size, and tells every client at this place in the output. The programs
    /// in the terminal, the shell's or those it left, get the size first: if the console
    /// cannot take it, nothing changes, and the same size asked for again is tried again.
    /// Once Timo took the end, a size asked for changes nothing: the console may be gone, and
    /// the record keeps the size its output was written at (round 14 of the PR #64 review,
    /// finding 170).
    ///
    /// Once the OS said the shell ended, the size is kept for the next shell (`restart`), and
    /// the record, the clients, the screen and the console keep the last screen at the size it
    /// was written at. A window changes its size when the core says so, and xterm.js drops the
    /// lines below the cursor when it gets fewer rows: a smaller window that attached then took
    /// the last lines of that screen from every window, also from one that attached later
    /// (round 20 of the PR #64 review, finding 224). Also while a program the shell left holds
    /// the console (`left`): that program keeps the size too, so it and the windows still see
    /// one size, and no program redraws what the shell wrote (round 21, finding 232). Also once
    /// Windows said the shell ended and the wait thread did not say so yet (`left` comes after
    /// its wait returned): in that gap the size reached the console (round 22, finding 240).
    /// While the size is handed to the console, the shell and every other process of the
    /// terminal's job are held still (`Process::hold_still`): the shell cannot end by itself
    /// between the question and the change, and no program writes in between, also when
    /// another process ended the shell (round 23, finding 249; round 24, finding 258). A
    /// program it left asks for the size only after the console was given the new one. What
    /// could not be stopped, or let go on, is told as a problem, once each (round 24, finding
    /// 266): the size is handed over all the same. The console applies it on a thread of its
    /// own; where a program can still read the old size is in the hardening backlog (H-153).
    ///
    /// Fewer rows or columns than the text on the screen needs are not handed over
    /// (`Screens::fitting`), whether the shell runs or not: the console and xterm.js would both
    /// take text away, and not the same text. Another process could still end the shell
    /// between the question whether it ended and the change, and the line a program it left
    /// wrote at the old size was gone from every window (round 25 of the PR #64 review,
    /// finding 267); fewer columns took the top line away with no program ended (round 26,
    /// finding 277), and fewer rows the alternate screen's lines (finding 279). What does not
    /// cut text is handed over all the same: the rows, or the columns. The terminal then stays
    /// taller or wider than the window, which scrolls, until what was asked for last no longer
    /// cuts text: it is handed over at the next size asked for, or at the next keys a window
    /// sends (`input`). It is judged on all the console wrote until the programs were held
    /// still: output is taken from the console's pipe only under the terminal's lock
    /// (`Source`), and what is still in the pipe is taken first (finding 278).
    ///
    /// The size asked for last is kept for the next shell whatever happens here: a console
    /// that is closing refuses it, and the next shell started at the old size (round 21,
    /// finding 233).
    pub fn resize(&self, rows: u16, cols: u16) -> io::Result<()> {
        let mut inner = lock(&self.shared);
        if inner.quit.is_some() {
            return Ok(());
        }
        inner.wanted = Some((rows.max(1), cols.max(1)));
        self.hand_over(&mut inner)
    }

    /// Hands the size asked for last (`wanted`) to the console, as `resize` says: rows or
    /// columns that would cut text are kept back. Judged first on all the console wrote by now
    /// (`catch_up`), so keys stop nothing while what was asked for would cut text; then again
    /// on all it wrote until the programs were held still, and, for fewer rows or columns, a
    /// moment after (`SETTLE`). Fewer rows or columns go only if every program was held still
    /// and the pipe was read to its end.
    fn hand_over(&self, inner: &mut Inner) -> io::Result<()> {
        let Some((rows, cols)) = inner.wanted else {
            return Ok(());
        };
        let process = match &inner.session {
            Some(session) if !inner.left => Arc::clone(&session.process),
            _ => return Ok(()),
        };
        catch_up(inner);
        let fits = inner.screens.fitting(rows, cols);
        if fits == (inner.rows, inner.cols) {
            return Ok(());
        }
        let mut still = process.hold_still(&self.job);
        // Only fewer rows or columns can cut text; they go only on a screen with all the console
        // wrote. A program that was not held still may write after the screen was judged
        // (round 27, finding 290), and a pipe not read to its end keeps output from it
        // (finding 291): then the rows and columns stay at least as they are.
        let all_held = still.refused.is_empty();
        if all_held && (fits.0 < inner.rows || fits.1 < inner.cols) {
            std::thread::sleep(SETTLE);
        }
        let read = catch_up(inner);
        let (mut rows, mut cols) = inner.screens.fitting(rows, cols);
        if !(all_held && read) {
            rows = rows.max(inner.rows);
            cols = cols.max(inner.cols);
        }
        let resized = if (rows, cols) != (inner.rows, inner.cols) && !still.ended {
            inner
                .session
                .as_ref()
                .map(|session| session.pty.resize(rows, cols))
        } else {
            None
        };
        let mut problems = std::mem::take(&mut still.refused);
        problems.extend(still.go_on());
        drop(still);
        for problem in problems {
            inner.problem_once(format!(
                "while the window's size was handed to the console, {problem}"
            ));
        }
        let Some(resized) = resized else {
            return Ok(());
        };
        resized?;
        inner.rows = rows;
        inner.cols = cols;
        inner.screens.set_size(non_zero(rows), non_zero(cols));
        inner.record.push_resize(rows, cols);
        inner.broadcast(Event::Resized { rows, cols });
        Ok(())
    }

    /// Keys for the shell, or for what it left. Once Timo took the end, they are dropped.
    /// Rows or columns asked for and kept back because they would cut text are handed over
    /// first, if they no longer do (`resize`; round 25 of the PR #64 review, finding 267;
    /// round 26, finding 277); so is a size the console refused.
    pub fn input(&self, bytes: &[u8]) {
        let mut inner = lock(&self.shared);
        if inner.quit.is_some() {
            return;
        }
        if inner
            .wanted
            .is_some_and(|wanted| wanted != (inner.rows, inner.cols))
            && let Err(e) = self.hand_over(&mut inner)
        {
            inner.problem_once(format!(
                "the window's size could not be handed to the console ({e})"
            ));
        }
        if let Some(session) = &inner.session {
            let _ = session.input.send(bytes.to_vec());
        }
    }

    /// Starts a new shell if the last one ended (`Inner::may_restart`), in the same job, at the
    /// size a window asked for since then, if one did (`resize`). Attached clients get a
    /// reset, then that size if it differs (`Resized`, on an empty screen), then
    /// `ShellStarted`. Returns false if a shell was already running: then nothing is sent. If no shell can be started, nothing changes:
    /// the record and the screen stay, and the attempt's threads, if any started, change
    /// nothing either.
    pub fn restart(&self) -> io::Result<bool> {
        let mut inner = lock(&self.shared);
        if !inner.may_restart()? {
            return Ok(false);
        }
        let next = inner.next_generation();
        let (rows, cols) = inner.wanted.unwrap_or((inner.rows, inner.cols));
        // The new shell's threads wait for this lock, so they start with the new generation.
        let started = spawn_session(&self.shared, next, rows, cols, &(self.command)(), &self.job);
        let session = match started {
            Ok(session) => session,
            Err(failed) => {
                drop(inner);
                return Err(failed.close());
            }
        };
        inner.generation = next;
        let resized = (rows, cols) != (inner.rows, inner.cols);
        (inner.rows, inner.cols, inner.wanted) = (rows, cols, None);
        inner.reset();
        inner.session = Some(session);
        // Clients that stay attached reset their terminal; the new record starts empty at the
        // new shell's size, which a client that attaches later reads as a reset terminal.
        inner.broadcast(Event::Output(Bytes::from_static(b"\x1bc")));
        if resized {
            inner.broadcast(Event::Resized { rows, cols });
        }
        inner.broadcast(Event::ShellStarted);
        Ok(true)
    }

    /// Programs running besides the shell (zm-docs DEC-0290 2): every program started in the
    /// terminal that runs, by any of its shells, and every other program attached to its
    /// console (`list_in`). Unknown if that cannot be read, and once an end was taken: the end
    /// has the shell, and says what ran when it took it.
    pub fn running_programs(&self) -> Programs {
        let process = {
            let inner = lock(&self.shared);
            if inner.quit.is_some() {
                return unknown();
            }
            inner
                .session
                .as_ref()
                .map(|session| Arc::clone(&session.process))
        };
        #[cfg(test)]
        {
            self.lists_made
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            std::thread::sleep(self.list_pause);
        }
        programs(list_in(&self.job, process.as_deref()).as_deref())
    }

    /// Starts ending the terminal (zm-docs DEC-0300): the person agreed to end everything
    /// that runs in it. `take_end` and then `TakenEnd::list`.
    pub fn begin_end(&self) -> Ending {
        self.take_end().list()
    }

    /// Step 1 of the end, under the lock only, so it is quick: take the shell, so no restart,
    /// no key, no size and no window comes after it. From then on no shell starts, keys and
    /// sizes are dropped, no window attaches, and every later request waits for this one. The
    /// server calls it as it reads the request, before it hands the rest to a thread of its own:
    /// a window that attached between the request and its listing lost the last output (round
    /// 15 of the PR #64 review, finding 177). What it takes holds this terminal's job too, so
    /// it is listed and ended with this terminal's own (round 16, finding 195).
    pub fn take_end(&self) -> TakenEnd {
        let mut inner = lock(&self.shared);
        if let Some(quit) = &inner.quit {
            return TakenEnd(Taken::Joined(Arc::clone(quit)));
        }
        let quit = Quit::new();
        inner.quit = Some(Arc::clone(&quit));
        TakenEnd(Taken::Owner {
            session: inner.session.take(),
            job: Arc::clone(&self.job),
            listing: Listing::new(&quit),
        })
    }

    /// `begin_end`, listing with `list`.
    #[cfg(test)]
    fn begin_end_with(&self, list: impl FnOnce(Option<&Session>) -> Option<Vec<Found>>) -> Ending {
        self.take_end().list_with(list)
    }

    /// Lets go of every client: each one gets the events it has not had yet, and then no more.
    /// Called once the terminal was ended, so the windows still attached get the last of its
    /// output before the core ends.
    pub fn close_clients(&self) {
        lock(&self.shared).subscribers.clear();
    }
}

/// An end taken by `Terminal::take_end`, with the shell and the job of that terminal.
pub struct TakenEnd(Taken);

enum Taken {
    /// This request was accepted: it took the shell, and says what ran once it listed it.
    Owner {
        session: Option<Session>,
        job: Arc<Job>,
        listing: Listing,
    },
    /// Another request was accepted first.
    Joined(Arc<Quit>),
}

impl TakenEnd {
    /// Step 2 of the end: list what runs in the terminal the end was taken from, outside its
    /// lock (it takes a while), to tell the window. `Ending::finish` then ends what was taken.
    /// A request that came once an end was taken waits until that one listed what runs.
    pub fn list(self) -> Ending {
        self.list_with_job(|job, session| {
            list_in(job, session.map(|session| session.process.as_ref()))
        })
    }

    /// `list`, listing with `list`.
    #[cfg(test)]
    fn list_with(self, list: impl FnOnce(Option<&Session>) -> Option<Vec<Found>>) -> Ending {
        self.list_with_job(|_, session| list(session))
    }

    fn list_with_job(
        self,
        list: impl FnOnce(&Job, Option<&Session>) -> Option<Vec<Found>>,
    ) -> Ending {
        match self.0 {
            Taken::Joined(quit) => Ending::joined(&quit),
            Taken::Owner {
                session,
                job,
                listing,
            } => {
                let found = list(&job, session.as_ref());
                Ending::owner(session, found, job, listing)
            }
        }
    }
}

/// What runs in the terminal (`procs::in_terminal`): the programs in its `job`, and those
/// attached to the console of the shell `process` whose session still holds it. While a
/// console is held but the core has not found it yet (`session::Process::console`), what is
/// attached to it cannot be found out, and the answer is unknown: no console is not the same
/// as a console not found (round 10 of the PR #64 review, finding 131).
fn list_in(job: &Job, process: Option<&Process>) -> Option<Vec<Found>> {
    let Some(process) = process else {
        return procs::in_terminal(job, None, None);
    };
    let console = process.console()?;
    procs::in_terminal(job, process.pid(), Some(console))
}

fn programs(found: Option<&[Found]>) -> Programs {
    match found {
        Some(found) => Programs {
            known: true,
            programs: found.iter().map(|f| f.program.clone()).collect(),
        },
        None => unknown(),
    }
}

#[cfg(test)]
mod tests;
