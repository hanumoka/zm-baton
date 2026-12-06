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
    /// until the OS says it stopped. Ok also if it ended meanwhile: it starts nothing either.
    /// Err if that cannot be done or seen done; the shell then goes on.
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
                return Ok(Still::new(()));
            }
            let still = Still::new(Stopped(Arc::clone(self)));
            self.reaper.wait_until_stopped(pid)?;
            Ok(still)
        }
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
            // SAFETY: the shell is not collected, so `pid` is still the shell's.
            unsafe { libc::kill(pid, libc::SIGSTOP) };
        }
        Ok(true)
    }

    /// Lets the shell go on once no hold keeps it stopped.
    fn release(&self) {
        let mut state = lock(&self.state);
        state.stops = state.stops.saturating_sub(1);
        if state.stops == 0
            && !state.collected
            && !state.lost
            && let Some(pid) = self.pid
        {
            // SAFETY: the shell is not collected, so `pid` is still the shell's.
            unsafe { libc::kill(pid, libc::SIGCONT) };
        }
    }

    /// Waits until the OS says the shell stopped or ended, for up to two seconds. The report
    /// is left for the wait thread (WNOWAIT).
    fn wait_until_stopped(&self, pid: i32) -> io::Result<()> {
        let deadline = Instant::now() + END_WAIT;
        loop {
            // SAFETY: siginfo_t is plain data; zero is a valid value, and a pid of zero is
            // how the OS answers that nothing changed yet.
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
            if result == 0 {
                // SAFETY: waitid filled `info`, or left it zero.
                if unsafe { info.si_pid() } == pid {
                    return Ok(());
                }
            } else {
                let e = io::Error::last_os_error();
                match e.raw_os_error() {
                    Some(libc::EINTR) => continue,
                    // The wait thread collected it meanwhile: it ended.
                    Some(libc::ECHILD) if lock(&self.state).collected => return Ok(()),
                    _ => return Err(e),
                }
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

/// Set when the output thread of one shell has read its PTY to the end.
#[derive(Default)]
pub(super) struct Drained {
    done: Mutex<bool>,
    changed: Condvar,
}

impl Drained {
    pub(super) fn set(&self) {
        *lock(&self.done) = true;
        self.changed.notify_all();
    }

    /// Waits until it is set.
    pub(super) fn wait(&self) {
        let done = lock(&self.done);
        drop(
            self.changed
                .wait_while(done, |done| !*done)
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
        );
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
            read_output(&mut *reader, &output_shared, generation);
            output_drained.set();
        });
    if let Err(e) = started {
        return Err((e, Some(child)));
    }

    let (exit_shared, exit_process, exit_shell) =
        (Arc::clone(shared), Arc::clone(&process), shell.clone());
    let waited = start_with("timo-shell-wait", child, move |mut child: ShellChild| {
        let end = wait_for_shell(&mut child, &exit_process);
        shell_ended(&exit_shared, generation, end, &drained, || {
            left_running(exit_shell.as_ref())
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
/// only: the core's handle on the shell keeps its pid from other processes, so what runs
/// under that pid was started by the shell (`procs::walk_ended`).
#[cfg(windows)]
fn left_running(shell: Option<&ProgramInfo>) -> Option<usize> {
    procs::walk_ended(shell?, &[]).map(|found| found.len())
}

#[cfg(unix)]
fn left_running(_shell: Option<&ProgramInfo>) -> Option<usize> {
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
fn wait_for_shell(_child: &mut ShellChild, process: &Process) -> io::Result<Option<u32>> {
    process.hold.as_ref().ok_or_else(no_process)?.wait()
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
            End::Joined(quit) => quit.finished.wait(),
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

/// Unix, with the shell held still (it neither starts a program nor collects one, so the pid
/// of each of its children stays that child's, a zombie's at worst):
/// 1. Hang up each child of the shell and its job, as the shell does when its terminal
///    closes (SIGHUP, then SIGCONT for a stopped job).
/// 2. Close the core's side of the PTY.
/// 3. Wait up to two seconds for the programs listed and those children to end.
/// 4. End those children and their jobs still running (SIGKILL), and then the shell; when it
///    ends, the OS hangs up the programs in the foreground of its terminal.
///
/// The shell does not hang up its jobs itself here: it would have to go on, and then it could
/// start a program nobody agreed to end. So it does not save its history either. Without the
/// shell held still (the person agreed to end anything), the shell is hung up and goes on to
/// hang up its jobs, as before. What is not the shell's child is not the core's to end by
/// pid; what is left is reported by the window (`src-tauri/src/quit.rs`).
#[cfg(unix)]
fn end_session(session: Session, still: Option<Still>, programs: &[ProgramInfo]) {
    let Session {
        pty,
        input,
        process,
        shell,
    } = session;
    let children = match (&still, &shell) {
        (Some(_), Some(shell)) => procs::children(shell).unwrap_or_default(),
        _ => {
            process.reaper.signal(libc::SIGHUP);
            process.reaper.signal(libc::SIGCONT);
            Vec::new()
        }
    };
    for child in &children {
        signal_job(child.pid, libc::SIGHUP);
        signal_job(child.pid, libc::SIGCONT);
    }
    drop(input);
    drop(pty);
    let mut watched = programs.to_vec();
    watched.extend(children.iter().cloned());
    if still.is_none() {
        watched.extend(shell);
    }
    wait_until_ended(&watched);
    for child in &children {
        signal_job(child.pid, libc::SIGKILL);
    }
    process.end();
    drop(still);
}

/// Sends `signal` to the job that `pid` leads (its process group), or to `pid` alone if it
/// leads none. Only for a child of a shell held still (see `end_session`).
#[cfg(unix)]
fn signal_job(pid: u32, signal: libc::c_int) {
    let Ok(pid) = i32::try_from(pid) else {
        return;
    };
    // SAFETY: plain calls on a pid that is still that child's (see `end_session`).
    unsafe {
        if libc::getpgid(pid) == pid {
            libc::killpg(pid, signal);
        } else {
            libc::kill(pid, signal);
        }
    }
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
