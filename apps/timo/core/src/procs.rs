//! Programs under the terminal's shell: finding them, waiting for them, ending them.
//!
//! The core ends only its own shell and the processes under it (zm-baton AGENTS.md 6-3).
//! A process is identified by pid and start time, so a later process that reuses the pid
//! is never mistaken for it.

use std::collections::HashMap;
use std::ffi::OsString;

use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
use timo_ipc::ProgramInfo;

fn processes(which: ProcessesToUpdate<'_>) -> Option<System> {
    processes_with(which, ProcessRefreshKind::nothing())
}

fn processes_with(which: ProcessesToUpdate<'_>, kind: ProcessRefreshKind) -> Option<System> {
    let mut system = System::new().ok()?;
    system.refresh_processes_specifics(which, true, kind);
    Some(system)
}

/// This one process with its command line read.
fn with_command_line(pid: Pid) -> Option<System> {
    let kind = ProcessRefreshKind::nothing().with_cmd(UpdateKind::Always);
    processes_with(ProcessesToUpdate::Some(&[pid]), kind)
}

/// Whether `marker` is one of the arguments after the program path, exactly.
fn carries(command_line: &[OsString], marker: &str) -> bool {
    command_line
        .iter()
        .skip(1)
        .any(|argument| argument == marker)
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

/// Whether this exact process (same pid, same start time) has `marker` among its arguments.
/// False if its command line cannot be read.
pub fn has_argument(program: &ProgramInfo, marker: &str) -> bool {
    let pid = Pid::from_u32(program.pid);
    with_command_line(pid)
        .and_then(|system| {
            system.process(pid).map(|process| {
                process.start_time() == program.start_time && carries(process.cmd(), marker)
            })
        })
        .unwrap_or(false)
}

/// Ends this exact process if it is still running and still has `marker` among its
/// arguments, checked right before ending it. Returns whether it was asked to end.
pub fn kill_marked(program: &ProgramInfo, marker: &str) -> bool {
    let pid = Pid::from_u32(program.pid);
    let Some(system) = with_command_line(pid) else {
        return false;
    };
    match system.process(pid) {
        Some(process)
            if process.start_time() == program.start_time && carries(process.cmd(), marker) =>
        {
            process.kill()
        }
        _ => false,
    }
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

#[cfg(test)]
mod tests {
    use std::process::{Child, Command, Stdio};
    use std::time::Duration;

    use super::*;

    const MARKER: &str = "--started-by-timo-window";

    #[test]
    fn only_an_exact_argument_after_the_program_counts() {
        let line = |parts: &[&str]| parts.iter().map(OsString::from).collect::<Vec<_>>();
        assert!(carries(&line(&["timo-core", MARKER]), MARKER));
        assert!(!carries(&line(&[MARKER]), MARKER));
        assert!(!carries(
            &line(&["timo-core", "--started-by-timo-window-x"]),
            MARKER
        ));
        assert!(!carries(&line(&["timo-core"]), MARKER));
    }

    /// Not run by itself: `the_marker_is_read_from_a_running_process` starts this test binary
    /// running only this, with or without the marker among its arguments.
    #[test]
    #[ignore = "started by another test"]
    fn sleeping_child() {
        std::thread::sleep(Duration::from_secs(30));
    }

    fn start_child(extra: &[&str]) -> Child {
        // libtest takes the arguments after `--` as name filters; with `--exact` the marker
        // matches no test, so only `sleeping_child` runs.
        Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "procs::tests::sleeping_child", "--ignored", "--"])
            .args(extra)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap()
    }

    #[test]
    fn the_marker_is_read_from_a_running_process() {
        let mut marked = start_child(&[MARKER]);
        let mut plain = start_child(&[]);
        let marked_info = lookup(marked.id()).unwrap();
        let plain_info = lookup(plain.id()).unwrap();
        let reused_pid = ProgramInfo {
            start_time: marked_info.start_time + 1,
            ..marked_info.clone()
        };

        assert!(has_argument(&marked_info, MARKER));
        assert!(!has_argument(&plain_info, MARKER));
        assert!(!has_argument(&reused_pid, MARKER));

        assert!(!kill_marked(&plain_info, MARKER));
        assert!(!kill_marked(&reused_pid, MARKER));
        assert!(is_running(&plain_info));
        assert!(kill_marked(&marked_info, MARKER));
        marked.wait().unwrap();

        let _ = plain.kill();
        plain.wait().unwrap();
    }
}
