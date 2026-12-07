//! Where the core listens and how a client reaches it. The platform modules do the work.

use std::fmt;
use std::io;

use tokio::io::{AsyncRead, AsyncWrite};

use crate::windows as platform;

/// One connection, on either side of the channel.
pub trait Conn: AsyncRead + AsyncWrite + Unpin + Send + 'static {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send + 'static> Conn for T {}
pub type BoxConn = Box<dyn Conn>;

/// The address of the core of this OS user.
#[derive(Debug, Clone)]
pub struct Endpoint {
    pub(crate) inner: platform::Endpoint,
}

impl Endpoint {
    /// The endpoint the core and the window use.
    pub fn for_current_user() -> io::Result<Self> {
        Ok(Self {
            inner: platform::Endpoint::new(None)?,
        })
    }

    /// A separate endpoint for tests, so they never meet a core that is really running.
    pub fn for_test(name: &str) -> io::Result<Self> {
        Ok(Self {
            inner: platform::Endpoint::new(Some(name))?,
        })
    }

    /// Where it is: the pipe name. For messages and logs.
    pub fn describe(&self) -> String {
        self.inner.describe()
    }
}

#[derive(Debug)]
pub enum ConnectError {
    /// No core is listening.
    NotRunning,
    /// Something is listening, but it is not run by this OS user, or the endpoint is not private.
    NotThisUser(String),
    Io(io::Error),
}

impl fmt::Display for ConnectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotRunning => write!(f, "the core is not running"),
            Self::NotThisUser(why) => write!(f, "refused the endpoint: {why}"),
            Self::Io(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for ConnectError {}

impl From<io::Error> for ConnectError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

/// A core of an earlier build of Timo, under a name this build no longer uses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Earlier {
    /// None runs for this user in this Windows session.
    NotRunning,
    /// One runs: the process behind its pipe.
    Running { pid: u32 },
    /// A pipe of an earlier name is there, and who serves it could not be found out.
    Unknown(String),
}

/// Looks for a core of an earlier build of Timo for this user in this Windows session. It
/// does not speak this build's protocol, so it cannot be asked anything: a window tells the
/// person it runs, and starts no core beside it (round 11 of the PR #64 review, finding 139).
pub async fn earlier_core(endpoint: &Endpoint) -> Earlier {
    platform::earlier_core(&endpoint.inner).await
}

/// Held by the one Timo window process of this user in this Windows session.
pub struct WindowGuard {
    _inner: platform::WindowGuard,
}

/// Why this process may not be the window.
#[derive(Debug)]
pub enum ClaimError {
    /// Another window process holds it.
    Taken,
    /// Windows could not make it, so whether another window runs is not known.
    Failed(io::Error),
}

impl From<io::Error> for ClaimError {
    fn from(e: io::Error) -> Self {
        Self::Failed(e)
    }
}

/// Makes this process the one Timo window of this user in this Windows session, for as long as
/// it holds what this returns. The single-instance plugin ends a second window process, but
/// goes on as if it were the first when Windows cannot make its mutex. Two windows on one core
/// would break 「완전히 종료」: quitting in one would end the terminal under the other, which
/// keeps reading it (round 11 of the PR #64 review, finding 141).
pub fn claim_window() -> Result<WindowGuard, ClaimError> {
    Ok(WindowGuard {
        _inner: platform::claim_window(None)?,
    })
}

#[derive(Debug)]
pub enum BindError {
    /// A core of this user is already listening.
    AlreadyRunning,
    /// The endpoint is taken or not private (another user's pipe, a folder others can enter).
    NotPrivate(String),
    Io(io::Error),
}

impl fmt::Display for BindError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AlreadyRunning => write!(f, "a core is already running for this user"),
            Self::NotPrivate(why) => write!(f, "the endpoint is not private: {why}"),
            Self::Io(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for BindError {}

impl From<io::Error> for BindError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

/// The core's side: accepts connections from this OS user only.
pub struct Listener {
    inner: platform::Listener,
}

impl Listener {
    pub async fn bind(endpoint: &Endpoint) -> Result<Self, BindError> {
        Ok(Self {
            inner: platform::Listener::bind(&endpoint.inner).await?,
        })
    }

    /// Waits for the next client. Peers that are not this user are dropped and not returned.
    pub async fn accept(&mut self) -> io::Result<BoxConn> {
        self.inner.accept().await
    }
}

/// The client's side: connects only to a core that this OS user runs.
pub async fn connect(endpoint: &Endpoint) -> Result<BoxConn, ConnectError> {
    Ok(connect_with_pid(endpoint).await?.0)
}

/// Like [`connect`], and also returns the core's process id when the OS reports it, so a
/// client can end a core that took the connection but does not answer.
pub async fn connect_with_pid(endpoint: &Endpoint) -> Result<(BoxConn, Option<u32>), ConnectError> {
    platform::connect(&endpoint.inner).await
}
