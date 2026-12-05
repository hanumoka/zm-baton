//! Process checks for the quit flow (zm-baton AGENTS.md 6-3). The window ends only the core
//! it talks to:
//!
//! 1. The pid comes from the private channel: the core's own answer, or the OS's report of
//!    the process behind the channel. It is never picked by name or list order.
//! 2. When the pid is learned, it must be a running `timo-core`; its start time is kept.
//! 3. When ending it, the process must still have that pid and start time, so a later
//!    process that reuses the pid is never ended.
//!
//! The same pid-and-start-time rule is the core's (timo-core `procs`), so it is used here.

use timo_core::procs as core_procs;
use timo_ipc::ProgramInfo;

/// The running `timo-core` process with this pid, with its start time.
pub fn core_process(pid: u32) -> Option<ProgramInfo> {
    let name = if cfg!(windows) {
        "timo-core.exe"
    } else {
        "timo-core"
    };
    core_procs::lookup(pid).filter(|process| process.name.eq_ignore_ascii_case(name))
}

/// Every process under the core: its terminal host, the shell and what runs in it.
/// Empty if the process list cannot be read.
pub fn under_core(core: &ProgramInfo) -> Vec<ProgramInfo> {
    core_procs::descendants(core.pid).unwrap_or_default()
}

/// Ends the core if it is still the same process.
pub fn kill_core(core: &ProgramInfo) -> bool {
    core_procs::kill(core)
}

/// Those of `programs` that still run (same pid and start time).
pub fn still_running(programs: &[ProgramInfo]) -> Vec<ProgramInfo> {
    programs
        .iter()
        .filter(|program| core_procs::is_running(program))
        .cloned()
        .collect()
}
