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
    BoxConn, ConnectError, Control, Endpoint, Frame, FrameCodec, PROTOCOL_VERSION, ProgramInfo,
    Programs,
};
use tokio::sync::oneshot;
use tokio_util::codec::Framed;

use crate::{procs, quit};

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
}

/// Connects to this user's core if it is running. Never starts one.
pub async fn connect_running() -> Result<Core, ReachError> {
    let endpoint = Endpoint::for_current_user().map_err(|e| ReachError::Connect(e.into()))?;
    let (conn, core_pid) = timo_ipc::connect_with_pid(&endpoint)
        .await
        .map_err(ReachError::Connect)?;
    handshake(conn, core_pid).await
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
    if started_core().is_some() {
        return Err("앞서 띄운 티모 코어가 아직 통로를 열지 않았습니다. \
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

/// A sentence for the window about why the core could not be reached.
pub fn describe(error: &ReachError) -> String {
    match error {
        ReachError::Connect(ConnectError::NotRunning) => "티모 코어가 실행 중이 아닙니다.".into(),
        ReachError::Connect(ConnectError::NotThisUser(why)) => format!(
            "티모 코어의 통로가 이 사용자의 것이 아니어서 붙지 않았습니다. \
             다른 사용자가 같은 이름의 통로를 먼저 만들었을 수 있습니다. ({why})"
        ),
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
    let name = if cfg!(windows) {
        "timo-core.exe"
    } else {
        "timo-core"
    };
    let path = std::env::current_exe()?.with_file_name(name);
    if path.is_file() {
        Ok(path)
    } else {
        Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("{}이(가) 없습니다.", path.display()),
        ))
    }
}

/// The core this window process started, while it runs.
struct Started {
    process: ProgramInfo,
    marker: String,
    /// Asks the task that holds the child process to end it; it answers whether it could.
    end: oneshot::Sender<oneshot::Sender<io::Result<()>>>,
}

static STARTED: Mutex<Option<Started>> = Mutex::new(None);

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
    #[cfg(windows)]
    {
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        command.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
    }
    #[cfg(unix)]
    command.process_group(0);
    let mut child = command.spawn()?;
    // The window holds the child (Windows: its handle; Unix: it is not collected yet), so
    // its pid stays its own until the task below sees it end.
    let process = child
        .id()
        .and_then(core_procs::lookup)
        .ok_or_else(|| io::Error::other("the core ended right after it started"))?;
    let (end, end_requests) = oneshot::channel::<oneshot::Sender<io::Result<()>>>();
    *started() = Some(Started {
        process: process.clone(),
        marker,
        end,
    });
    tauri::async_runtime::spawn(async move {
        tokio::select! {
            _ = child.wait() => {}
            Ok(reply) = end_requests => {
                let result = child.start_kill();
                let _ = child.wait().await;
                let _ = reply.send(result);
            }
        }
        let mut slot = started();
        if slot.as_ref().is_some_and(|s| s.process == process) {
            *slot = None;
        }
    });
    Ok(())
}

/// The core this window started, if it still runs.
pub fn started_core() -> Option<ProgramInfo> {
    started()
        .as_ref()
        .map(|s| s.process.clone())
        .filter(core_procs::is_running)
}

/// The core this window started, if `pid` (the process behind the channel) is it: the same
/// pid and start time, and its command line still carries the marker of that start.
pub fn own_core(pid: Option<u32>) -> Option<ProgramInfo> {
    let slot = started();
    let started = slot.as_ref()?;
    (Some(started.process.pid) == pid
        && core_procs::has_argument(&started.process, &started.marker))
    .then(|| started.process.clone())
}

/// Ends `core` by force, through the child process this window holds, if it is still the
/// core this window started and still carries its marker. The error is for the window.
pub async fn end_own_core(core: &ProgramInfo) -> Result<(), String> {
    let request = {
        let mut slot = started();
        match slot.take() {
            Some(started)
                if started.process == *core
                    && core_procs::has_argument(&started.process, &started.marker) =>
            {
                started.end
            }
            other => {
                *slot = other;
                return Err("티모 창이 띄운 그 코어가 아니어서 끝내지 않았습니다.".into());
            }
        }
    };
    let (reply, answer) = oneshot::channel();
    if request.send(reply).is_err() {
        return Err("티모 코어가 이미 끝났습니다.".into());
    }
    match answer.await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(e)) => Err(format!("티모 코어를 끝내지 못했습니다. ({e})")),
        Err(_) => Err("티모 코어가 이미 끝났습니다.".into()),
    }
}

/// What the core reported when it was asked to end.
pub struct Ending {
    /// The core closed the connection and its process ended within the wait.
    pub ended: bool,
    /// What ran under the shell when the core began to end (its `ShuttingDown`).
    pub listed: Vec<ProgramInfo>,
}

impl Core {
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

    /// Asks the core to end the terminal and itself, and waits up to `wait` for the
    /// connection to close and for `process`, the core's process, to be gone.
    pub async fn shutdown(mut self, wait: Duration, process: &ProgramInfo) -> Ending {
        let mut listed = Vec::new();
        let ended = tokio::time::timeout(wait, async {
            if self.send(Control::Shutdown).await.is_ok() {
                // The core answers `ShuttingDown` and then closes the connection.
                while let Some(Ok(frame)) = self.conn.next().await {
                    if let Frame::Control(Control::ShuttingDown { programs }) = frame {
                        listed = programs;
                    }
                }
            }
            // The core closes this connection first and then exits.
            while !procs::still_running(std::slice::from_ref(process)).is_empty() {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        })
        .await
        .is_ok();
        Ending { ended, listed }
    }

    /// Asks a core whose process is not known to end, and waits up to `wait` for it to
    /// close the connection. Whether it ended cannot be checked.
    pub async fn ask_to_end(mut self, wait: Duration) {
        let _ = tokio::time::timeout(wait, async {
            if self.send(Control::Shutdown).await.is_ok() {
                while let Some(Ok(_)) = self.conn.next().await {}
            }
        })
        .await;
    }
}
