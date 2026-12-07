//! Reaching the core over the private channel, and starting it when none is running
//! (zm-docs DEC-0290 1: the window's Rust side opens the channel; the web page never does).
//!
//! Who the core is (zm-baton AGENTS.md 6-3):
//! 1. The process behind the channel is the one the OS reports for it. The core's own word
//!    (`Welcome`) must name the same pid, or the window does not use the connection.
//! 2. When this window process starts a core it keeps the child process, its pid and start
//!    time, and the marker it gave it: `--started-by-timo-window=` and a value new for each
//!    start.
//! 3. Only that core can be ended by force, and only while the process behind the channel
//!    is that same process and still carries that marker. It is ended through the child
//!    process the window holds, so the pid cannot have gone to another process meanwhile.
//!
//! A core this window did not start (started by hand, or by an earlier window that ended)
//! is asked to end itself and is never ended by force.

use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime};

use futures_util::{SinkExt, StreamExt};
use timo_core::procs as core_procs;
use timo_ipc::{
    BoxConn, ConnectError, Control, Earlier, Endpoint, Frame, FrameCodec, PROTOCOL_VERSION,
    ProgramInfo, Programs,
};
use tokio::sync::{mpsc, oneshot};
use tokio_util::codec::Framed;

use crate::quit;

pub type Conn = Framed<BoxConn, FrameCodec>;

/// A connection that has passed the handshake.
pub struct Core {
    pub conn: Conn,
    /// The process behind the channel as the OS reported it; the core named the same pid.
    /// None if the OS did not report it.
    pub pid: Option<u32>,
}

/// How long to wait for a core that was just started.
const START_WAIT: Duration = Duration::from_secs(10);
const ANSWER_WAIT: Duration = Duration::from_secs(5);

/// Held while a core is being started, and by the quit flow from start to end, so a core is
/// never started while the app quits and the quit flow never misses a core being started.
pub static STARTING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// The core this window process asked to end: the process the OS reported behind the channel,
/// and its start time if the OS said. Kept for the rest of the window process, so the window
/// does not attach to that core again, also before the core read the request (round 15 of the
/// PR #64 review, finding 177). When the OS did not report the process, the window relies on
/// the core, which attaches no window once it read the request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Asked {
    pid: u32,
    start_time: Option<u64>,
}

static ASKED: Mutex<Option<Asked>> = Mutex::new(None);

fn asked() -> MutexGuard<'static, Option<Asked>> {
    ASKED
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Whether the process `pid` the OS reports behind the channel now may be the core `asked`
/// was: the same pid, unless the OS gives both start times and they differ.
fn may_be_asked(
    asked: Option<Asked>,
    pid: Option<u32>,
    start_time: impl FnOnce(u32) -> Option<u64>,
) -> bool {
    match (asked, pid) {
        (Some(asked), Some(pid)) if asked.pid == pid => match (asked.start_time, start_time(pid)) {
            (Some(then), Some(now)) => then == now,
            _ => true,
        },
        _ => false,
    }
}

fn start_time(pid: u32) -> Option<u64> {
    core_procs::lookup(pid).map(|process| process.start_time)
}

/// Why the core could not be reached.
pub enum ReachError {
    /// No connection: no core runs, the channel is not this user's, or an IO error.
    Connect(ConnectError),
    /// The core answered and refused this window, or its answer does not fit: another
    /// protocol version, or another pid than the process behind the channel.
    Refused(String),
    /// The core closed the connection during the handshake; it may be ending.
    Closed,
    /// The core took the connection and did not answer within five seconds: it is stuck.
    /// `core_pid` is the process behind the channel, if the OS reported it.
    NoAnswer { core_pid: Option<u32> },
}

impl ReachError {
    fn not_running(&self) -> bool {
        matches!(self, Self::Connect(ConnectError::NotRunning))
    }

    /// Every instance of the channel stayed in use for the two seconds `connect` waits.
    pub fn busy(&self) -> bool {
        let Self::Connect(ConnectError::Io(e)) = self else {
            return false;
        };
        e.raw_os_error() == Some(ERROR_PIPE_BUSY)
    }
}

