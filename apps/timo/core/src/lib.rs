//! The Timo core (zm-docs DEC-0289): a background process that holds one terminal.
//!
//! Windows come and go; the core keeps the shell and its screen state. It listens only on
//! the private channel of `timo-ipc` (DEC-0290 1) and ends when a client sends `Shutdown`.

#[cfg(not(windows))]
compile_error!("Timo's first goal is Windows only (zm-docs DEC-0299); macOS comes second.");

pub mod conpty;
mod pipe;
pub mod procs;
mod replies;
pub mod restore;
mod server;
pub mod shell;
mod stream;
pub mod terminal;

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use timo_ipc::{BindError, Endpoint, Listener};
use tokio::sync::Notify;
use tokio::task::JoinSet;

/// How long the core, once its terminal was ended and every window attached closed its
/// connection, gives the other connections still open to send what they have: the answer to
/// a later `Shutdown`.
const CLIENTS_WAIT: Duration = Duration::from_millis(500);

pub use terminal::{ShellCommand, Terminal};

/// The argument the window starts the core with, followed by a value new for each start.
/// The window ends a core by force only if it started that core itself and the core's
/// command line carries that exact argument (zm-baton AGENTS.md 6-3).
pub const STARTED_BY_WINDOW: &str = "--started-by-timo-window=";

/// Whether `argument` is the window's marker: the prefix and a value of hex digits.
pub fn is_window_marker(argument: &std::ffi::OsStr) -> bool {
    argument
        .to_str()
        .and_then(|argument| argument.strip_prefix(STARTED_BY_WINDOW))
        .is_some_and(|value| !value.is_empty() && value.bytes().all(|b| b.is_ascii_hexdigit()))
}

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
/// Then it stops listening and lets go of the terminal's clients (`Terminal::close_clients`).
/// It waits, with no time limit, until every connection attached to the terminal had the rest
/// of the output and closed (round 17 of the PR #64 review, finding 197), then up to
/// `CLIENTS_WAIT` for the other connections still open to send what they have.
pub async fn serve(endpoint: &Endpoint, command: ShellCommand) -> Result<(), ServeError> {
    let mut listener = Listener::bind(endpoint).await.map_err(ServeError::Bind)?;
    let terminal =
        Arc::new(Terminal::start(START_ROWS, START_COLS, command).map_err(ServeError::Shell)?);
    let stop = Arc::new(Notify::new());
    let attached = server::attached();
    let mut connections = JoinSet::new();
    loop {
        tokio::select! {
            accepted = listener.accept() => match accepted {
                Ok(conn) => {
                    connections.spawn(server::handle(
                        conn,
                        Arc::clone(&terminal),
                        Arc::clone(&stop),
                        Arc::clone(&attached),
                    ));
                }
                Err(e) => {
                    eprintln!("timo-core: accept failed: {e}");
                    tokio::time::sleep(Duration::from_millis(200)).await;
                }
            },
            // A connection that ended is let go of.
            Some(_) = connections.join_next(), if !connections.is_empty() => {}
            () = stop.notified() => break,
        }
    }
    drop(listener);
    terminal.close_clients();
    let _ = attached.subscribe().wait_for(|count| *count == 0).await;
    let _ = tokio::time::timeout(CLIENTS_WAIT, async {
        while connections.join_next().await.is_some() {}
    })
    .await;
    Ok(())
}

/// The shell of zm-docs DEC-0289 2-2.
pub fn default_shell() -> ShellCommand {
    Arc::new(shell::default_command)
}
