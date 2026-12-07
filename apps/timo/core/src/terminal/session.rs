//! One shell: its pseudoconsole, its process, the threads that serve it, and ending it.

use std::fs::File;
use std::io::{self, Write};
use std::os::windows::io::AsRawHandle;
use std::panic::{self, AssertUnwindSafe};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use timo_ipc::{ProgramInfo, Programs};

use super::{Inner, Left, Source, lock, read_output, shell_ended};
use crate::conpty::{self, Child, Command, Opened, PseudoConsole, Release};
use crate::pipe::Output;
use crate::procs::{self, Found, Job, Liveness};

/// How long ending the terminal waits for its output to be read to the end and for what runs
/// in it to end by itself.
const END_WAIT: Duration = Duration::from_secs(2);

/// How long ending the terminal then waits for Windows to end what is left in its job.
const JOB_WAIT: Duration = Duration::from_secs(1);

/// Told to the clients when the thread reading the terminal's output stopped before it said
/// how the output ended.
const READING_STOPPED: &str =
    "the terminal's output can no longer be read: the thread reading it stopped";

/// What the terminal needs of its pseudoconsole. Dropping it closes the console.
pub(super) trait Pty: Send {
    fn resize(&self, rows: u16, cols: u16) -> io::Result<()>;
}

impl Pty for PseudoConsole {
    fn resize(&self, rows: u16, cols: u16) -> io::Result<()> {
        PseudoConsole::resize(self, rows, cols)
    }
}

pub(super) struct Session {
    pub(super) pty: Box<dyn Pty>,
    pub(super) input: mpsc::Sender<Vec<u8>>,
    pub(super) process: Arc<Process>,
    /// Set once the output thread has read the console to its end.
    pub(super) drained: Arc<Drained>,
    /// The pipe the console writes to, which a size takes what is left in from first
    /// (`terminal::catch_up`). None in tests whose session has no console.
    pub(super) output: Option<Arc<dyn Left>>,
}

/// What `Process::hold_still` stopped, and what it found. Dropping it lets all of it go on.
pub(super) struct Still<'a> {
    /// The shell, while its threads are stopped: it cannot end by itself meanwhile.
    shell: Option<&'a procs::Hold>,
    /// The other processes of the terminal's job, while they are stopped.
    others: procs::Stopped,
    /// Windows says the shell ended or is ending.
    pub(super) ended: bool,
    /// What could not be stopped, and why, as told to the user.
    pub(super) refused: Vec<String>,
}

impl Still<'_> {
    /// Lets everything stopped go on. What Windows did not let go on, and why, as told to the
    /// user: it stays stopped until the terminal ends. A shell that ended meanwhile is not
    /// told (round 25 of the PR #64 review, finding 274).
    pub(super) fn go_on(&mut self) -> Vec<String> {
        let mut stuck = self.others.go_on();
        if let Some(shell) = self.shell.take()
            && let Err(status) = shell.resume()
        {
            stuck.push(format!(
                "the shell could not be let go on (status {status:#010x}) and stays stopped \
                 until the terminal ends"
            ));
        }
        stuck
    }
}

impl Drop for Still<'_> {
    fn drop(&mut self) {
        let _ = self.go_on();
    }
}

/// The shell's process as the core holds it: to wait on it, find its console and end it.
pub(super) struct Process {
    /// A handle of the core's own on it. None for a session with no process (tests).
    pub(super) hold: Option<procs::Hold>,
}

fn no_process() -> io::Error {
    io::Error::other("the shell's process is not known")
}

impl Process {
    /// A process that is not there (tests).
    #[cfg(test)]
    pub(super) fn none() -> Arc<Self> {
        Arc::new(Self { hold: None })
    }

    /// The console the shell was attached to when it started.
    pub(super) fn console(&self) -> Option<&procs::Console> {
        self.hold.as_ref()?.console()
    }