/// Connects to this user's core if it is running. Never starts one.
pub async fn connect_running() -> Result<Core, ReachError> {
    let endpoint = Endpoint::for_current_user().map_err(|e| ReachError::Connect(e.into()))?;
    let (conn, core_pid) = timo_ipc::connect_with_pid(&endpoint)
        .await
        .map_err(ReachError::Connect)?;
    handshake(conn, core_pid).await
}

/// Looks for a core of an earlier build of Timo in this Windows session, which listens under a
/// name this build does not use (round 11 of the PR #64 review, finding 139).
pub async fn earlier_core() -> Earlier {
    match Endpoint::for_current_user() {
        Ok(endpoint) => timo_ipc::earlier_core(&endpoint).await,
        Err(e) => Earlier::Unknown(e.to_string()),
    }
}

/// Why no core is started beside a core of an earlier build, or one that may be: its terminal
/// would go on unseen, and a second terminal would start. None if there is none.
fn earlier_refusal(earlier: &Earlier) -> Option<String> {
    match earlier {
        Earlier::NotRunning => None,
        // Only who serves the pipe is known: neither that it is a core nor what ending it
        // would end (round 12 of the PR #64 review, finding 152).
        Earlier::Running { pid } => Some(format!(
            "이전 판의 티모 코어가 쓰던 통로를 이 Windows 세션의 프로세스 {pid}가 열고 있습니다. \
             이전 판의 티모 코어일 수 있습니다. 이 창은 그 프로세스와 통신하지 않으므로 \
             그 터미널을 보여 주지 못하고, 새 코어도 띄우지 않았습니다. \
             그 프로세스가 무엇인지 작업 관리자에서 확인해 주세요. 그 프로세스를 끝내도 \
             그 터미널에서 돌던 프로그램은 끝나지 않을 수 있습니다. 그 통로가 닫힌 뒤 창을 다시 열어 주세요."
        )),
        Earlier::Unknown(why) => Some(format!(
            "이전 판의 티모 코어 통로가 있지만 누가 열었는지 확인하지 못했습니다. \
             이전 판의 코어가 돌고 있을 수 있어 새 코어는 띄우지 않았습니다. ({why})"
        )),
    }
}

/// Whether this Windows can run Timo's terminal (`find` looks for `ReleasePseudoConsole`). The
/// core would refuse before starting a shell, but the window drops what the core writes to its
/// error output, so the window says why itself (round 11 of the PR #64 review, finding 142).
fn windows_supported(
    find: impl FnOnce() -> io::Result<timo_core::conpty::Release>,
) -> Result<(), String> {
    find().map(|_| ()).map_err(|e| {
        format!(
            "이 Windows에서는 티모가 터미널을 열 수 없습니다. 티모에는 Windows 11 24H2(빌드 26100) \
             이상 또는 Windows Server 2025 이상이 필요합니다. ({e})"
        )
    })
}

/// Connects to this user's core, starting it first if none is running.
/// The error is a sentence for the window to show.
pub async fn connect_or_start() -> Result<Core, String> {
    let _starting = STARTING.lock().await;
    if quit::is_quitting() {
        return Err("티모를 끝내는 중이라 터미널에 붙지 않았습니다.".into());
    }
    match connect_running().await {
        Ok(core) => return Ok(core),
        Err(e) if e.not_running() => {}
        Err(e) => return Err(describe(&e)),
    }
    if let Some(why) = earlier_refusal(&earlier_core().await) {
        return Err(why);
    }
    windows_supported(timo_core::conpty::Release::find)?;
    // Only that the channel is not open is known (round 18 of the PR #64 review, finding 210).
    if started_core().is_some() {
        return Err("앞서 띄운 티모 코어의 통로가 열려 있지 않습니다. \
                    코어가 아직 통로를 열지 못했거나, 끝나는 중이라 통로를 닫았을 수 있습니다. \
                    트레이의 「완전히 종료」로 끝낸 뒤 다시 열어 주세요."
            .into());
    }
    let path = core_path().map_err(|e| format!("티모 코어 실행 파일을 찾지 못했습니다. {e}"))?;
    start(&path)
        .map_err(|e| format!("티모 코어를 띄우지 못했습니다. ({}: {e})", path.display()))?;
    let deadline = Instant::now() + START_WAIT;
    loop {
        tokio::time::sleep(Duration::from_millis(100)).await;
        match connect_running().await {
            Ok(core) => return Ok(core),
            Err(e) if e.not_running() && Instant::now() < deadline => {}
            Err(e) if e.not_running() => {
                return Err("티모 코어를 띄웠지만 10초 안에 응답하지 않았습니다.".into());
            }
            Err(e) => return Err(describe(&e)),
        }
    }
}

