//! Programs under the terminal's shell: finding them, waiting for them, ending them.
//!
//! The core ends only its own shell and the processes under it (zm-baton AGENTS.md 6-3).
//! A process is identified by its pid and its start time as the OS records it (Windows: 100 ns
//! steps, macOS: microseconds), so a later process that reuses the pid is not taken for it.
//!
//! Ending a process:
//! - Windows: open the process by pid, check the start time on that open handle, and end it
//!   through the same handle. A process that gets the pid after the check cannot be reached.
//! - macOS: check the start time, then send the signal by pid. macOS has no handle to a
//!   process that is not a child, so a pid reused in the moment between the two would get the
//!   signal (hardening backlog H-126).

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

/// When the running process with this pid started, as the OS records it. None if no process
/// with this pid runs or its start time cannot be read.
pub fn start_time(pid: u32) -> Option<u64> {
    platform::start_time(pid)
}

fn info(pid: Pid, process: &sysinfo::Process) -> Option<ProgramInfo> {
    Some(ProgramInfo {
        pid: pid.as_u32(),
        name: process.name().to_string_lossy().into_owned(),
        start_time: start_time(pid.as_u32())?,
    })
}

/// Every process under `root`, not including `root`. None if the process list cannot be read
/// or `root` is not running any more: then nothing is known about what runs under it.
pub fn descendants(root: &ProgramInfo) -> Option<Vec<ProgramInfo>> {
    let system = processes(ProcessesToUpdate::All)?;
    let processes = system.processes();
    // A list that does not hold the root was not read, or the root has gone.
    processes.get(&Pid::from_u32(root.pid))?;
    if !is_running(root) {
        return None;
    }
    let mut children: HashMap<Pid, Vec<Pid>> = HashMap::new();
    for (pid, process) in processes {
        if let Some(parent) = process.parent() {
            children.entry(parent).or_default().push(*pid);
        }
    }
    let mut found = Vec::new();
    let mut queue = vec![(Pid::from_u32(root.pid), root.start_time)];
    while let Some((parent, parent_start)) = queue.pop() {
        for child in children.get(&parent).into_iter().flatten() {
            let Some(child_info) = processes.get(child).and_then(|p| info(*child, p)) else {
                continue;
            };
            // A pid is reused only after its process ended, so a process that started before
            // this parent is not its child but the child of an earlier process with its pid.
            if child_info.start_time < parent_start {
                continue;
            }
            queue.push((*child, child_info.start_time));
            found.push(child_info);
        }
    }
    Some(found)
}

/// The process with this pid, if one is running.
pub fn lookup(pid: u32) -> Option<ProgramInfo> {
    let pid = Pid::from_u32(pid);
    let system = processes(ProcessesToUpdate::Some(&[pid]))?;
    system.process(pid).and_then(|process| info(pid, process))
}

/// Whether this exact process (same pid, same start time) is still running.
pub fn is_running(program: &ProgramInfo) -> bool {
    start_time(program.pid) == Some(program.start_time)
}

/// Whether this exact process (same pid, same start time) has `marker` among its arguments.
/// False if its command line cannot be read.
pub fn has_argument(program: &ProgramInfo, marker: &str) -> bool {
    let pid = Pid::from_u32(program.pid);
    let carried = with_command_line(pid)
        .and_then(|system| system.process(pid).map(|p| carries(p.cmd(), marker)))
        .unwrap_or(false);
    // Read after the command line: a process that got the pid meanwhile has another start time.
    carried && is_running(program)
}

/// Ends this exact process if it is still running. Returns whether it was asked to end.
pub fn kill(program: &ProgramInfo) -> bool {
    platform::kill_exact(program)
}

