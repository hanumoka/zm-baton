//! The Timo core (zm-docs DEC-0289): a background process that holds one terminal.
//!
//! Windows come and go; the core keeps the shell and its screen state. It listens only on
//! the private channel of `timo-ipc` (DEC-0290 1) and ends when a client sends `Shutdown`.

pub mod procs;
mod replies;
pub mod restore;
mod server;
pub mod shell;
pub mod terminal;

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use timo_ipc::{BindError, Endpoint, Listener};
use tokio::sync::Notify;

pub use terminal::{ShellCommand, Terminal};

/// The argument the window starts the core with. The window ends a core by force only if
/// the core's command line carries it (zm-baton AGENTS.md 6-3), so a core started by hand is
/// never ended by a window.
pub const STARTED_BY_WINDOW: &str = "--started-by-timo-window";

/// Size of the terminal until the first window attaches with its own size.
pub const START_ROWS: u16 = 24;
pub const START_COLS: u16 = 80;

#[derive(Debug)]
pub enum ServeError {
    Bind(BindError),
    Shell(std::io::Error),
}

impl fmt::Display for ServeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Bind(e) => write!(f, "cannot listen: {e}"),
            Self::Shell(e) => write!(f, "cannot start the shell: {e}"),
        }
    }
}

impl std::error::Error for ServeError {}

/// Listens on `endpoint`, starts the shell and serves clients until one sends `Shutdown`.
pub async fn serve(endpoint: &Endpoint, command: ShellCommand) -> Result<(), ServeError> {
    let mut listener = Listener::bind(endpoint).await.map_err(ServeError::Bind)?;
    let terminal =
        Arc::new(Terminal::start(START_ROWS, START_COLS, command).map_err(ServeError::Shell)?);
    let stop = Arc::new(Notify::new());
    loop {
        tokio::select! {
            accepted = listener.accept() => match accepted {
                Ok(conn) => {
                    tokio::spawn(server::handle(conn, Arc::clone(&terminal), Arc::clone(&stop)));
                }
                Err(e) => {
                    eprintln!("timo-core: accept failed: {e}");
                    tokio::time::sleep(Duration::from_millis(200)).await;
                }
            },
            () = stop.notified() => return Ok(()),
        }
    }
}

/// The shell of zm-docs DEC-0289 2-2.
pub fn default_shell() -> ShellCommand {
    Arc::new(shell::default_command)
}
