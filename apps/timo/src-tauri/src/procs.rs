//! Process checks for the quit flow. Which core may be ended by force is decided in
//! `core_client` (zm-baton AGENTS.md 6-3); this module only reads processes.
//!
//! Processes are compared by pid and start time, the core's rule (timo-core `procs`), so a
//! later process that reuses a pid is never taken for an earlier one. A process the OS does
//! not describe is never taken for one that has ended.

use timo_core::procs::{self as core_procs, Liveness};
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
/// None if that cannot be known (see `timo_core::procs::descendants`).
pub fn under_core(core: &ProgramInfo) -> Option<Vec<ProgramInfo>> {
    core_procs::descendants(core)
}

/// Of some programs, those still running and those the OS did not describe, each once.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Left {
    pub running: Vec<ProgramInfo>,
    pub unknown: Vec<ProgramInfo>,
}

impl Left {
    pub fn is_empty(&self) -> bool {
        self.running.is_empty() && self.unknown.is_empty()
    }
}

/// Sorts `programs` by `liveness`; ended ones are left out.
pub fn left_of(programs: &[ProgramInfo], liveness: impl Fn(&ProgramInfo) -> Liveness) -> Left {
    let mut left = Left::default();
    for program in programs {
        if left.running.contains(program) || left.unknown.contains(program) {
            continue;
        }
        match liveness(program) {
            Liveness::Running => left.running.push(program.clone()),
            Liveness::Unknown => left.unknown.push(program.clone()),
            Liveness::Ended => {}
        }
    }
    left
}

pub fn still_running(programs: &[ProgramInfo]) -> Left {
    left_of(programs, core_procs::liveness)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn program(pid: u32) -> ProgramInfo {
        ProgramInfo {
            pid,
            name: format!("p{pid}"),
            start_time: 1,
        }
    }

    #[test]
    fn a_program_that_cannot_be_read_is_kept_apart_not_dropped() {
        let programs = [program(1), program(2), program(3), program(1)];
        let left = left_of(&programs, |p| match p.pid {
            1 => Liveness::Running,
            2 => Liveness::Unknown,
            _ => Liveness::Ended,
        });
        assert_eq!(left.running, vec![program(1)]);
        assert_eq!(left.unknown, vec![program(2)]);
        assert!(left_of(&[program(3)], |_| Liveness::Ended).is_empty());
    }
}
