//! Process checks for the quit flow. Which core may be ended by force is decided in
//! `core_client` (zm-baton AGENTS.md 6-3); this module only reads processes.
//!
//! Processes are compared by pid and start time, the core's rule (timo-core `procs`), so a
//! later process that reuses a pid is never taken for an earlier one.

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
/// None if the process list cannot be read or the core has ended.
pub fn under_core(core: &ProgramInfo) -> Option<Vec<ProgramInfo>> {
    core_procs::descendants(core)
}

/// Those of `programs` that still run (same pid and start time), each once.
pub fn still_running(programs: &[ProgramInfo]) -> Vec<ProgramInfo> {
    let mut left: Vec<ProgramInfo> = Vec::new();
    for program in programs {
        if !left.contains(program) && core_procs::is_running(program) {
            left.push(program.clone());
        }
    }
    left
}