/// `ERROR_PIPE_BUSY`: every instance of the named pipe is in use.
const ERROR_PIPE_BUSY: i32 = 231;

/// A sentence for the window about why the core could not be reached.
pub fn describe(error: &ReachError) -> String {
    match error {
        ReachError::Connect(ConnectError::NotRunning) => "티모 코어가 실행 중이 아닙니다.".into(),
        ReachError::Connect(ConnectError::NotThisUser(why)) => format!(
            "티모 코어의 통로가 이 사용자의 것이 아니어서 붙지 않았습니다. \
             다른 사용자가 같은 이름의 통로를 먼저 만들었을 수 있습니다. ({why})"
        ),
        // Every instance of the channel is taken: a core that ends keeps serving the
        // connections it has after it let go of its listener (round 18 of the PR #64 review,
        // finding 210).
        error if error.busy() => "티모 코어의 통로가 2초 동안 바빠 열리지 않았습니다. \
                                  코어가 끝나는 중이라 새 연결을 받지 않을 수 있습니다."
            .into(),
        ReachError::Connect(ConnectError::Io(e)) => {
            format!("티모 코어에 붙지 못했습니다. ({e})")
        }
        ReachError::Refused(why) => format!(
            "티모 코어가 이 창의 연결을 받지 않았습니다. 창과 코어의 판이 다를 수 있습니다. ({why})"
        ),
        ReachError::Closed => {
            "티모 코어가 연결을 바로 닫았습니다. 코어가 끝나는 중일 수 있습니다.".into()
        }
        ReachError::NoAnswer { .. } => "티모 코어가 5초 안에 응답하지 않습니다.".into(),
    }
}

async fn handshake(conn: BoxConn, os_pid: Option<u32>) -> Result<Core, ReachError> {
    let mut conn = Framed::new(conn, FrameCodec::new());
    let client = format!("timo-window {}", env!("CARGO_PKG_VERSION"));
    let hello = Frame::Control(Control::Hello {
        protocol: PROTOCOL_VERSION,
        client,
    });
    if conn.send(hello).await.is_err() {
        return Err(ReachError::Closed);
    }
    let answer = match tokio::time::timeout(ANSWER_WAIT, conn.next()).await {
        Ok(answer) => answer,
        Err(_) => return Err(ReachError::NoAnswer { core_pid: os_pid }),
    };
    match answer {
        Some(Ok(Frame::Control(Control::Welcome { protocol, core_pid }))) => {
            if protocol != PROTOCOL_VERSION {
                return Err(ReachError::Refused(format!(
                    "the core speaks protocol {protocol}, this window {PROTOCOL_VERSION}"
                )));
            }
            if let Some(os_pid) = os_pid
                && os_pid != core_pid
            {
                return Err(ReachError::Refused(format!(
                    "the core says it is process {core_pid}, the OS reports {os_pid}"
                )));
            }
            Ok(Core { conn, pid: os_pid })
        }
        Some(Ok(Frame::Control(Control::Error { message }))) => Err(ReachError::Refused(message)),
        Some(Ok(_)) => Err(ReachError::Refused("an unexpected answer".into())),
        None | Some(Err(_)) => Err(ReachError::Closed),
    }
}

/// The core is built and shipped next to the window's executable.
fn core_path() -> io::Result<PathBuf> {
    let path = std::env::current_exe()?.with_file_name("timo-core.exe");
    if path.is_file() {
        Ok(path)
    } else {
        Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("{}이(가) 없습니다.", path.display()),
        ))
    }
}