    /// Holds the shell and every other process of the terminal's job (`job`) still while the
    /// core changes the console, then asks whether the shell ended (`Still::ended`).
    ///
    /// The shell is stopped so that it cannot end by itself in between: a program it left that
    /// waits for its end then asks for the size only after the console was given the new one.
    /// Asked once and acted on, a shell that ended between the two left the program to write
    /// at the old size, which the change then took away (round 23 of the PR #64 review,
    /// finding 249). The other processes are stopped too, before the question, so that none
    /// writes between the question and the change: another process can end a stopped shell,
    /// and a program it left then woke and wrote at the old size (round 24, finding 258).
    /// `ended` also when Windows said the shell ended and the wait thread did not deal with it
    /// yet: that thread takes the terminal's lock only after its wait returned (round 22,
    /// finding 240).
    pub(super) fn hold_still(&self, job: &Job) -> Still<'_> {
        let mut still = Still {
            shell: None,
            others: procs::Stopped::default(),
            ended: false,
            refused: Vec::new(),
        };
        let Some(hold) = &self.hold else {
            return still;
        };
        match hold.suspend() {
            procs::Suspended::Yes => still.shell = Some(hold),
            procs::Suspended::Ending => {
                still.ended = true;
                return still;
            }
            procs::Suspended::No(status) => still.refused.push(format!(
                "the shell could not be stopped (status {status:#010x})"
            )),
        }
        still.others = procs::stop_others(job, &[hold.pid()]);
        still.refused.extend_from_slice(still.others.refused());
        still.ended = matches!(hold.wait_for(Duration::ZERO), Ok(true));
        still
    }

    /// The shell's pid, its own while the core holds it.
    pub(super) fn pid(&self) -> Option<u32> {
        self.hold.as_ref().map(procs::Hold::pid)
    }

    /// Ends the shell through its handle.
    fn end(&self) {
        if let Some(hold) = &self.hold {
            hold.terminate();
        }
    }
}

/// Set when the output thread of one shell has read its console to the end, or failed to.
#[derive(Default)]
pub(super) struct Drained {
    /// Some(true) once the console had no more output, Some(false) once reading it failed.
    done: Mutex<Option<bool>>,
    changed: Condvar,
}

impl Drained {
    /// The console has no more output: it closed.
    pub(super) fn set(&self) {
        self.finish(true);
    }

    /// Reading the console failed: that says nothing of whether it closed.
    pub(super) fn set_failed(&self) {
        self.finish(false);
    }

    fn finish(&self, ended: bool) {
        *lock(&self.done) = Some(ended);
        self.changed.notify_all();
    }

    /// Waits until it is set. True if the output ended, false if reading it failed.
    #[must_use = "says whether the output ended or reading it failed"]
    pub(super) fn wait(&self) -> bool {
        let done = lock(&self.done);
        let done = self
            .changed
            .wait_while(done, |done| done.is_none())
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        done.unwrap_or(false)
    }

    /// Waits until it is set or `deadline` passed. None if it was not set by then; otherwise
    /// as `wait`: a read that failed is not an end (round 12 of the PR #64 review, finding
    /// 146).
    pub(super) fn wait_until(&self, deadline: Instant) -> Option<bool> {
        let mut done = lock(&self.done);
        while done.is_none() {
            let left = deadline.checked_duration_since(Instant::now())?;
            done = self
                .changed
                .wait_timeout(done, left)
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .0;
        }
        *done
    }
}

/// A shell that could not be started or served. Its console is handed back so the caller
/// closes it outside its lock.
pub(super) struct Failed {
    error: io::Error,
    console: Option<PseudoConsole>,
}

impl Failed {
    /// Closes the console; call it without the lock.
    pub(super) fn close(self) -> io::Error {
        drop(self.console);
        self.error
    }
}

