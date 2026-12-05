//! Programs under the terminal's shell: finding them, checking them, ending them.
//!
//! The core ends only its own shell and the processes under it (zm-baton AGENTS.md 6-3).
//! A process is identified by its pid and its start time as the OS records it (Windows: 100 ns
//! steps, macOS: microseconds), so a later process that reuses the pid is not taken for it.
//!
//! What is known about one process is read from the OS in one call (`read`): whether it
//! runs, its parent, its start time and its name, so the three always belong to the same
//! process. The process list (`sysinfo`) only says which pids to read; a pid there may belong
//! to another process by the time it is read.
//!
//! A read gives one of three answers: running, ended, or unknown (the OS refused or failed).
//! Unknown is never taken for ended: a list with an unknown process under the shell is
//! unknown, and a program that cannot be checked is reported as such.
//!
//! Ending a process by pid is done only on Windows, where the core opens the process, checks
//! its start time on that open handle and ends it through the same handle. macOS has no such
//! handle for a process that is not the core's own child, so there the core ends only its
//! own shell (`terminal`) and reports what else is left.

use std::collections::HashMap;
use std::ffi::OsString;

use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
use timo_ipc::ProgramInfo;

/// One process as the OS describes it at one moment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    pub parent: Option<u32>,
    pub start_time: u64,
    pub name: String,
}

/// What the OS says about a pid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Read {
    Running(Snapshot),
    /// No process has this pid, or its process has ended.
    Ended,
    /// The OS did not say.
    Unknown,
}

/// Whether one recorded process still runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Liveness {
    Running,
    /// Ended, or its pid now belongs to a later process.
    Ended,
    Unknown,
}

/// Reads one process from the OS.
pub fn read(pid: u32) -> Read {
    platform::read(pid)
}

/// The process with this pid, if one is running.
pub fn lookup(pid: u32) -> Option<ProgramInfo> {
    match read(pid) {
        Read::Running(now) => Some(ProgramInfo {
            pid,
            name: now.name,
            start_time: now.start_time,
        }),
        Read::Ended | Read::Unknown => None,
    }
}

/// Whether this exact process (same pid, same start time) still runs.
pub fn liveness(program: &ProgramInfo) -> Liveness {
    match read(program.pid) {
        Read::Running(now) if now.start_time == program.start_time => Liveness::Running,
        Read::Running(_) | Read::Ended => Liveness::Ended,
        Read::Unknown => Liveness::Unknown,
    }
}

/// Every process under `root`, not including `root`. None if that cannot be known: the
/// process list cannot be read, `root` is not running, or a process that may be under it
/// cannot be read.
pub fn descendants(root: &ProgramInfo) -> Option<Vec<ProgramInfo>> {
    if liveness(root) != Liveness::Running {
        return None;
    }
    let system = processes_with(ProcessesToUpdate::All, ProcessRefreshKind::nothing())?;
    let mut listed: HashMap<u32, Vec<u32>> = HashMap::new();
    for (pid, process) in system.processes() {
        if let Some(parent) = process.parent() {
            listed
                .entry(parent.as_u32())
                .or_default()
                .push(pid.as_u32());
        }
    }
    tree(root, &listed, read)
}

/// The processes under `root`. `listed` says which pids the process list put under which
/// parent; each is read again, and counts only if that read names the same parent and a
/// start no earlier than the parent's. A pid that went to another process meanwhile, or to a
/// process that a former owner of the parent's pid started, is left out.
fn tree(
    root: &ProgramInfo,
    listed: &HashMap<u32, Vec<u32>>,
    read: impl Fn(u32) -> Read,
) -> Option<Vec<ProgramInfo>> {
    let mut found = Vec::new();
    let mut queue = vec![(root.pid, root.start_time)];
    while let Some((parent, parent_start)) = queue.pop() {
        for &pid in listed.get(&parent).into_iter().flatten() {
            match read(pid) {
                Read::Ended => {}
                Read::Unknown => return None,
                Read::Running(now) => {
                    if now.parent != Some(parent) || now.start_time < parent_start {
                        continue;
                    }
                    if found.iter().any(|p: &ProgramInfo| p.pid == pid) {
                        continue;
                    }
                    queue.push((pid, now.start_time));
                    found.push(ProgramInfo {
                        pid,
                        name: now.name,
                        start_time: now.start_time,
                    });
                }
            }
        }
    }
    Some(found)
}