/// The core this window process started, from its start until the window sees it end.
///
/// The window holds the child process and its handle, so the pid stays the core's for as long
/// as this is kept. The core is identified by that pid
/// and the marker on its command line; its start time is not needed, so a core whose start
/// time could not be read is still kept and can still be ended.
struct Started {
    pid: u32,
    marker: String,
    /// Asks the task that holds the child to end it; it answers whether the child ended.
    kill: mpsc::UnboundedSender<oneshot::Sender<Result<(), String>>>,
}

static STARTED: Mutex<Option<Started>> = Mutex::new(None);

/// How long the holder waits for the child after asking it to end.
const KILL_WAIT: Duration = Duration::from_secs(5);

fn started() -> MutexGuard<'static, Option<Started>> {
    STARTED
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// A value new for each start, so each core this window starts carries its own marker.
fn new_marker() -> String {
    let mut value = String::new();
    for _ in 0..2 {
        // Each RandomState has keys from the OS's random source.
        let mut hasher = RandomState::new().build_hasher();
        hasher.write_u32(std::process::id());
        if let Ok(now) = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH) {
            hasher.write_u128(now.as_nanos());
        }
        value.push_str(&format!("{:016x}", hasher.finish()));
    }
    format!("{}{value}", timo_core::STARTED_BY_WINDOW)
}

/// Starts the core detached from this window, so it keeps running when the window ends.
fn start(path: &Path) -> io::Result<()> {
    let marker = new_marker();
    let mut command = tokio::process::Command::new(path);
    command.arg(&marker);
    // Not the window's current folder: the core should not start inside some project.
    if let Some(folder) = path.parent() {
        command.current_dir(folder);
    }
    command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(false);
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    command.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
    let child = command.spawn()?;
    let Some(pid) = child.id() else {
        // Already ended and collected: there is nothing to hold.
        return Err(io::Error::other("the core ended right after it started"));
    };
    let (kill, kill_requests) = mpsc::unbounded_channel();
    *started() = Some(Started {
        pid,
        marker: marker.clone(),
        kill,
    });
    tauri::async_runtime::spawn(hold(child, kill_requests, pid, marker));
    Ok(())
}

/// Holds the child until it is seen to end, and ends it when asked. Only an end the OS
/// reported lets the child go: if waiting for it fails, whether it ended is not known, and it
/// stays held so the window can still report it and ask again.
///
/// A request is answered when the child has ended (Ok), or with why not: it could not be asked
/// to end, did not end within five seconds, or waiting for it failed.
async fn hold(
    mut child: tokio::process::Child,
    mut kill_requests: mpsc::UnboundedReceiver<oneshot::Sender<Result<(), String>>>,
    pid: u32,
    marker: String,
) {
    // False once waiting has failed: then it is tried again only when asked to end the child.
    let mut watching = true;
    loop {
        tokio::select! {
            status = child.wait(), if watching => match status {
                Ok(_) => break,
                Err(_) => watching = false,
            },
            request = kill_requests.recv() => {
                // The slot let this child go; nothing is left to answer.
                let Some(reply) = request else { return };
                if let Err(e) = child.start_kill() {
                    let _ = reply.send(Err(e.to_string()));
                    continue;
                }
                match tokio::time::timeout(KILL_WAIT, child.wait()).await {
                    Ok(Ok(_)) => {
                        release(pid, &marker);
                        let _ = reply.send(Ok(()));
                        return;
                    }
                    Ok(Err(e)) => {
                        watching = false;
                        let _ = reply.send(Err(format!("끝났는지 확인하지 못했습니다: {e}")));
                    }
                    Err(_) => {
                        let _ = reply.send(Err("5초 안에 끝나지 않았습니다".into()));
                    }
                }
            }
        }
    }
    release(pid, &marker);
}

/// Forgets the core of this start, once it is seen to have ended.
fn release(pid: u32, marker: &str) {
    let mut slot = started();
    if slot
        .as_ref()
        .is_some_and(|s| s.pid == pid && s.marker == marker)
    {
        *slot = None;
    }
}

/// The core this window started, while the window holds it.
pub struct OwnCore {
    pub pid: u32,
    /// The process as the OS describes it now, with its start time; None if it could not
    /// be read.
    pub process: Option<ProgramInfo>,
}

