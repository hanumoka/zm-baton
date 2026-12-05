//! Reaching the core over the private channel, and starting it when none is running
//! (zm-docs DEC-0290 1: the window's Rust side opens the channel; the web page never does).

use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use timo_ipc::{
    BoxConn, ConnectError, Control, Endpoint, Frame, FrameCodec, PROTOCOL_VERSION, ProgramInfo,
    Programs,
};
use tokio_util::codec::Framed;

use crate::procs;

pub type Conn = Framed<BoxConn, FrameCodec>;

/// A connection that has passed the handshake.
pub struct Core {
    pub conn: Conn,
    pub pid: u32,
}

/// How long to wait for a core that was just started.
const START_WAIT: Duration = Duration::from_secs(10);
const ANSWER_WAIT: Duration = Duration::from_secs(5);

/// Why the core could not be reached.
pub enum ReachError {
    /// No connection: no core runs, the channel is not this user's, or an IO error.
    Connect(ConnectError),
    /// A core took the connection but did not complete the handshake: it is stuck.
    /// `core_pid` is its process, if the OS reported it.
    NoAnswer {
        core_pid: Option<u32>,
        why: io::Error,
    },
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
    handshake(conn)
        .await
        .map_err(|why| ReachError::NoAnswer { core_pid, why })
}

/// Connects to this user's core, starting it first if none is running.
/// The error is a sentence for the window to show.
pub async fn connect_or_start() -> Result<Core, String> {
    match connect_running().await {
        Ok(core) => return Ok(core),
        Err(e) if e.not_running() => {}
        Err(e) => return Err(describe(&e)),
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
        ReachError::NoAnswer { why, .. } => format!("티모 코어가 응답하지 않습니다. ({why})"),
    }
}

async fn handshake(conn: BoxConn) -> io::Result<Core> {
    let mut conn = Framed::new(conn, FrameCodec::new());
    let client = format!("timo-window {}", env!("CARGO_PKG_VERSION"));
    conn.send(Frame::Control(Control::Hello {
        protocol: PROTOCOL_VERSION,
        client,
    }))
    .await?;
    match tokio::time::timeout(ANSWER_WAIT, conn.next()).await {
        Ok(Some(Ok(Frame::Control(Control::Welcome { core_pid, .. })))) => Ok(Core {
            conn,
            pid: core_pid,
        }),
        Ok(Some(Ok(Frame::Control(Control::Error { message })))) => Err(io::Error::other(message)),
        Ok(_) => Err(io::Error::other(
            "the core closed the connection during the handshake",
        )),
        Err(_) => Err(io::Error::other("the core did not answer the handshake")),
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

/// Starts the core detached from this process, so it keeps running when the window ends.
fn start(path: &Path) -> io::Result<()> {
    let mut command = Command::new(path);
    // Lets a window later check this is a core a window started (zm-baton AGENTS.md 6-3).
    command.arg(timo_core::STARTED_BY_WINDOW);
    // Not the window's current folder: the core should not start inside some project.
    if let Some(folder) = path.parent() {
        command.current_dir(folder);
    }
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        command.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let mut child = command.spawn()?;
    // Collect its exit status when it ends, so no zombie is left while the window runs.
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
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
    /// connection to close and for `process` (the core, if it was found) to be gone.
    /// Returns whether it ended in time.
    pub async fn shutdown(mut self, wait: Duration, process: Option<&ProgramInfo>) -> bool {
        let ended = tokio::time::timeout(wait, async {
            if self.send(Control::Shutdown).await.is_ok() {
                // The core answers `ShuttingDown` and then closes the connection.
                while let Some(Ok(_)) = self.conn.next().await {}
            }
            // The core closes this connection first and then exits.
            while let Some(core) = process
                && !procs::still_running(std::slice::from_ref(core)).is_empty()
            {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        })
        .await;
        ended.is_ok()
    }
}
