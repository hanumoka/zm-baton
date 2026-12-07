//! One shell: its PTY, its process, the threads that serve it, and ending it.

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use portable_pty::{CommandBuilder, MasterPty, PtySize, SlavePty, native_pty_system};
use timo_ipc::{ProgramInfo, Programs};

use super::{Earlier, Inner, lock, read_output, shell_ended};
use crate::console_clients;
use crate::procs::{self, Found, Liveness};

pub(super) type ShellChild = Box<dyn portable_pty::Child + Send + Sync>;

/// How long ending the terminal waits for its output to be read to the end and for what runs
/// in it to end by itself.
const END_WAIT: Duration = Duration::from_secs(2);

/// What the terminal needs of the core's side of a PTY. Dropping it closes the console.
pub(super) trait Pty: Send {
    fn resize(&self, rows: u16, cols: u16) -> io::Result<()>;
    /// Starts a process attached to the terminal's console.
    fn spawn(&self, command: CommandBuilder) -> io::Result<ShellChild>;
}

/// The core's side of a pseudoconsole: both halves portable-pty gives. They share the
/// pseudoconsole, which closes once both are dropped; the slave is kept to start a process in
/// the console later (`console_clients`).
struct ConPty {
    master: Box<dyn MasterPty + Send>,
    slave: Box<dyn SlavePty + Send>,
}

impl Pty for ConPty {
    fn resize(&self, rows: u16, cols: u16) -> io::Result<()> {
        self.master.resize(pty_size(rows, cols)).map_err(other)
    }

    fn spawn(&self, command: CommandBuilder) -> io::Result<ShellChild> {
        self.slave.spawn_command(command).map_err(other)
    }
}

pub(super) struct Session {
    pub(super) pty: Box<dyn Pty>,
    pub(super) input: mpsc::Sender<Vec<u8>>,
    pub(super) process: Arc<Process>,
    /// The shell's process, if it could be read when it started.
    pub(super) shell: Option<ProgramInfo>,
    /// Set once the output thread has read the PTY to its end.
    pub(super) drained: Arc<Drained>,
}

/// The shell's process as the core holds it: to wait on it and end it.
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

    /// Ends the shell through its handle.
    pub(super) fn end(&self) {
        if let Some(hold) = &self.hold {
            hold.terminate();
        }
    }
}

/// Set when the output thread of one shell has read its PTY to the end, or failed to.
#[derive(Default)]
pub(super) struct Drained {
    /// Some(true) once the PTY had no more output, Some(false) once reading it failed.
    done: Mutex<Option<bool>>,
    changed: Condvar,
}

impl Drained {
    /// The PTY has no more output: no program holds its other side.
    pub(super) fn set(&self) {
        self.finish(true);
    }

    /// Reading the PTY failed: that says nothing of who still holds its other side.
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

    /// Waits until it is set or `deadline` passed. Whether it was set.
    pub(super) fn wait_until(&self, deadline: Instant) -> bool {
        let mut done = lock(&self.done);
        while done.is_none() {
            let Some(left) = deadline.checked_duration_since(Instant::now()) else {
                return false;
            };
            done = self
                .changed
                .wait_timeout(done, left)
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .0;
        }
        true
    }
}

pub(super) fn other(error: impl std::fmt::Display) -> io::Error {
    io::Error::other(error.to_string())
}

pub(super) fn pty_size(rows: u16, cols: u16) -> PtySize {
    PtySize {
        rows,
        cols,
        pixel_width: 0,
        pixel_height: 0,
    }
}

/// A shell that could not be started or served. Its PTY is handed back so the caller closes
/// it outside its lock: closing it can wait until its output has been read, which the output
/// thread needs the lock for.
pub(super) struct Failed {
    error: io::Error,
    pty: Option<Box<dyn MasterPty + Send>>,
}

impl Failed {
    /// Closes the PTY; call it without the lock.
    pub(super) fn close(self) -> io::Error {
        drop(self.pty);
        self.error
    }
}