#[cfg(windows)]
mod platform {
    use timo_ipc::ProgramInfo;
    use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, HANDLE, STILL_ACTIVE};
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        PROCESS_TERMINATE, TerminateProcess,
    };

    struct Process(HANDLE);

    impl Drop for Process {
        fn drop(&mut self) {
            // SAFETY: a handle from OpenProcess, closed once.
            unsafe { CloseHandle(self.0) };
        }
    }

    fn open(pid: u32, access: u32) -> Option<Process> {
        // SAFETY: plain call; a null result is checked.
        let handle = unsafe { OpenProcess(access, 0, pid) };
        (!handle.is_null()).then_some(Process(handle))
    }

    /// The start time of a process that has not ended, read through its handle.
    fn started(process: &Process) -> Option<u64> {
        let mut code = 0u32;
        // SAFETY: valid handle and out pointer.
        if unsafe { GetExitCodeProcess(process.0, &mut code) } == 0 || code != STILL_ACTIVE as u32 {
            return None;
        }
        let zero = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
        // SAFETY: valid handle and out pointers.
        let ok = unsafe {
            GetProcessTimes(process.0, &mut created, &mut exited, &mut kernel, &mut user)
        };
        (ok != 0)
            .then(|| (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime))
    }

    pub fn start_time(pid: u32) -> Option<u64> {
        started(&open(pid, PROCESS_QUERY_LIMITED_INFORMATION)?)
    }

    pub fn kill_exact(program: &ProgramInfo) -> bool {
        let Some(process) = open(
            program.pid,
            PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION,
        ) else {
            return false;
        };
        if started(&process) != Some(program.start_time) {
            return false;
        }
        // SAFETY: valid handle opened with PROCESS_TERMINATE; the process it names was checked.
        unsafe { TerminateProcess(process.0, 1) != 0 }
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use timo_ipc::ProgramInfo;

    /// `SZOMB` in the BSD process status: ended, waiting for its parent to collect it.
    const ZOMBIE: u32 = 5;

    pub fn start_time(pid: u32) -> Option<u64> {
        let pid = i32::try_from(pid).ok()?;
        // SAFETY: proc_bsdinfo is plain data; zero is a valid value.
        let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
        let size = i32::try_from(std::mem::size_of::<libc::proc_bsdinfo>()).ok()?;
        // SAFETY: the buffer is a proc_bsdinfo of the given size.
        let read = unsafe {
            libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, (&raw mut info).cast(), size)
        };
        if read != size || info.pbi_status == ZOMBIE {
            return None;
        }
        Some(info.pbi_start_tvsec * 1_000_000 + info.pbi_start_tvusec)
    }

    pub fn kill_exact(program: &ProgramInfo) -> bool {
        let Ok(pid) = i32::try_from(program.pid) else {
            return false;
        };
        if start_time(program.pid) != Some(program.start_time) {
            return false;
        }
        // SAFETY: plain call; the process was checked just before (see the module comment).
        unsafe { libc::kill(pid, libc::SIGKILL) == 0 }
    }
}

/// Other Unix systems are not targets of Timo yet. Start times there are in seconds.
#[cfg(all(unix, not(target_os = "macos")))]
mod platform {
    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};
    use timo_ipc::ProgramInfo;

    pub fn start_time(pid: u32) -> Option<u64> {
        let pid = Pid::from_u32(pid);
        let mut system = System::new().ok()?;
        system.refresh_processes_specifics(
            ProcessesToUpdate::Some(&[pid]),
            true,
            ProcessRefreshKind::nothing(),
        );
        system.process(pid).map(sysinfo::Process::start_time)
    }

    pub fn kill_exact(program: &ProgramInfo) -> bool {
        let Ok(pid) = i32::try_from(program.pid) else {
            return false;
        };
        if start_time(program.pid) != Some(program.start_time) {
            return false;
        }
        // SAFETY: plain call.
        unsafe { libc::kill(pid, libc::SIGKILL) == 0 }
    }
}

#[cfg(test)]
mod tests {
    use std::process::{Child, Command, Stdio};
    use std::time::Duration;

    use super::*;

    const MARKER: &str = "--started-by-timo-window=0123abcd";

    #[test]
    fn only_an_exact_argument_after_the_program_counts() {
        let line = |parts: &[&str]| parts.iter().map(OsString::from).collect::<Vec<_>>();
        assert!(carries(&line(&["timo-core", MARKER]), MARKER));
        assert!(!carries(&line(&[MARKER]), MARKER));
        assert!(!carries(
            &line(&["timo-core", "--started-by-timo-window=0123abcd0"]),
            MARKER
        ));
        assert!(!carries(&line(&["timo-core"]), MARKER));
    }

    /// Not run by itself: other tests start this test binary running only this, with or
    /// without the marker among its arguments.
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

        assert!(has_argument(&marked_info, MARKER));
        assert!(!has_argument(&plain_info, MARKER));

        let _ = marked.kill();
        let _ = plain.kill();
        marked.wait().unwrap();
        plain.wait().unwrap();
        assert!(!has_argument(&marked_info, MARKER), "an ended process");
    }

    #[test]
    fn a_process_is_ended_only_with_its_own_start_time() {
        let mut child = start_child(&[]);
        let info = lookup(child.id()).unwrap();
        // One tick later: the same pid, but the start time of another process.
        let later = ProgramInfo {
            start_time: info.start_time + 1,
            ..info.clone()
        };
        assert!(is_running(&info));
        assert!(!is_running(&later));
        assert!(!kill(&later), "a later start time is another process");
        assert!(is_running(&info), "and the real one keeps running");

        assert!(kill(&info));
        child.wait().unwrap();
        assert!(!is_running(&info));
        assert!(!kill(&info), "an ended process is not ended again");
    }

    #[test]
    fn the_tree_under_a_process_is_found_and_an_ended_root_is_unknown() {
        let mut child = start_child(&[]);
        let me = lookup(std::process::id()).unwrap();
        let under_me = descendants(&me).unwrap();
        assert!(
            under_me.iter().any(|p| p.pid == child.id()),
            "the child is under this test: {under_me:?}"
        );

        let child_info = lookup(child.id()).unwrap();
        let _ = child.kill();
        child.wait().unwrap();
        assert_eq!(descendants(&child_info), None);
    }
}
