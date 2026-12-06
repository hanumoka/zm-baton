//! One shell: its PTY, its process, the threads that serve it, holding it still while Timo
//! checks what to end, and ending it.

use std::io::{self, Write};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use portable_pty::{CommandBuilder, MasterPty, PtySize, native_pty_system};
use timo_ipc::{ProgramInfo, Programs};

use super::{Inner, lock, read_output, shell_ended};
use crate::procs::{self, Liveness};

pub(super) type ShellChild = Box<dyn portable_pty::Child + Send + Sync>;

/// How long ending the terminal waits for what runs in it to end by itself.
const END_WAIT: Duration = Duration::from_secs(2);

/// What the terminal needs of the core's side of a PTY. Dropping it closes that side.
pub(super) trait Pty: Send {
    fn resize(&self, rows: u16, cols: u16) -> io::Result<()>;
}

impl Pty for Box<dyn MasterPty + Send> {
    fn resize(&self, rows: u16, cols: u16) -> io::Result<()> {
        MasterPty::resize(&**self, pty_size(rows, cols)).map_err(other)
    }
}

pub(super) struct Session {
    pub(super) pty: Box<dyn Pty>,
    pub(super) input: mpsc::Sender<Vec<u8>>,
    pub(super) process: Arc<Process>,
    /// The shell's process, if it could be read when it started.
    pub(super) shell: Option<ProgramInfo>,
}

/// The shell's process as the core holds it: to wait on it, hold it still and end it.
pub(super) struct Process {
    /// A handle of the core's own on it. None for a session with no process (tests).
    #[cfg(windows)]
    pub(super) hold: Option<procs::Hold>,
    #[cfg(unix)]
    pub(super) reaper: Reaper,
}

#[cfg(unix)]
fn ended() -> io::Error {
    io::Error::other("the shell ended while it was being held still")
}

fn no_process() -> io::Error {
    io::Error::other("the shell's process is not known")
}

impl Process {
    /// A process that is not there (tests).
    #[cfg(test)]
    pub(super) fn none() -> Arc<Self> {
        Arc::new(Self {
            #[cfg(windows)]
            hold: None,
            #[cfg(unix)]
            reaper: Reaper::new(None),
        })
    }

    /// Holds the shell still so it starts nothing until the answer is dropped (zm-docs
    /// DEC-0290 2): Windows holds each of its threads; Unix stops it (SIGSTOP) and waits
    /// until the OS says it stopped. Err if that cannot be done or seen done, and also if
    /// the shell ended meanwhile: a shell that ended is not one held still, and what it left
    /// is then not known to be still either. The shell then goes on, if it runs.
    pub(super) fn hold_still(self: &Arc<Self>) -> io::Result<Still> {
        #[cfg(windows)]
        {
            let hold = self.hold.as_ref().ok_or_else(no_process)?;
            hold.suspend().map(Still::new)
        }
        #[cfg(unix)]
        {
            let pid = self.reaper.pid.ok_or_else(no_process)?;
            if !self.reaper.stop()? {
                return Err(ended());
            }
            let still = Still::new(Stopped(Arc::clone(self)));
            self.reaper.wait_until_stopped(pid)?;
            Ok(still)
        }
    }

    /// The console the shell was attached to when it started (Windows).
    #[cfg(windows)]
    pub(super) fn console(&self) -> Option<&procs::Console> {
        self.hold.as_ref()?.console()
    }

    /// Ends the shell: Windows through its handle, Unix with SIGKILL while it is not
    /// collected. A shell held still ends too.
    pub(super) fn end(&self) {
        #[cfg(windows)]
        if let Some(hold) = &self.hold {
            hold.terminate();
        }
        #[cfg(unix)]
        self.reaper.signal(libc::SIGKILL);
    }
}

/// The shell held still (`Process::hold_still`). It goes on when this is dropped, unless it
/// was ended meanwhile.
pub(super) struct Still {
    _release: Box<dyn Send>,
}

impl Still {
    pub(super) fn new(release: impl Send + 'static) -> Self {
        Self {
            _release: Box::new(release),
        }
    }
}

/// Lets a shell stopped by `Process::hold_still` go on, once no other hold keeps it stopped.
#[cfg(unix)]
struct Stopped(Arc<Process>);

#[cfg(unix)]
impl Drop for Stopped {
    fn drop(&mut self) {
        self.0.reaper.release();
    }
}

/// The shell's pid, and whether a signal may still go to it. That stops when the wait thread
/// collects the shell, which frees the pid for other processes, and when the OS cannot say
/// whether the shell ended. Collecting happens only while `state` is locked, so a signal
/// sent while it is locked and the pid is still the shell's reaches the shell and nothing
/// else.
#[cfg(unix)]
pub(super) struct Reaper {
    pid: Option<i32>,
    state: Mutex<PidState>,
}

