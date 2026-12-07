//! The channel between the Timo core and its clients (zm-docs DEC-0290 1).
//!
//! The core listens on one endpoint that only this OS user can open: a Windows named pipe
//! whose access list allows only this user's SID. Timo's first goal is Windows only (zm-docs
//! DEC-0299); the macOS socket comes with the port in the second goal.
//!
//! There is no TCP port and no token. Both sides also check who is on the other end:
//! the core drops a peer that is not this user, and a client refuses a core that is not
//! run by this user (another user could have created the endpoint first).

#[cfg(not(windows))]
compile_error!("Timo's first goal is Windows only (zm-docs DEC-0299); macOS comes second.");

mod endpoint;
pub mod proto;

mod windows;

pub use endpoint::{
    BindError, BoxConn, ClaimError, ConnectError, Earlier, Endpoint, Listener, WindowGuard,
    claim_window, connect, connect_with_pid, earlier_core,
};
pub use proto::{
    ATTACH_WHILE_ENDING, Control, Frame, FrameCodec, PROTOCOL_VERSION, ProgramInfo, Programs,
};
