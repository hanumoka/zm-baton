//! Where the core listens and how a client reaches it. The platform modules do the work.

use std::fmt;
use std::io;

use tokio::io::{AsyncRead, AsyncWrite};

#[cfg(unix)]
use crate::unix as platform;
#[cfg(windows)]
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
    /// Unix: in a folder made new for it; call `remove_test_folder` at the end.
    pub fn for_test(name: &str) -> io::Result<Self> {
        Ok(Self {
            inner: platform::Endpoint::new(Some(name))?,
        })
    }

    /// Unix: removes the folder `for_test` made, with the socket and lock in it, and nothing
    /// else. Windows: nothing to remove; a pipe goes away with its last handle.
    pub fn remove_test_folder(&self) {
        #[cfg(unix)]
        self.inner.remove_test_folder();
    }

    /// Where it is: the socket path or the pipe name. For messages and logs.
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