/// Starts a shell in a new pseudoconsole, in the terminal's `job`, and the threads that serve
/// it. Right after it starts, the console is released: Windows closes it once no program is
/// attached to it (`conpty`).
pub(super) fn spawn_session(
    shared: &Arc<Mutex<Inner>>,
    generation: u64,
    rows: u16,
    cols: u16,
    command: &Command,
    job: &Job,
) -> Result<Session, Failed> {
    spawn_session_with(Release::find, shared, generation, rows, cols, command, job)
}

/// `spawn_session`, with `release` finding how to release the console. It is found before
/// anything starts: on a Windows that cannot release a console, no shell starts at all
/// (round 10 of the PR #64 review, finding 130).
pub(super) fn spawn_session_with(
    release: impl FnOnce() -> io::Result<Release>,
    shared: &Arc<Mutex<Inner>>,
    generation: u64,
    rows: u16,
    cols: u16,
    command: &Command,
    job: &Job,
) -> Result<Session, Failed> {
    let release = release().map_err(|error| Failed {
        error,
        console: None,
    })?;
    let Opened {
        console,
        input,
        output,
    } = conpty::open(rows, cols).map_err(|error| Failed {
        error,
        console: None,
    })?;
    let child = match console.spawn(command, job) {
        Ok(child) => child,
        Err(error) => {
            return Err(Failed {
                error,
                console: Some(console),
            });
        }
    };
    if let Err(error) = console.release(release) {
        end_child(child);
        return Err(Failed {
            error,
            console: Some(console),
        });
    }
    match serve_session(shared, generation, input, output, child) {
        Ok(served) => Ok(Session {
            pty: Box::new(console),
            input: served.input,
            process: served.process,
            drained: served.drained,
            output: Some(served.output),
        }),
        Err((error, child)) => {
            if let Some(child) = child {
                end_child(child);
            }
            Err(Failed {
                error,
                console: Some(console),
            })
        }
    }
}

/// Ends a shell that started but cannot be served, and waits for it: on a thread of its own
/// so nothing waits here, or here if no thread can start.
fn end_child(child: Child) {
    let ended = start_with("timo-shell-cleanup", child, |child: Child| {
        if let Ok(hold) = procs::Hold::of(child.process.as_raw_handle()) {
            hold.terminate();
            let _ = hold.wait();
        }
    });
    if let Err((_, child)) = ended
        && let Ok(hold) = procs::Hold::of(child.process.as_raw_handle())
    {
        hold.terminate();
        let _ = hold.wait();
    }
}

/// Starts a thread named `name` that runs `body` with `value`. If the thread cannot start,
/// `value` comes back with the error, so what it owns is not lost.
pub(super) fn start_with<T: Send + 'static>(
    name: &str,
    value: T,
    body: impl FnOnce(T) + Send + 'static,
) -> Result<(), (io::Error, T)> {
    start_with_spawner(value, body, |run| {
        thread::Builder::new()
            .name(name.into())
            .spawn(run)
            .map(drop)
    })
}

/// `start_with`, with `spawn` starting the thread.
pub(super) fn start_with_spawner<T: Send + 'static>(
    value: T,
    body: impl FnOnce(T) + Send + 'static,
    spawn: impl FnOnce(Box<dyn FnOnce() + Send>) -> io::Result<()>,
) -> Result<(), (io::Error, T)> {
    let (give, take) = mpsc::sync_channel::<T>(1);
    let run = Box::new(move || {
        if let Ok(value) = take.recv() {
            body(value);
        }
    });
    if let Err(e) = spawn(run) {
        return Err((e, value));
    }
    give.send(value).map_err(|mpsc::SendError(value)| {
        (
            io::Error::other("the thread ended before it got what it serves"),
            value,
        )
    })
}

struct Served {
    input: mpsc::Sender<Vec<u8>>,
    process: Arc<Process>,
    drained: Arc<Drained>,
    output: Arc<Output>,
}