#[cfg(unix)]
#[derive(Default)]
struct PidState {
    /// The wait thread collected the shell.
    collected: bool,
    /// Whether the shell ended could not be found out: the pid may be another's now.
    lost: bool,
    /// How many holds keep the shell stopped (`Process::hold_still`).
    stops: usize,
    /// The shell was stopped already when the first hold came (by its job control or by
    /// someone else): the holds did not stop it, so they do not let it go on.
    stopped_before: bool,
}

#[cfg(unix)]
impl Reaper {
    pub(super) fn new(pid: Option<i32>) -> Self {
        Self {
            pid,
            state: Mutex::new(PidState::default()),
        }
    }

    /// Waits until the shell has ended, without collecting it. Err if the OS cannot say. Only
    /// an answer that names the shell and an end (exited, killed, dumped) counts: any other
    /// answer, such as a stop while it is held still, is asked again shortly.
    pub(super) fn wait_for_end(&self, pid: i32) -> io::Result<()> {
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
                // SAFETY: waitid filled `info`, or left it zero.
                let named = unsafe { info.si_pid() } == pid;
                let ended = matches!(
                    info.si_code,
                    libc::CLD_EXITED | libc::CLD_KILLED | libc::CLD_DUMPED
                );
                if named && ended {
                    return Ok(());
                }
                thread::sleep(Duration::from_millis(10));
                continue;
            }
            let e = io::Error::last_os_error();
            if e.kind() != io::ErrorKind::Interrupted {
                return Err(e);
            }
        }
    }

    /// Sends `signal` to the shell if the pid is still its own.
    fn signal(&self, signal: libc::c_int) {
        let Some(pid) = self.pid else {
            return;
        };
        let state = lock(&self.state);
        if !state.collected && !state.lost {
            // SAFETY: the shell is not collected, so `pid` is still the shell's.
            unsafe { libc::kill(pid, signal) };
        }
    }

    /// Stops the shell, unless another hold already did. Ok(false) if it was collected: it
    /// ended. Err if the pid may no longer be the shell's.
    fn stop(&self) -> io::Result<bool> {
        let Some(pid) = self.pid else {
            return Err(no_process());
        };
        let mut state = lock(&self.state);
        if state.lost {
            return Err(io::Error::other(
                "whether the shell ended cannot be found out",
            ));
        }
        if state.collected {
            return Ok(false);
        }
        state.stops += 1;
        if state.stops == 1 {
            state.stopped_before = matches!(stop_report(pid), Ok(Some(Report::Stopped)));
            if !state.stopped_before {
                // SAFETY: the shell is not collected, so `pid` is still the shell's.
                unsafe { libc::kill(pid, libc::SIGSTOP) };
            }
        }
        Ok(true)
    }

    /// Lets the shell go on once no hold keeps it stopped, unless it was stopped before the
    /// holds came.
    fn release(&self) {
        let mut state = lock(&self.state);
        state.stops = state.stops.saturating_sub(1);
        if state.stops == 0
            && !state.stopped_before
            && !state.collected
            && !state.lost
            && let Some(pid) = self.pid
        {
            // SAFETY: the shell is not collected, so `pid` is still the shell's.
            unsafe { libc::kill(pid, libc::SIGCONT) };
        }
    }

    /// Waits until the OS says the shell stopped, for up to two seconds. Err if it says the
    /// shell ended instead, or says nothing. The report is left for the wait thread
    /// (WNOWAIT).
    fn wait_until_stopped(&self, pid: i32) -> io::Result<()> {
        let deadline = Instant::now() + END_WAIT;
        loop {
            match stop_report(pid) {
                Ok(Some(Report::Stopped)) => return Ok(()),
                Ok(Some(Report::Ended)) => return Err(ended()),
                Ok(None) => {}
                // The wait thread collected it meanwhile: it ended.
                Err(e) if e.raw_os_error() == Some(libc::ECHILD) && lock(&self.state).collected => {
                    return Err(ended());
                }
                Err(e) => return Err(e),
            }
            if Instant::now() >= deadline {
                return Err(io::Error::other(
                    "the shell did not stop within two seconds",
                ));
            }
            thread::sleep(Duration::from_millis(5));
        }
    }
}

/// What the OS says of the shell now (`stop_report`).
#[cfg(unix)]
#[derive(Debug, PartialEq, Eq)]
enum Report {
    Stopped,
    Ended,
}

