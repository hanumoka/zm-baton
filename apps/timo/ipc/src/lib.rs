//! The channel between the Timo core and its clients (zm-docs DEC-0290 1).
//!
//! The core listens on one endpoint that only this OS user can open:
//! - macOS (and other Unix): a Unix socket inside a folder only this user can enter.
//! - Windows: a named pipe whose access list allows only this user's SID.
//!
//! There is no TCP port and no token. Both sides also check who is on the other end:
//! the core drops a peer that is not this user, and a client refuses a core that is not
//! run by this user (another user could have created the endpoint first).

mod endpoint;
pub mod proto;

#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

pub use endpoint::{
    BindError, BoxConn, ConnectError, Endpoint, Listener, connect, connect_with_pid,
};
pub use proto::{Agreed, Control, Frame, FrameCodec, PROTOCOL_VERSION, ProgramInfo, Programs};