/// Starts the threads of one shell (see the module comment of `terminal`). On failure the
/// shell is handed back, if no thread holds it, to be ended.
fn serve_session(
    shared: &Arc<Mutex<Inner>>,
    generation: u64,
    mut writer: File,
    output: Output,
    child: Child,
) -> Result<Served, (io::Error, Option<Child>)> {
    let process = match procs::Hold::of(child.process.as_raw_handle()) {
        Ok(hold) => Arc::new(Process { hold: Some(hold) }),
        Err(e) => return Err((e, Some(child))),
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

    let output = Arc::new(output);
    let (output_shared, mut reader) = (Arc::clone(shared), Arc::clone(&output));
    let output_drained = Arc::clone(&drained);
    let started = thread::Builder::new()
        .name("timo-pty-output".into())
        .spawn(move || drain(&mut reader, &output_shared, generation, &output_drained));
    if let Err(e) = started {
        return Err((e, Some(child)));
    }

    let (exit_shared, exit_process) = (Arc::clone(shared), Arc::clone(&process));
    let exit_drained = Arc::clone(&drained);
    // The thread keeps the child's handle until the shell's end has been dealt with.
    let waited = start_with("timo-shell-wait", child, move |_child: Child| {
        let end = wait_for_shell(&exit_process);
        shell_ended(&exit_shared, generation, end, &exit_drained);
    });
    if let Err((e, child)) = waited {
        return Err((e, Some(child)));
    }
    Ok(Served {
        input,
        process,
        drained,
        output,
    })
}

/// Waits for the shell on the core's own handle. Ok with its exit code, None if Windows gave
/// none, once Windows said it ended; Err if Windows cannot say.
///
/// While the shell runs and its console is not known yet, it looks for that console every
/// 50 ms (`procs::Hold::console`): once the shell ended, Windows may no longer say which
/// console it had, and the console is where the programs attached to it are found.
fn wait_for_shell(process: &Process) -> io::Result<Option<u32>> {
    let hold = process.hold.as_ref().ok_or_else(no_process)?;
    while hold.console().is_none() && !hold.wait_for(Duration::from_millis(50))? {}
    hold.wait()
}

/// One accepted request to quit Timo, which every later request waits for.
pub(super) struct Quit {
    /// What ran in the terminal when it was taken, once the request accepted listed it.
    listed: Mutex<Option<Programs>>,
    changed: Condvar,
    /// Set once the request accepted finished ending the terminal, or gave up listing. True
    /// only if it ended the terminal and read its output to the end.
    finished: Drained,
}

impl Quit {
    pub(super) fn new() -> Arc<Self> {
        Arc::new(Self {
            listed: Mutex::new(None),
            changed: Condvar::new(),
            finished: Drained::default(),
        })
    }

    fn set_listed(&self, programs: Programs) {
        let mut listed = lock(&self.listed);
        if listed.is_none() {
            *listed = Some(programs);
            self.changed.notify_all();
        }
    }

    /// What the request accepted listed, once it has.
    fn listed(&self) -> Programs {
        let listed = lock(&self.listed);
        let listed = self
            .changed
            .wait_while(listed, |listed| listed.is_none())
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        listed.clone().unwrap_or_else(unknown)
    }
}

pub(super) fn unknown() -> Programs {
    Programs {
        known: false,
        programs: Vec::new(),
    }
}

/// Held by the request accepted while it lists what runs. If it never says what it found,
/// it says that what ran is not known and that the end is over, so the requests waiting for
/// the list or the end go on: nothing will end the terminal after it.
pub(super) struct Listing {
    quit: Arc<Quit>,
    said: bool,
}

impl Listing {
    pub(super) fn new(quit: &Arc<Quit>) -> Self {
        Self {
            quit: Arc::clone(quit),
            said: false,
        }
    }

    /// Says what was found; the end is now the caller's to finish.
    fn found(mut self, programs: Programs) -> Done {
        self.quit.set_listed(programs);
        self.said = true;
        Done(Some(Arc::clone(&self.quit)))
    }
}

impl Drop for Listing {
    fn drop(&mut self) {
        if !self.said {
            self.quit.set_listed(unknown());
            self.quit.finished.set_failed();
        }
    }
}

/// Says the quit finished, and whether the terminal's output was read to its end before it
/// (`Quit::finished`). Dropped without `end`, when `Ending::finish` never ran, it says the
/// quit finished without saying that.
struct Done(Option<Arc<Quit>>);

impl Done {
    fn end(mut self, read: bool) {
        if let Some(quit) = self.0.take() {
            if read {
                quit.finished.set();
            } else {
                quit.finished.set_failed();
            }
        }
    }
}

impl Drop for Done {
    fn drop(&mut self) {
        if let Some(quit) = self.0.take() {
            quit.finished.set_failed();
        }
    }
}

/// A terminal whose shell was taken to be ended (`Terminal::begin_end`), or a request that
/// came after one was accepted.
pub struct Ending {
    end: End,
    /// What ran in the terminal when it was taken.
    pub programs: Programs,
}

enum End {
    /// This request was accepted: it ends what it took.
    Owner {
        session: Option<Session>,
        /// What ran in the terminal when it was taken; None if that could not be found out.
        found: Option<Vec<Found>>,
        job: Arc<Job>,
        done: Done,
    },
    /// Another request was accepted first: this one waits until that one finished.
    Joined(Arc<Quit>),
}

impl Ending {
    /// The request accepted, once it listed what runs (`found`).
    pub(super) fn owner(
        session: Option<Session>,
        found: Option<Vec<Found>>,
        job: Arc<Job>,
        listing: Listing,
    ) -> Self {
        let programs = super::programs(found.as_deref());
        let done = listing.found(programs.clone());
        Self {
            programs,
            end: End::Owner {
                session,
                found,
                job,
                done,
            },
        }
    }

    /// A later request: waits until the request accepted listed what runs.
    pub(super) fn joined(quit: &Arc<Quit>) -> Self {
        Self {
            programs: quit.listed(),
            end: End::Joined(Arc::clone(quit)),
        }
    }

    /// Ends the shell that was taken and what runs in its terminal (`end_session`), or waits
    /// until the request accepted first did. It waits up to three seconds for the programs and
    /// the job, then until the terminal's output ended, with no limit (round 12 of the PR #64
    /// review, finding 147). Finding the programs again, and ending them one by one when the
    /// job cannot be ended, come on top.
    ///
    /// Returns whether the output was read to its end, for the request to tell its client too:
    /// the window closes its own attached client before it asks to quit (round 11, finding
    /// 138). False only if reading it failed, which was told to the clients when it happened.
    /// A later request gets what the first one found.
    #[must_use = "says whether the terminal's output was read to its end"]
    pub fn finish(self) -> bool {
        match self.end {
            End::Joined(quit) => quit.finished.wait(),
            End::Owner {
                session,
                found,
                job,
                done,
            } => {
                let read = end_session(session, found.as_deref().unwrap_or_default(), &job);
                done.end(read);
                read
            }
        }
    }
}

/// Ends the terminal. The person agreed to end everything that runs in it (zm-docs DEC-0300).
/// 1. Close the console, if a shell still holds it (`session`): each program attached to it,
///    the shell too, is told to close, and Windows ends it (`CTRL_CLOSE_EVENT`), as when a tab
///    of Windows Terminal is closed. No outside end of PowerShell runs what it does at its own
///    end (`exit`): neither its `PowerShell.Exiting` handlers nor PSReadLine's `SaveAtExit`
///    (measured, see README). By default PSReadLine writes each command when it runs it.
/// 2. Wait, for up to two seconds in all, until the terminal's output has been read to its
///    end, so the record has all of it, and until the programs listed ended.
/// 3. End what is left in the terminal's job (`Job::end`): every program a shell of the
///    terminal started, and what those started, whatever happened to their parents. If the
///    job cannot be ended, end each program listed in it and the shell, each through a handle
///    its start time was checked on.
/// 4. Wait until the output has been read to its end, with no limit: once the last program
///    attached to the console ended, Windows closes the console and its output ends. Each
///    byte read goes to the clients attached and the record before this returns. A limit
///    here let the core end while the last output was still on its way to them (round 12 of
///    the PR #64 review, finding 147). If the console does not close, the core does not end:
///    the window offers to end it by force after eight seconds.
///
/// A program found only through the console (`procs::Found::descendant` is false) is never
/// ended directly: closing the console told it to close.
///
/// False if reading the output failed (round 12, finding 146): `read_output` told the clients
/// that it did when it happened.
fn end_session(session: Option<Session>, found: &[Found], job: &Job) -> bool {
    let deadline = Instant::now() + END_WAIT;
    let (process, drained) = match session {
        Some(Session {
            pty,
            input,
            process,
            drained,
            ..
        }) => {
            drop(input);
            drop(pty);
            let _ = drained.wait_until(deadline);
            (Some(process), Some(drained))
        }
        None => (None, None),
    };
    let listed: Vec<ProgramInfo> = found.iter().map(|f| f.program.clone()).collect();
    wait_until_ended(&listed, deadline);
    if !job.end(Instant::now() + JOB_WAIT) {
        for started in found.iter().filter(|f| f.descendant) {
            procs::kill(&started.program);
        }
        if let Some(process) = &process {
            process.end();
        }
    }
    let read = drained.is_none_or(|drained| drained.wait());
    // Until here the shell's pid is its own.
    drop(process);
    read
}

/// Reads the terminal's output until it ends (`read_output`), and says in `drained` how it
/// ended. A console that is still open leaves `drained` unset.
///
/// If the reading panics, the panic stops there: otherwise an end would wait for the output
/// for ever (round 13 of the PR #64 review, finding 159). Then
/// 1. if this reader's generation is still the terminal's, what it read and `SevenBit` still
///    holds goes on to the clients and the record once, as at an end of the output, and the
///    clients are told that the reading stopped (round 14, findings 167 and 171); a reader of
///    an earlier generation touches nothing of the terminal's;
/// 2. `drained` says that the reading failed, whatever the generation.
///
/// A panic in the first step is caught too, so the second always happens.
pub(super) fn drain(
    reader: &mut dyn Source,
    shared: &Mutex<Inner>,
    generation: u64,
    drained: &Drained,
) {
    let read = panic::catch_unwind(AssertUnwindSafe(|| read_output(reader, shared, generation)));
    match read {
        Ok(true) => drained.set(),
        Ok(false) => drained.set_failed(),
        Err(_) => {
            let _ = panic::catch_unwind(AssertUnwindSafe(|| {
                let mut inner = lock(shared);
                if inner.generation == generation {
                    let replies = inner.output_end();
                    inner.reply(replies);
                    inner.problem(READING_STOPPED.into());
                }
            }));
            drained.set_failed();
        }
    }
}

/// Waits until every program in `programs` ended, or `deadline` passed.
fn wait_until_ended(programs: &[ProgramInfo], deadline: Instant) {
    wait_until_ended_with(programs, deadline, procs::liveness);
}

/// `wait_until_ended`, asking `liveness`. The deadline is looked at before each pass, the
/// first one too (round 13 of the PR #64 review, finding 162), and the sleep between passes
/// does not go past it (round 12, finding 154). A pass that started is not cut short: a read
/// that fails waits up to 0.2 seconds per program (`procs::liveness`).
pub(super) fn wait_until_ended_with(
    programs: &[ProgramInfo],
    deadline: Instant,
    liveness: impl Fn(&ProgramInfo) -> Liveness,
) {
    while Instant::now() < deadline
        && programs
            .iter()
            .any(|program| liveness(program) != Liveness::Ended)
    {
        let Some(left) = deadline.checked_duration_since(Instant::now()) else {
            return;
        };
        thread::sleep(left.min(Duration::from_millis(100)));
    }
}