/// Starts a shell in a new pseudoconsole and the threads that serve it. `counter` is the
/// `timo-core` that counts the processes attached to the console (`console_clients`).
pub(super) fn spawn_session(
    shared: &Arc<Mutex<Inner>>,
    generation: u64,
    rows: u16,
    cols: u16,
    command: CommandBuilder,
    counter: Option<PathBuf>,
) -> Result<Session, Failed> {
    let pair = native_pty_system()
        .openpty(pty_size(rows, cols))
        .map_err(|e| Failed {
            error: other(e),
            pty: None,
        })?;
    let child = match pair.slave.spawn_command(command) {
        Ok(child) => child,
        Err(e) => {
            return Err(Failed {
                error: other(e),
                pty: Some(pair.master),
            });
        }
    };
    match serve_session(shared, generation, &*pair.master, child, counter) {
        Ok(served) => Ok(Session {
            pty: Box::new(ConPty {
                master: pair.master,
                slave: pair.slave,
            }),
            input: served.input,
            process: served.process,
            shell: served.shell,
            drained: served.drained,
        }),
        Err((error, child)) => {
            if let Some(child) = child {
                end_child(child);
            }
            Err(Failed {
                error,
                pty: Some(pair.master),
            })
        }
    }
}

/// Ends a shell that started but cannot be served, and collects it: on a thread of its own so
/// nothing waits here, or here if no thread can start. Until it is collected its pid is its
/// own.
fn end_child(child: ShellChild) {
    let ended = start_with("timo-shell-cleanup", child, |mut child: ShellChild| {
        let _ = child.kill();
        let _ = child.wait();
    });
    if let Err((_, mut child)) = ended {
        let _ = child.kill();
        let _ = child.wait();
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
    shell: Option<ProgramInfo>,
    drained: Arc<Drained>,
}

/// Starts the threads of one shell (see the module comment of `terminal`). On failure the
/// shell is handed back, if no thread holds it, to be ended.
fn serve_session(
    shared: &Arc<Mutex<Inner>>,
    generation: u64,
    master: &dyn MasterPty,
    child: ShellChild,
    counter: Option<PathBuf>,
) -> Result<Served, (io::Error, Option<ShellChild>)> {
    let shell = child.process_id().and_then(procs::lookup);
    let process = match child
        .as_raw_handle()
        .ok_or_else(no_process)
        .and_then(procs::Hold::of)
    {
        Ok(hold) => Arc::new(Process { hold: Some(hold) }),
        Err(e) => return Err((e, Some(child))),
    };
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
            if read_output(&mut *reader, &output_shared, generation) {
                output_drained.set();
            } else {
                output_drained.set_failed();
            }
        });
    if let Err(e) = started {
        return Err((e, Some(child)));
    }

    let (exit_shared, exit_process) = (Arc::clone(shared), Arc::clone(&process));
    let exit_drained = Arc::clone(&drained);
    // The thread keeps the child, and with it portable-pty's handle on the shell, until the
    // shell's end has been dealt with.
    let waited = start_with("timo-shell-wait", child, move |_child: ShellChild| {
        let end = wait_for_shell(&exit_process);
        shell_ended(&exit_shared, generation, end, &exit_drained, || {
            left_attached(&exit_shared, generation, &exit_process, counter.as_deref())
        });
    });
    if let Err((e, child)) = waited {
        return Err((e, Some(child)));
    }
    Ok(Served {
        input,
        process,
        shell,
        drained,
    })
}

/// How many programs are attached to the console of a shell that ended, None if that cannot
/// be found out: those the core finds itself, and if it finds none or cannot say, those
/// Windows counts (`console_clients`), and if Windows counts none, those the core finds once
/// more (see `console_clients::attached`). Only those are left on the console: closing it
/// would tell them to close. A program the shell started that is not attached to the console,
/// such as a window it opened, does not keep the terminal; it is listed under the shell that
/// ended (`Earlier`).
fn left_attached(
    shared: &Mutex<Inner>,
    generation: u64,
    process: &Process,
    counter: Option<&Path>,
) -> Option<usize> {
    let found = || {
        process
            .console()
            .and_then(procs::Console::members)
            .map(|members| members.len())
    };
    console_clients::attached(found, || {
        console_clients::count(counter?, |command| {
            let inner = lock(shared);
            match &inner.session {
                Some(session) if inner.serves(generation) => session.pty.spawn(command),
                _ => Err(io::Error::other("the terminal was taken")),
            }
        })
    })
}

