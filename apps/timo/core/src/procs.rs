//! Programs under the terminal's shell: finding them, waiting for them, ending them.
//!
//! The core ends only its own shell and the processes under it (zm-baton AGENTS.md 6-3).
//! A process is identified by pid and start time, so a later process that reuses the pid
//! is never mistaken for it.

use std::collections::HashMap;

use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};
use timo_ipc::ProgramInfo;

fn processes(which: ProcessesToUpdate<'_>) -> Option<System> {
    let mut system = System::new().ok()?;
    system.refresh_processes_specifics(which, true, ProcessRefreshKind::nothing());
    Some(system)
}

fn info(pid: Pid, process: &sysinfo::Process) -> ProgramInfo {
    ProgramInfo {
        pid: pid.as_u32(),
        name: process.name().to_string_lossy().into_owned(),
        start_time: process.start_time(),
    }
}

/// Every process under `root`, not including `root`. None if the process list cannot be read.
pub fn descendants(root: u32) -> Option<Vec<ProgramInfo>> {
    let system = processes(ProcessesToUpdate::All)?;
    let processes = system.processes();
    let mut children: HashMap<Pid, Vec<Pid>> = HashMap::new();
    for (pid, process) in processes {
        if let Some(parent) = process.parent() {
            children.entry(parent).or_default().push(*pid);
        }
    }
    let mut found = Vec::new();
    let mut queue = vec![Pid::from_u32(root)];
    while let Some(parent) = queue.pop() {
        let Some(parent_process) = processes.get(&parent) else {
            continue;
        };
        for child in children.get(&parent).into_iter().flatten() {
            let Some(process) = processes.get(child) else {
                continue;
            };
            // Windows reuses pids: a process that started before this parent is not its child.
            if process.start_time() < parent_process.start_time() {
                continue;
            }
            found.push(info(*child, process));
            queue.push(*child);
        }
    }
    Some(found)
}

/// The process with this pid, if one is running.
pub fn lookup(pid: u32) -> Option<ProgramInfo> {
    let pid = Pid::from_u32(pid);
    let system = processes(ProcessesToUpdate::Some(&[pid]))?;
    system.process(pid).map(|process| info(pid, process))
}

/// Whether this exact process (same pid, same start time) is still running.
pub fn is_running(program: &ProgramInfo) -> bool {
    lookup(program.pid).is_some_and(|now| now.start_time == program.start_time)
}

/// Ends this exact process if it is still running. Returns whether it was asked to end.
pub fn kill(program: &ProgramInfo) -> bool {
    let pid = Pid::from_u32(program.pid);
    let Some(system) = processes(ProcessesToUpdate::Some(&[pid])) else {
        return false;
    };
    match system.process(pid) {
        Some(process) if process.start_time() == program.start_time => process.kill(),
        _ => false,
    }
}