fn processes_with(which: ProcessesToUpdate<'_>, kind: ProcessRefreshKind) -> Option<System> {
    let mut system = System::new().ok()?;
    system.refresh_processes_specifics(which, true, kind);
    Some(system)
}

/// Whether `marker` is one of the arguments after the program path, exactly.
fn carries(command_line: &[OsString], marker: &str) -> bool {
    command_line
        .iter()
        .skip(1)
        .any(|argument| argument == marker)
}

/// Whether the process that has this pid now has `marker` among its arguments. False if
/// its command line cannot be read.
pub fn command_line_has(pid: u32, marker: &str) -> bool {
    let pid = Pid::from_u32(pid);
    let kind = ProcessRefreshKind::nothing().with_cmd(UpdateKind::Always);
    processes_with(ProcessesToUpdate::Some(&[pid]), kind)
        .and_then(|system| system.process(pid).map(|p| carries(p.cmd(), marker)))
        .unwrap_or(false)
}

/// Whether this exact process (same pid, same start time) has `marker` among its arguments.
pub fn has_argument(program: &ProgramInfo, marker: &str) -> bool {
    // Checked after the command line: a process that got the pid meanwhile has another start.
    command_line_has(program.pid, marker) && liveness(program) == Liveness::Running
}

/// Ends this exact process if it still runs, through the handle its start time was checked
/// on. Returns whether it was asked to end.
#[cfg(windows)]
pub fn kill(program: &ProgramInfo) -> bool {
    platform::kill_exact(program)
}

#[cfg(windows)]
mod platform {
    use std::ffi::c_void;