/// Asks the OS whether the shell, a child of the core, is stopped or ended now, without
/// waiting and without collecting it (WNOWAIT): None if neither. A report that names
/// another pid, or neither a stop nor an end, is none.
#[cfg(unix)]
fn stop_report(pid: i32) -> io::Result<Option<Report>> {
    loop {
        // SAFETY: siginfo_t is plain data; zero is a valid value, and a pid of zero is how
        // the OS answers that nothing changed yet.
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        // SAFETY: asks about this child of the core without waiting or collecting it.
        let result = unsafe {
            libc::waitid(
                libc::P_PID,
                pid as libc::id_t,
                &mut info,
                libc::WSTOPPED | libc::WEXITED | libc::WNOWAIT | libc::WNOHANG,
            )
        };
        if result != 0 {
            let e = io::Error::last_os_error();
            if e.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(e);
        }
        // SAFETY: waitid filled `info`, or left it zero.
        if unsafe { info.si_pid() } != pid {
            return Ok(None);
        }
        return Ok(match info.si_code {
            libc::CLD_STOPPED => Some(Report::Stopped),
            libc::CLD_EXITED | libc::CLD_KILLED | libc::CLD_DUMPED => Some(Report::Ended),
            _ => None,
        });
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
/// it outside its lock: on Windows closing it can wait until its output has been read, which
/// the output thread needs the lock for.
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

pub(super) fn spawn_session(
    shared: &Arc<Mutex<Inner>>,
    generation: u64,
    rows: u16,
    cols: u16,
    command: CommandBuilder,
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
    // Keep no slave handle here, so the PTY ends when the shell's side closes.
    drop(pair.slave);
    match serve_session(shared, generation, &*pair.master, child) {
        Ok(served) => Ok(Session {
            pty: Box::new(pair.master),
            input: served.input,
            process: served.process,
            shell: served.shell,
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
}

/// Starts the threads of one shell (see the module comment of `terminal`). On failure the
/// shell is handed back, if no thread holds it, to be ended.
fn serve_session(
    shared: &Arc<Mutex<Inner>>,
    generation: u64,
    master: &dyn MasterPty,
    child: ShellChild,
) -> Result<Served, (io::Error, Option<ShellChild>)> {
    let shell = child.process_id().and_then(procs::lookup);
    #[cfg(windows)]
    let process = match child
        .as_raw_handle()
        .ok_or_else(no_process)
        .and_then(procs::Hold::of)
    {
        Ok(hold) => Arc::new(Process { hold: Some(hold) }),
        Err(e) => return Err((e, Some(child))),
    };
    #[cfg(unix)]
    let process = Arc::new(Process {
        reaper: Reaper::new(child.process_id().and_then(|pid| i32::try_from(pid).ok())),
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
            if read_output(&mut *reader, &output_shared, generation) {
                output_drained.set();
            } else {
                output_drained.set_failed();
            }
        });
    if let Err(e) = started {
        return Err((e, Some(child)));
    }

    let (exit_shared, exit_process, exit_shell) =
        (Arc::clone(shared), Arc::clone(&process), shell.clone());
    let waited = start_with("timo-shell-wait", child, move |mut child: ShellChild| {
        let end = wait_for_shell(&mut child, &exit_process);
        shell_ended(&exit_shared, generation, end, &drained, || {
            left_running(exit_shell.as_ref(), &exit_process)
        });
    });
    if let Err((e, child)) = waited {
        return Err((e, Some(child)));
    }
    Ok(Served {
        input,
        process,
        shell,
    })
}

/// How many programs the shell left still run, None if that cannot be found out. Windows
/// only: what runs under the shell's pid (the core's handle on the shell keeps that pid from
/// other processes) and what is attached to its console (`procs::walk_ended_in`).
#[cfg(windows)]
fn left_running(shell: Option<&ProgramInfo>, process: &Process) -> Option<usize> {
    procs::walk_ended_in(shell?, process.console(), &[]).map(|found| found.len())
}

#[cfg(unix)]
fn left_running(_shell: Option<&ProgramInfo>, _process: &Process) -> Option<usize> {
    None
}

/// Waits for the shell to end. Ok with its exit code, None if the OS gave none, once the OS
/// said it ended; Err if the OS cannot say.
#[cfg(unix)]
pub(super) fn wait_for_shell(child: &mut ShellChild, process: &Process) -> io::Result<Option<u32>> {
    let reaper = &process.reaper;
    let Some(pid) = reaper.pid else {
        // No pid to signal: nothing waits for the lock.
        let status = child.wait();
        lock(&reaper.state).collected = true;
        return status.map(|status| Some(status.exit_code()));
    };
    loop {
        if let Err(e) = reaper.wait_for_end(pid) {
            // Not known to have ended; and the pid may no longer be the shell's.
            lock(&reaper.state).lost = true;
            return Err(e);
        }
        // Collected only while `state` is locked, and without waiting there: a hold that
        // lets the shell go on needs the lock (`Reaper::release`).
        let mut state = lock(&reaper.state);
        match child.try_wait() {
            Ok(Some(status)) => {
                state.collected = true;
                return Ok(Some(status.exit_code()));
            }
            // waitid said it ended, yet it cannot be collected: asked again shortly.
            Ok(None) => {}
            // waitid said it ended; only the code is missing.
            Err(_) => {
                state.collected = true;
                return Ok(None);
            }
        }
        drop(state);
        thread::sleep(Duration::from_millis(10));
    }
}

/// Windows: waits on the core's own handle, not with `Child::wait`, which takes a wait that
/// failed for an end, and then the code of a process that still runs (259) for its exit code.
#[cfg(windows)]
///
/// While the shell runs and its console is not known yet, it looks for that console every
/// 50 ms (`procs::Hold::console`): once the shell ended, Windows may no longer say which
/// console it had, and that console is where the programs it left are found.
fn wait_for_shell(_child: &mut ShellChild, process: &Process) -> io::Result<Option<u32>> {
    let hold = process.hold.as_ref().ok_or_else(no_process)?;
    while hold.console().is_none() && !hold.wait_for(Duration::from_millis(50))? {}
    hold.wait()
}

/// One accepted request to quit Timo, which every later request waits for.
pub(super) struct Quit {
    programs: Programs,
    finished: Drained,
}

impl Quit {
    pub(super) fn new(programs: Programs) -> Arc<Self> {
        Arc::new(Self {
            programs,
            finished: Drained::default(),
        })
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
    /// What ran under the shell when it was checked.
    pub programs: Programs,
}

enum End {
    /// This request was accepted: it ends what it took.
    Owner {
        session: Option<Session>,
        still: Option<Still>,
        done: Done,
    },
    /// Another request was accepted first: this one waits until that one finished.
    Joined(Arc<Quit>),
}

impl Ending {
    pub(super) fn owner(session: Option<Session>, still: Option<Still>, quit: &Arc<Quit>) -> Self {
        Self {
            programs: quit.programs.clone(),
            end: End::Owner {
                session,
                still,
                done: Done(Arc::clone(quit)),
            },
        }
    }

    pub(super) fn joined(quit: &Arc<Quit>) -> Self {
        Self {
            programs: quit.programs.clone(),
            end: End::Joined(Arc::clone(quit)),
        }
    }

    /// Ends the shell that was taken and the programs under it (`end_session`), or waits
    /// until the request accepted first did. Blocks for up to about two seconds.
    pub fn finish(self) {
        match self.end {
            End::Joined(quit) => {
                let _ = quit.finished.wait();
            }
            End::Owner {
                session,
                still,
                done,
            } => {
                if let Some(session) = session {
                    end_session(session, still, &self.programs.programs);
                }
                drop(done);
            }
        }
    }
}

/// Windows:
/// 1. End the shell through its handle; one held still ends too.
/// 2. Close the console: each program still attached to it is told to close.
/// 3. Wait up to two seconds for the programs listed to end.
/// 4. End those still running, each through a handle its start time was checked on.
#[cfg(windows)]
fn end_session(session: Session, still: Option<Still>, programs: &[ProgramInfo]) {
    let Session {
        pty,
        input,
        process,
        ..
    } = session;
    process.end();
    drop(input);
    drop(pty);
    wait_until_ended(programs);
    for program in programs {
        procs::kill(program);
    }
    drop(still);
}

/// Unix: hangs up the terminal, as closing a terminal window does.
/// 1. Hang up the shell (SIGHUP) and let it go on (SIGCONT), also if it was held still or
///    stopped: the signal is there before it runs again, so it ends on it. The shell hangs
///    up its jobs, saves its history as it does when its window closes, and ends; then the
///    OS hangs up the programs in the foreground of its terminal.
/// 2. Close the core's side of the PTY.
/// 3. Wait up to two seconds for the shell and the programs listed to end.
/// 4. End the shell (SIGKILL) if it still runs. It is the core's child and not collected, so
///    its pid is still its own.
///
/// No other process gets a signal from the core: a pid that is not the core's own child can
/// go to another process between a check and a signal, and a process group can hold
/// programs nobody was asked about. A program that does not end on a hang-up (nohup) is
/// left, and reported by the window (`src-tauri/src/quit.rs`).
#[cfg(unix)]
fn end_session(session: Session, still: Option<Still>, programs: &[ProgramInfo]) {
    let Session {
        pty,
        input,
        process,
        shell,
    } = session;
    process.reaper.signal(libc::SIGHUP);
    drop(still);
    process.reaper.signal(libc::SIGCONT);
    drop(input);
    drop(pty);
    let mut watched = programs.to_vec();
    watched.extend(shell);
    wait_until_ended(&watched);
    process.end();
}

fn wait_until_ended(programs: &[ProgramInfo]) {
    let deadline = Instant::now() + END_WAIT;
    while Instant::now() < deadline
        && programs
            .iter()
            .any(|program| procs::liveness(program) != Liveness::Ended)
    {
        thread::sleep(Duration::from_millis(100));
    }
}