/// The core this window started, while the window holds it. Whether it is still running
/// or could be read does not matter: until the holder sees it end it is this window's to
/// report and to end, so it is never forgotten while it may run.
pub fn started_core() -> Option<OwnCore> {
    let slot = started();
    let started = slot.as_ref()?;
    Some(OwnCore {
        pid: started.pid,
        process: core_procs::lookup(started.pid),
    })
}

/// The core this window started, if `pid` (the process behind the channel) is it.
pub fn own_core(pid: Option<u32>) -> Option<OwnCore> {
    started_core().filter(|own| Some(own.pid) == pid)
}

/// Ends the core this window started, through the child process the window holds, if it
/// still carries the marker of that start. Ok when the core has ended. The error is for
/// the window.
pub async fn end_own_core(pid: u32) -> Result<(), String> {
    let kill = {
        let slot = started();
        match slot.as_ref() {
            Some(started)
                if started.pid == pid
                    && core_procs::command_line_has(started.pid, &started.marker) =>
            {
                started.kill.clone()
            }
            Some(_) => {
                return Err("티모 창이 띄운 그 코어인지 확인하지 못해 끝내지 않았습니다.".into());
            }
            // The holder saw it end.
            None => return Ok(()),
        }
    };
    let (reply, answer) = oneshot::channel();
    if kill.send(reply).is_err() {
        // The holder stopped. It lets the slot go only when it saw the child end.
        return match started().as_ref() {
            Some(started) if started.pid == pid => {
                Err("티모 코어를 끝냈는지 확인하지 못했습니다.".into())
            }
            _ => Ok(()),
        };
    }
    match tokio::time::timeout(KILL_WAIT + Duration::from_secs(2), answer).await {
        Ok(Ok(Ok(()))) => Ok(()),
        Ok(Ok(Err(why))) => Err(format!("티모 코어를 끝내지 못했습니다. ({why})")),
        Ok(Err(_)) => Err("티모 코어를 끝냈는지 확인하지 못했습니다.".into()),
        Err(_) => Err("티모 코어를 끝내라고 한 뒤 응답이 없습니다.".into()),
    }
}

/// How asking the core to end went.
#[derive(Debug)]
pub enum Ending {
    /// The core closed the connection and its process ended within the wait.
    Ended {
        /// What ran in the terminal when it began to end (its `ShuttingDown`; unknown if it
        /// did not say).
        listed: Programs,
        /// Whether it read the terminal's output to its end (its `Finished`); None if it did
        /// not say.
        output_read_to_end: Option<bool>,
    },
    /// The core was not seen to end within the wait.
    NotEnded {
        /// What it listed when it began to end (`ShuttingDown`); None if it did not answer
        /// within the wait, while it may still have been checking what runs.
        listed: Option<Programs>,
        /// Whether it said it read the terminal's output to its end (its `Finished`): a core
        /// that said so may still not have ended (round 12 of the PR #64 review, finding 153).
        output_read_to_end: Option<bool>,
        /// What the OS last said of the core's process: None if it was not asked, because
        /// the core had not closed the connection yet; `Unknown` if it could not say.
        last: Option<core_procs::Liveness>,
    },
}

fn unknown() -> Programs {
    Programs {
        known: false,
        programs: Vec::new(),
    }
}

impl Core {
    /// Whether this window process asked this core to end (see `Asked`).
    pub fn was_asked_to_end(&self) -> bool {
        may_be_asked(*asked(), self.pid, start_time)
    }

    pub async fn send(&mut self, control: Control) -> io::Result<()> {
        self.conn.send(Frame::Control(control)).await
    }

    /// Which programs run in the terminal besides the shell.
    pub async fn programs(&mut self) -> io::Result<Programs> {
        self.send(Control::QueryPrograms).await?;
        let answer = tokio::time::timeout(ANSWER_WAIT, async {
            loop {
                match self.conn.next().await {
                    Some(Ok(Frame::Control(Control::Programs(programs)))) => return Ok(programs),
                    Some(Ok(_)) => {}
                    Some(Err(e)) => return Err(e),
                    None => return Err(io::Error::other("the core closed the connection")),
                }
            }
        })
        .await;
        answer.unwrap_or_else(|_| Err(io::Error::other("the core did not answer")))
    }