    use timo_ipc::ProgramInfo;
    use windows_sys::Wdk::System::Threading::{NtQueryInformationProcess, ProcessBasicInformation};
    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_INVALID_PARAMETER, FILETIME, GetLastError, HANDLE, WAIT_OBJECT_0,
    };
    use windows_sys::Win32::System::Threading::{
        GetProcessTimes, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
        PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, QueryFullProcessImageNameW, TerminateProcess,
        WaitForSingleObject,
    };

    use super::{Read, Snapshot};

    /// `PROCESS_BASIC_INFORMATION` (winternl.h).
    #[repr(C)]
    struct BasicInformation {
        exit_status: i32,
        peb: *mut c_void,
        affinity_mask: usize,
        base_priority: i32,
        unique_process_id: usize,
        parent: usize,
    }

    struct Process(HANDLE);

    impl Drop for Process {
        fn drop(&mut self) {
            // SAFETY: a handle from OpenProcess, closed once.
            unsafe { CloseHandle(self.0) };
        }
    }

    /// Opens the process; on failure says whether no process has this pid.
    fn open(pid: u32, access: u32) -> Result<Process, Read> {
        // SAFETY: plain call; a null result is checked.
        let handle = unsafe { OpenProcess(access, 0, pid) };
        if !handle.is_null() {
            return Ok(Process(handle));
        }
        // SAFETY: plain call right after the failing one.
        Err(if unsafe { GetLastError() } == ERROR_INVALID_PARAMETER {
            Read::Ended
        } else {
            Read::Unknown
        })
    }

    /// Everything read through one handle, so it all belongs to the process it names.
    fn snapshot(process: &Process) -> Read {
        // SAFETY: valid handle opened with SYNCHRONIZE.
        if unsafe { WaitForSingleObject(process.0, 0) } == WAIT_OBJECT_0 {
            return Read::Ended;
        }
        let zero = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
        // SAFETY: valid handle and out pointers.
        if unsafe { GetProcessTimes(process.0, &mut created, &mut exited, &mut kernel, &mut user) }
            == 0
        {
            return Read::Unknown;
        }
        let start_time =
            (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime);

        // SAFETY: zero is a valid value of this plain struct.
        let mut basic: BasicInformation = unsafe { std::mem::zeroed() };
        let mut returned = 0u32;
        // SAFETY: valid handle, and a buffer of the size given for this information class.
        let status = unsafe {
            NtQueryInformationProcess(
                process.0,
                ProcessBasicInformation,
                (&raw mut basic).cast(),
                std::mem::size_of::<BasicInformation>() as u32,
                &mut returned,
            )
        };
        if status < 0 {
            return Read::Unknown;
        }
        let parent = u32::try_from(basic.parent).ok();

        let mut path = [0u16; 1024];
        let mut length = path.len() as u32;
        // SAFETY: valid handle; the buffer holds `length` UTF-16 units.
        let named = unsafe {
            QueryFullProcessImageNameW(
                process.0,
                PROCESS_NAME_WIN32,
                path.as_mut_ptr(),
                &mut length,
            )
        };
        if named == 0 {
            return Read::Unknown;
        }
        let path = String::from_utf16_lossy(&path[..length as usize]);
        let name = path.rsplit('\\').next().unwrap_or(&path).to_string();
        Read::Running(Snapshot {
            parent,
            start_time,
            name,
        })
    }

    pub fn read(pid: u32) -> Read {
        match open(pid, PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE) {
            Ok(process) => snapshot(&process),
            Err(answer) => answer,
        }
    }

    pub fn kill_exact(program: &ProgramInfo) -> bool {
        let access = PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE;
        let Ok(process) = open(program.pid, access) else {
            return false;
        };
        match snapshot(&process) {
            Read::Running(now) if now.start_time == program.start_time => {}
            _ => return false,
        }
        // SAFETY: valid handle opened with PROCESS_TERMINATE; the process it names was checked.
        unsafe { TerminateProcess(process.0, 1) != 0 }
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use super::{Read, Snapshot};

    /// `SZOMB` in the BSD process status: ended, waiting for its parent to collect it.
    const ZOMBIE: u32 = 5;

    fn text(chars: &[libc::c_char]) -> String {
        let bytes: Vec<u8> = chars
            .iter()
            .take_while(|c| **c != 0)
            .map(|c| *c as u8)
            .collect();
        String::from_utf8_lossy(&bytes).into_owned()
    }

    pub fn read(pid: u32) -> Read {
        let Ok(pid) = i32::try_from(pid) else {
            return Read::Ended;
        };
        // SAFETY: proc_bsdinfo is plain data; zero is a valid value.
        let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
        let size = std::mem::size_of::<libc::proc_bsdinfo>() as i32;
        // SAFETY: the buffer is a proc_bsdinfo of the given size.
        let read = unsafe {
            libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, (&raw mut info).cast(), size)
        };
        if read != size {
            let error = std::io::Error::last_os_error().raw_os_error();
            return if read <= 0 && error == Some(libc::ESRCH) {
                Read::Ended
            } else {
                Read::Unknown
            };
        }
        if info.pbi_status == ZOMBIE {
            return Read::Ended;
        }
        let name = match text(&info.pbi_name) {
            name if name.is_empty() => text(&info.pbi_comm),
            name => name,
        };
        Read::Running(Snapshot {
            parent: Some(info.pbi_ppid),
            start_time: info.pbi_start_tvsec * 1_000_000 + info.pbi_start_tvusec,
            name,
        })
    }
}

/// Other Unix systems are not targets of Timo yet: `/proc/<pid>/stat`, start in clock ticks.
#[cfg(all(unix, not(target_os = "macos")))]
mod platform {
    use super::{Read, Snapshot};