/// Waits for the shell on the core's own handle, not with `Child::wait`, which takes a wait
/// that failed for an end, and then the code of a process that still runs (259) for its exit
/// code. Ok with its exit code, None if Windows gave none, once Windows said it ended; Err if
/// Windows cannot say.
///
/// While the shell runs and its console is not known yet, it looks for that console every
/// 50 ms (`procs::Hold::console`): once the shell ended, Windows may no longer say which
/// console it had, and the console is where the programs it left are found.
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
    /// Set once the request accepted finished ending the terminal, or gave up listing.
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

fn unknown() -> Programs {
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
        Done(Arc::clone(&self.quit))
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

/// Says the quit finished when dropped, also if `Ending::finish` never runs.
struct Done(Arc<Quit>);

impl Drop for Done {
    fn drop(&mut self) {
        self.0.finished.set();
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
        /// Shells that ended before, for the programs they left (`Earlier`).
        earlier: Vec<Earlier>,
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
        earlier: Vec<Earlier>,
        listing: Listing,
    ) -> Self {
        let programs = super::programs(found.as_deref());
        let done = listing.found(programs.clone());
        Self {
            programs,
            end: End::Owner {
                session,
                found,
                earlier,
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
    /// until the request accepted first did. Blocks for up to about two seconds.
    pub fn finish(self) {
        match self.end {
            End::Joined(quit) => {
                let _ = quit.finished.wait();
            }
            End::Owner {
                session,
                found,
                earlier,
                done,
            } => {
                end_session(session, found.as_deref().unwrap_or_default(), &earlier);
                drop(done);
            }
        }
    }
}

/// Ends the terminal. The person agreed to end everything that runs in it (zm-docs DEC-0300).
/// Steps 1 to 3 are for a shell that still holds the terminal (`session`); there is none once
/// the shell ended and its console closed.
/// 1. End the shell through its handle. No end of PowerShell saves what PSReadLine keeps for
///    its own end (`SaveAtExit`), not even `exit` (see README); by default it writes each
///    command when it runs it.
/// 2. Close the console: each program still attached to it is told to close, and Windows
///    ends it (`CTRL_CLOSE_EVENT`).
/// 3. Wait, for up to two seconds in all, until the terminal's output has been read to its
///    end, so the windows and the record get it, and until the programs listed ended.
/// 4. End the programs under the shell that still run, each through a handle its start time
///    was checked on: those listed, and those found under the shell now, since a program may
///    have started another meanwhile; the same under each shell that ended before
///    (`earlier`). The core's handle on each shell keeps its pid, so what is found under it
///    has that shell for its parent (`procs::under_held`).
///
/// A program found only through the console (`procs::Found::descendant` is false) is never
/// ended directly: closing the console told it to close.
fn end_session(session: Option<Session>, found: &[Found], earlier: &[Earlier]) {
    let deadline = Instant::now() + END_WAIT;
    let (process, shell) = match session {
        Some(Session {
            pty,
            input,
            process,
            shell,
            drained,
        }) => {
            process.end();
            drop(input);
            drop(pty);
            let _ = drained.wait_until(deadline);
            (Some(process), shell)
        }
        None => (None, None),
    };
    let listed: Vec<ProgramInfo> = found.iter().map(|f| f.program.clone()).collect();
    wait_until_ended(&listed, deadline);
    let mut targets: Vec<ProgramInfo> = found
        .iter()
        .filter(|f| f.descendant)
        .map(|f| f.program.clone())
        .collect();
    let shells = shell.iter().chain(earlier.iter().map(|e| &e.shell));
    for program in shells.filter_map(procs::under_held).flatten() {
        if !targets.contains(&program) {
            targets.push(program);
        }
    }
    for program in &targets {
        procs::kill(program);
    }
    // Until here each shell's pid is its own.
    drop(process);
}

fn wait_until_ended(programs: &[ProgramInfo], deadline: Instant) {
    while Instant::now() < deadline
        && programs
            .iter()
            .any(|program| procs::liveness(program) != Liveness::Ended)
    {
        thread::sleep(Duration::from_millis(100));
    }
}