    /// Asks the core to end the terminal, everything in it, and itself (the person agreed:
    /// zm-docs DEC-0300), and waits up to `wait` for the connection to close and for
    /// `process`, the core's process, to be gone.
    pub async fn shutdown(&mut self, wait: Duration, process: &ProgramInfo) -> Ending {
        let mut listed = None;
        let mut read = None;
        let mut last = None;
        let outcome = tokio::time::timeout(wait, async {
            self.ask_to_end(&mut listed, &mut read).await;
            // The core closes this connection first and then exits. A process that cannot
            // be read counts as running until the wait is over, and is said to be unchecked.
            loop {
                let now = core_procs::liveness(process);
                last = Some(now);
                if now == core_procs::Liveness::Ended {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        })
        .await;
        match outcome {
            Ok(()) => Ending::Ended {
                listed: listed.unwrap_or_else(unknown),
                output_read_to_end: read,
            },
            Err(_) => Ending::NotEnded {
                listed,
                output_read_to_end: read,
                last,
            },
        }
    }

    /// Asks a core whose process is not known to end, as `shutdown` does, and waits up to
    /// `wait` for it to close the connection. Whether it ended cannot be checked. What it
    /// listed when it began to end (round 15, finding 182), and whether it said it read the
    /// terminal's output to its end (round 12, finding 153).
    pub async fn ask_to_end_unchecked(
        &mut self,
        wait: Duration,
    ) -> (Option<Programs>, Option<bool>) {
        let (mut listed, mut read) = (None, None);
        let _ = tokio::time::timeout(wait, self.ask_to_end(&mut listed, &mut read)).await;
        (listed, read)
    }

    /// Sends `Shutdown` and reads the answers until the core closes the connection. `listed`
    /// gets its `ShuttingDown`, `read` its `Finished`: this connection is not attached, and
    /// the window has closed the one that was, so this is where it learns whether the
    /// terminal's last output was read (round 11 of the PR #64 review, finding 138).
    async fn ask_to_end(&mut self, listed: &mut Option<Programs>, read: &mut Option<bool>) {
        // Before it is sent: once part of it may have gone, the core may take it. A send that
        // failed did not hand the whole request over, and a core can take only a whole one:
        // that core is not remembered as asked, so the window may attach to it again (round
        // 17 of the PR #64 review, finding 200).
        let before = self.pid.map(|pid| {
            asked().replace(Asked {
                pid,
                start_time: start_time(pid),
            })
        });
        let forget = || {
            if let Some(before) = before {
                *asked() = before;
            }
        };
        if self.send(Control::Shutdown).await.is_err() {
            forget();
            return;
        }
        loop {
            match self.conn.next().await {
                Some(Ok(Frame::Control(Control::ShuttingDown(programs)))) => {
                    *listed = Some(programs);
                }
                Some(Ok(Frame::Control(Control::Finished { output_read_to_end }))) => {
                    *read = Some(output_read_to_end);
                }
                Some(Ok(_)) => {}
                // The core closed the connection, so it reads nothing more from it. A core that
                // took the request attaches no window itself (`ATTACH_WHILE_ENDING`); one that
                // closed with no answer may not have read it, and then never will. Either way
                // the window need not remember it, and a request that was lost does not keep
                // the window from that core (round 17 of the PR #64 review, finding 200). A
                // read that failed is not that: the core may still read the request.
                None => {
                    if listed.is_none() && read.is_none() {
                        forget();
                    }
                    return;
                }
                Some(Err(_)) => return,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A core this window process asked to end is the same pid, unless the OS gives both
    /// start times and they differ: a later process that took the pid is not it (round 15 of
    /// the PR #64 review, finding 177).
    #[test]
    fn a_core_asked_to_end_is_known_by_its_pid_and_start_time() {
        let asked = Some(Asked {
            pid: 7,
            start_time: Some(100),
        });
        assert!(may_be_asked(asked, Some(7), |_| Some(100)));
        assert!(
            !may_be_asked(asked, Some(7), |_| Some(200)),
            "a later process"
        );
        assert!(
            may_be_asked(asked, Some(7), |_| None),
            "not known: taken for it"
        );
        assert!(!may_be_asked(asked, Some(8), |_| Some(100)));
        assert!(!may_be_asked(asked, None, |_| Some(100)));
        assert!(!may_be_asked(None, Some(7), |_| Some(100)));
        let unknown_start = Some(Asked {
            pid: 7,
            start_time: None,
        });
        assert!(may_be_asked(unknown_start, Some(7), |_| Some(200)));
    }

    /// On a Windows before 24H2 the window says why it starts no core (round 11, finding 142).
    #[test]
    fn a_windows_that_cannot_release_a_console_is_named_before_a_core_starts() {
        let refused = windows_supported(|| Err(timo_core::conpty::unsupported())).unwrap_err();
        assert!(refused.contains("Windows 11 24H2"), "{refused}");
        assert!(refused.contains("Windows Server 2025"), "{refused}");
        assert_eq!(windows_supported(timo_core::conpty::Release::find), Ok(()));
    }

    /// A core of an earlier build in this session keeps the window from starting another, and
    /// the window says why (round 11, finding 139).
    #[test]
    fn no_core_is_started_beside_one_of_an_earlier_build() {
        assert_eq!(earlier_refusal(&Earlier::NotRunning), None);
        let running = earlier_refusal(&Earlier::Running { pid: 4321 }).unwrap();
        assert!(running.contains("4321"), "{running}");
        assert!(running.contains("새 코어도 띄우지 않았습니다"), "{running}");
        // Only who serves the pipe is known (round 12, finding 152).
        assert!(running.contains("끝나지 않을 수 있습니다"), "{running}");
        assert!(!running.contains("함께 끝납니다"), "{running}");
        let unknown = earlier_refusal(&Earlier::Unknown("why".into())).unwrap();
        assert!(unknown.contains("확인하지 못했습니다"), "{unknown}");
        assert!(unknown.contains("새 코어는 띄우지 않았습니다"), "{unknown}");
    }

    /// A core that answered both `ShuttingDown` and `Finished` but did not close the
    /// connection within the wait: the window keeps what it was told of the output, whether
    /// it knows the core's process or not (round 12 of the PR #64 review, finding 153).
    #[tokio::test]
    async fn what_the_core_said_of_the_output_is_kept_when_it_does_not_end_in_time() {
        /// A core that answers `Shutdown` and keeps the connection open until the test ends.
        fn answering_core() -> (Core, tokio::sync::oneshot::Sender<()>) {
            let (window_side, core_side) = tokio::io::duplex(64 * 1024);
            let (done, wait) = tokio::sync::oneshot::channel::<()>();
            tokio::spawn(async move {
                let mut conn = Framed::new(core_side, FrameCodec::new());
                while let Some(Ok(frame)) = conn.next().await {
                    if frame == Frame::Control(Control::Shutdown) {
                        let listed = Control::ShuttingDown(unknown());
                        conn.send(Frame::Control(listed)).await.unwrap();
                        let finished = Control::Finished {
                            output_read_to_end: false,
                        };
                        conn.send(Frame::Control(finished)).await.unwrap();
                        let _ = wait.await;
                        return;
                    }
                }
            });
            let core = Core {
                conn: Framed::new(Box::new(window_side), FrameCodec::new()),
                pid: None,
            };
            (core, done)
        }

        let (mut core, done) = answering_core();
        // An odd pid: no real process has it, and it is not asked while the connection is open.
        let process = ProgramInfo {
            pid: 3,
            name: "timo-core.exe".into(),
            start_time: 1,
        };
        let ending = core.shutdown(Duration::from_millis(300), &process).await;
        assert!(
            matches!(
                ending,
                Ending::NotEnded {
                    listed: Some(_),
                    output_read_to_end: Some(false),
                    last: None
                }
            ),
            "{ending:?}"
        );
        drop(done);

        // What it listed is kept too (round 15 of the PR #64 review, finding 182).
        let (mut core, done) = answering_core();
        let (listed, read) = core.ask_to_end_unchecked(Duration::from_millis(300)).await;
        assert!(listed.is_some(), "the list it sent");
        assert_eq!(read, Some(false));
        drop(done);
    }

    /// A request to end that could not be sent, or whose core closed the connection with no
    /// answer, leaves no memory of the core as asked, so the window may attach to it again.
    /// One still on its way, or answered, does (round 17 of the PR #64 review, finding 200).
    /// The memory is the window process's own, so this test alone sets it.
    #[tokio::test]
    async fn a_core_is_remembered_as_asked_only_while_it_may_still_take_the_request() {
        let pid = std::process::id();
        let gone = |pid| {
            let (window_side, core_side) = tokio::io::duplex(64);
            drop(core_side);
            Core {
                conn: Framed::new(Box::new(window_side), FrameCodec::new()),
                pid: Some(pid),
            }
        };
        let mut core = gone(pid);
        let (listed, read) = core.ask_to_end_unchecked(Duration::from_millis(300)).await;
        assert!(listed.is_none() && read.is_none());
        assert!(!core.was_asked_to_end(), "not sent: not asked");

        let (window_side, core_side) = tokio::io::duplex(64 * 1024);
        let mut sent = Core {
            conn: Framed::new(Box::new(window_side), FrameCodec::new()),
            pid: Some(pid),
        };
        let _ = sent.ask_to_end_unchecked(Duration::from_millis(100)).await;
        assert!(sent.was_asked_to_end(), "on its way: asked");
        drop(core_side);
        *asked() = None;

        // The core reads the request and closes, with no answer or with one.
        for answer in [None, Some(Control::ShuttingDown(unknown()))] {
            let (window_side, core_side) = tokio::io::duplex(64 * 1024);
            let answered = answer.is_some();
            let core = tokio::spawn(async move {
                let mut conn = Framed::new(core_side, FrameCodec::new());
                let request = conn.next().await;
                assert!(
                    matches!(request, Some(Ok(Frame::Control(Control::Shutdown)))),
                    "{request:?}"
                );
                if let Some(answer) = answer {
                    conn.send(Frame::Control(answer)).await.unwrap();
                }
            });
            let mut closed = Core {
                conn: Framed::new(Box::new(window_side), FrameCodec::new()),
                pid: Some(pid),
            };
            let (listed, _) = closed.ask_to_end_unchecked(Duration::from_secs(5)).await;
            core.await.unwrap();
            assert_eq!(listed.is_some(), answered);
            assert_eq!(closed.was_asked_to_end(), answered, "answered: {answered}");
            *asked() = None;
        }
    }

    /// A core of another protocol version answers the handshake: the window refuses it and
    /// sends it nothing more, so it never asks that core to shut down. Version 5 is the core
    /// that attaches a window while it ends its terminal (round 14 of the PR #64 review,
    /// finding 166); version 6 reads no request while it lists what runs (round 16, finding
    /// 188); version 7 exits without waiting for the windows attached (round 17, finding 197);
    /// version 8 may be a core that does not wait for a window that attaches as the end comes
    /// (round 19, finding 215); version 9 sends every window a size asked for once the shell
    /// ended (round 20, finding 224); version 10 applies one while a program the shell left
    /// holds the console (round 21, finding 232).
    #[tokio::test]
    async fn a_core_of_another_version_is_refused_and_asked_nothing() {
        for protocol in [5, 6, 7, 8, 9, 10, 11, PROTOCOL_VERSION + 1] {
            refused_and_asked_nothing(protocol).await;
        }
    }

    async fn refused_and_asked_nothing(protocol: u32) {
        let (window_side, core_side) = tokio::io::duplex(64 * 1024);
        let core = tokio::spawn(async move {
            let mut conn = Framed::new(core_side, FrameCodec::new());
            let hello = conn.next().await;
            assert!(
                matches!(hello, Some(Ok(Frame::Control(Control::Hello { .. })))),
                "{hello:?}"
            );
            let welcome = Control::Welcome {
                protocol,
                core_pid: 1,
            };
            conn.send(Frame::Control(welcome)).await.unwrap();
            let mut after = Vec::new();
            while let Some(Ok(frame)) = conn.next().await {
                after.push(frame);
            }
            after
        });
        let answer = handshake(Box::new(window_side), None).await;
        assert!(
            matches!(&answer, Err(ReachError::Refused(why)) if why.contains("protocol")),
            "the window used a core of version {protocol}"
        );
        drop(answer);
        let after = core.await.unwrap();
        assert!(after.is_empty(), "the window sent more: {after:?}");
    }
}