    pub fn read(pid: u32) -> Read {
        let stat = match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
            Ok(stat) => stat,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Read::Ended,
            Err(_) => return Read::Unknown,
        };
        // pid (name) state ppid ... with the start time as field 22.
        let (Some(open), Some(close)) = (stat.find('('), stat.rfind(')')) else {
            return Read::Unknown;
        };
        let name = stat[open + 1..close].to_string();
        let fields: Vec<&str> = stat[close + 1..].split_whitespace().collect();
        if fields.first() == Some(&"Z") {
            return Read::Ended;
        }
        match (fields.get(1), fields.get(19)) {
            (Some(parent), Some(start)) => match (parent.parse(), start.parse()) {
                (Ok(parent), Ok(start_time)) => Read::Running(Snapshot {
                    parent: Some(parent),
                    start_time,
                    name,
                }),
                _ => Read::Unknown,
            },
            _ => Read::Unknown,
        }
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

    fn program(pid: u32, start_time: u64) -> ProgramInfo {
        ProgramInfo {
            pid,
            name: format!("p{pid}"),
            start_time,
        }
    }

    fn running(parent: u32, start_time: u64) -> Read {
        Read::Running(Snapshot {
            parent: Some(parent),
            start_time,
            name: String::new(),
        })
    }

    #[test]
    fn a_pid_that_went_to_another_process_is_not_taken_as_a_child() {
        let root = program(10, 100);
        // The list put 11, 12 and 13 under 10; 14 under 11.
        let listed = HashMap::from([(10, vec![11, 12, 13]), (11, vec![14])]);
        let table = |pid| match pid {
            // Still the child the list saw.
            11 => running(10, 150),
            // Its pid went to a process another parent started after the list was read.
            12 => running(99, 160),
            // A child of an earlier process with the parent's pid.
            13 => running(10, 50),
            // Under 11.
            14 => running(11, 170),
            _ => Read::Ended,
        };
        let found: Vec<u32> = tree(&root, &listed, table)
            .unwrap()
            .iter()
            .map(|p| p.pid)
            .collect();
        assert_eq!(found, vec![11, 14]);
    }

    #[test]
    fn a_child_that_cannot_be_read_makes_the_tree_unknown() {
        let root = program(10, 100);
        let listed = HashMap::from([(10, vec![11, 12])]);
        let table = |pid| match pid {
            11 => Read::Ended,
            _ => Read::Unknown,
        };
        assert_eq!(tree(&root, &listed, table), None);
        let table = |pid| match pid {
            11 => Read::Ended,
            _ => running(10, 120),
        };
        assert_eq!(tree(&root, &listed, table).unwrap().len(), 1);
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
    fn a_running_child_is_read_with_its_parent_and_an_ended_one_as_ended() {
        let mut child = start_child(&[]);
        match read(child.id()) {
            Read::Running(now) => assert_eq!(now.parent, Some(std::process::id())),
            other => panic!("expected the child running, got {other:?}"),
        }
        let info = lookup(child.id()).unwrap();
        let _ = child.kill();
        child.wait().unwrap();
        assert_eq!(liveness(&info), Liveness::Ended);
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

    #[cfg(windows)]
    #[test]
    fn a_process_is_ended_only_with_its_own_start_time() {
        let mut child = start_child(&[]);
        let info = lookup(child.id()).unwrap();
        // One tick later: the same pid, but the start time of another process.
        let later = ProgramInfo {
            start_time: info.start_time + 1,
            ..info.clone()
        };
        assert_eq!(liveness(&info), Liveness::Running);
        assert_eq!(liveness(&later), Liveness::Ended);
        assert!(!kill(&later), "a later start time is another process");
        assert_eq!(
            liveness(&info),
            Liveness::Running,
            "the real one keeps running"
        );

        assert!(kill(&info));
        child.wait().unwrap();
        assert_eq!(liveness(&info), Liveness::Ended);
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
