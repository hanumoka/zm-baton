//! Programs under the terminal's shell: finding them, checking them, ending them.
//!
//! The core ends only its own shell and the processes under it (zm-baton AGENTS.md 6-3).
//! A process is identified by its pid and its start time as the OS records it (Windows: 100 ns
//! steps, macOS: microseconds), so a later process that reuses the pid is not taken for it.
//!
//! What is known about one process is read from the OS in one call (`read`): whether it
//! runs, its parent, its start time and its name, so the three always belong to the same
//! process. The process list (Windows: a Toolhelp snapshot of every process; macOS: the
//! kernel's list of each pid's children) only says which pids to read; a pid there may belong
//! to another process by the time it is read.
//!
//! A read gives one of three answers: running, ended, or unknown (the OS refused or failed).
//! Unknown is never taken for ended: a list with an unknown process under the shell is
//! unknown, and a program that cannot be checked is reported as such. So is a list the OS
//! did not give to its end (`children_from`).
//!
//! Ending a process by pid is done only on Windows, where the core opens the process, checks
//! its start time on that open handle and ends it through the same handle. macOS has no such
//! handle for a process that is not the core's own child, so there the core signals only its
//! own shell, which it has not collected: it hangs the terminal up, and the shell and the OS
//! hang up the programs in it (`terminal::session::end_session`). The window reports what is
//! left.
//!
//! On Windows the programs of a terminal are also found through its console (`Console`): a
//! program whose parent ended has no running process above it to be found under.

use std::collections::HashMap;
use std::ffi::OsString;

use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
use timo_ipc::ProgramInfo;

#[cfg(windows)]
mod hold;
#[cfg(windows)]
pub use hold::Hold;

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

/// A process under the root, and whether it is one of some agreed processes or under one
/// (see `walk`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub program: ProgramInfo,
    pub agreed: bool,
}

/// Every process under `root`, not including `root`. None if that cannot be known: the
/// processes cannot be listed, `root` is not running, or a process that may be under it
/// cannot be read.
pub fn descendants(root: &ProgramInfo) -> Option<Vec<ProgramInfo>> {
    walk(root, &[]).map(|found| found.into_iter().map(|f| f.program).collect())
}

/// Every process under `root`, each marked whether it is one of `agreed` (same pid and start
/// time) or under one of them. None as for `descendants`.
pub fn walk(root: &ProgramInfo, agreed: &[ProgramInfo]) -> Option<Vec<Found>> {
    if liveness(root) != Liveness::Running {
        return None;
    }
    tree(root, platform::children()?, read, agreed)
}

/// Windows: every process under the shell `root`, as `walk` lists them, and every other
/// process attached to the shell's console (`Console`). A program the shell started through
/// another that ended has a parent that no longer runs, so only the console says it is
/// there; it is agreed only if it is one of `agreed` itself. None if that cannot be known,
/// also if the console is not known (`console` is None).
#[cfg(windows)]
pub fn walk_in(
    root: &ProgramInfo,
    console: Option<&Console>,
    agreed: &[ProgramInfo],
) -> Option<Vec<Found>> {
    if liveness(root) != Liveness::Running {
        return None;
    }
    let found = tree(root, platform::children()?, read, agreed)?;
    with_members(found, root, console?.members()?, read, agreed)
}

/// Windows: what the shell `root` left after it ended, as `walk_in` lists it. While the core
/// keeps a handle on the shell (`Hold`), no other process gets its pid, so a process listed
/// under that pid that started after the shell was started by it.
#[cfg(windows)]
pub fn walk_ended_in(
    root: &ProgramInfo,
    console: Option<&Console>,
    agreed: &[ProgramInfo],
) -> Option<Vec<Found>> {
    let found = tree(root, platform::children()?, read, agreed)?;
    with_members(found, root, console?.members()?, read, agreed)
}

/// `found`, and each of `members` not in it and not `root`, read again: one that ended is
/// left out, one that cannot be read makes the answer unknown (None).
#[cfg_attr(not(windows), allow(dead_code))]
fn with_members(
    mut found: Vec<Found>,
    root: &ProgramInfo,
    members: Vec<u32>,
    read: impl Fn(u32) -> Read,
    agreed: &[ProgramInfo],
) -> Option<Vec<Found>> {
    for pid in members {
        if pid == root.pid || found.iter().any(|f| f.program.pid == pid) {
            continue;
        }
        match read(pid) {
            Read::Ended => {}
            Read::Unknown => return None,
            Read::Running(now) => {
                let program = ProgramInfo {
                    pid,
                    name: now.name,
                    start_time: now.start_time,
                };
                let agreed = agreed
                    .iter()
                    .any(|a| a.pid == pid && a.start_time == program.start_time);
                found.push(Found { program, agreed });
            }
        }
    }
    Some(found)
}

/// The processes whose parent is `parent` now, by the same rule as `tree`. None if that
/// cannot be known.
#[cfg(unix)]
pub fn children(parent: &ProgramInfo) -> Option<Vec<ProgramInfo>> {
    let mut listed = platform::children()?;
    let only_parent = move |pid| {
        if pid == parent.pid {
            listed(pid)
        } else {
            Some(Vec::new())
        }
    };
    let found = tree(parent, only_parent, read, &[])?;
    Some(found.into_iter().map(|f| f.program).collect())
}

/// The processes under `root`. `children` lists the pids the OS puts under a pid, or None if
/// it cannot say. Each is read again, and counts only if that read names the same parent and
/// a start no earlier than the parent's. A pid that went to another process meanwhile, or to
/// a process that a former owner of the parent's pid started, is left out.
fn tree(
    root: &ProgramInfo,
    mut children: impl FnMut(u32) -> Option<Vec<u32>>,
    read: impl Fn(u32) -> Read,
    agreed: &[ProgramInfo],
) -> Option<Vec<Found>> {
    let mut found: Vec<Found> = Vec::new();
    let mut queue = vec![(root.pid, root.start_time, false)];
    while let Some((parent, parent_start, parent_agreed)) = queue.pop() {
        for pid in children(parent)? {
            match read(pid) {
                Read::Ended => {}
                Read::Unknown => return None,
                Read::Running(now) => {
                    if now.parent != Some(parent) || now.start_time < parent_start {
                        continue;
                    }
                    if found.iter().any(|f| f.program.pid == pid) {
                        continue;
                    }
                    let program = ProgramInfo {
                        pid,
                        name: now.name,
                        start_time: now.start_time,
                    };
                    // The same process: same pid and start time (the name may read differently).
                    let agreed = parent_agreed
                        || agreed
                            .iter()
                            .any(|a| a.pid == pid && a.start_time == program.start_time);
                    queue.push((pid, program.start_time, agreed));
                    found.push(Found { program, agreed });
                }
            }
        }
    }
    Some(found)
}

/// One entry of a list of every process, read one at a time.
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Debug, Clone, Copy)]
enum Listed {
    Process {
        pid: u32,
        parent: u32,
    },
    /// The OS said the list has no more entries.
    End,
    /// The OS failed to give the next entry.
    Failed,
}

/// The children of each pid, from a list of every process read one entry at a time. None if
/// the list did not end where the OS says it ends (a list cut short by a failure leaves out
/// what came after), or if it does not have this process: this process runs, so a list
/// without it was not read.
#[cfg_attr(not(windows), allow(dead_code))]
fn children_from(mut next: impl FnMut() -> Listed) -> Option<HashMap<u32, Vec<u32>>> {
    let me = std::process::id();
    let mut has_me = false;
    let mut listed: HashMap<u32, Vec<u32>> = HashMap::new();
    loop {
        match next() {
            Listed::Process { pid, parent } => {
                has_me |= pid == me;
                listed.entry(parent).or_default().push(pid);
            }
            Listed::End => break,
            Listed::Failed => return None,
        }
    }
    has_me.then_some(listed)
}

/// The children of each pid, from one list of every process (sysinfo). None if the list
/// could not be read: sysinfo then leaves it empty, and an empty list would say that nothing
/// runs. At least this process runs, so a list without it was not read. (Not on Windows,
/// where sysinfo cannot tell a list cut short from a whole one, nor on macOS.)
#[cfg(all(unix, not(target_os = "macos")))]
fn listed_children() -> Option<impl FnMut(u32) -> Option<Vec<u32>>> {
    let mut system = System::new().ok()?;
    let updated = system.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing(),
    );
    if updated == 0
        || !system
            .processes()
            .contains_key(&Pid::from_u32(std::process::id()))
    {
        return None;
    }
    let mut listed: HashMap<u32, Vec<u32>> = HashMap::new();
    for (pid, process) in system.processes() {
        if let Some(parent) = process.parent() {
            listed
                .entry(parent.as_u32())
                .or_default()
                .push(pid.as_u32());
        }
    }
    Some(move |parent| Some(listed.remove(&parent).unwrap_or_default()))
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
pub use platform::Console;

#[cfg(windows)]
mod platform {
    use std::ffi::c_void;

    use timo_ipc::ProgramInfo;
    use windows_sys::Wdk::System::Threading::{
        NtQueryInformationProcess, ProcessBasicInformation, ProcessOwnerInformation,
    };
    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_INVALID_PARAMETER, ERROR_NO_MORE_FILES, FILETIME, GetLastError, HANDLE,
        INVALID_HANDLE_VALUE, WAIT_OBJECT_0,
    };
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::Threading::{
        GetProcessTimes, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
        PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, QueryFullProcessImageNameW, TerminateProcess,
        WaitForSingleObject,
    };

    use super::{Listed, Read, Snapshot};

    pub fn children() -> Option<impl FnMut(u32) -> Option<Vec<u32>>> {
        let mut listed = super::children_from(every_process()?)?;
        Some(move |parent| Some(listed.remove(&parent).unwrap_or_default()))
    }

    /// A Toolhelp snapshot of every process.
    struct List(HANDLE);

    impl List {
        fn handle(&self) -> HANDLE {
            self.0
        }
    }

    impl Drop for List {
        fn drop(&mut self) {
            // SAFETY: a handle from CreateToolhelp32Snapshot, closed once.
            unsafe { CloseHandle(self.0) };
        }
    }

    /// Reads every process from one Toolhelp snapshot, an entry per call. The list ends only
    /// where the OS says it has no more entries (ERROR_NO_MORE_FILES); any other failure,
    /// also at the first entry, is a failure (Microsoft's Process32NextW documentation).
    fn every_process() -> Option<impl FnMut() -> Listed> {
        // SAFETY: plain call; the result is checked.
        let list = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        if list == INVALID_HANDLE_VALUE || list.is_null() {
            return None;
        }
        let list = List(list);
        let mut first = true;
        Some(move || {
            let mut entry = PROCESSENTRY32W {
                dwSize: size_of::<PROCESSENTRY32W>() as u32,
                ..Default::default()
            };
            // The closure owns `list` (a method call takes all of it, not only its field), so
            // the snapshot stays open while entries are read.
            let handle = list.handle();
            // SAFETY: a valid snapshot handle and an entry whose size is set.
            let read = unsafe {
                if first {
                    Process32FirstW(handle, &mut entry)
                } else {
                    Process32NextW(handle, &mut entry)
                }
            };
            first = false;
            if read != 0 {
                Listed::Process {
                    pid: entry.th32ProcessID,
                    parent: entry.th32ParentProcessID,
                }
            // SAFETY: plain call, right after the failed one.
            } else if unsafe { GetLastError() } == ERROR_NO_MORE_FILES {
                Listed::End
            } else {
                Listed::Failed
            }
        })
    }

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

    /// How long a read that failed waits to see whether the process was ending.
    const ENDING_WAIT_MS: u32 = 200;

    /// After a read through the handle failed: Ended if the handle says the process has
    /// ended within a short wait (a process that is ending fails some reads before its
    /// handle is signalled), otherwise Unknown. Only the OS's answer makes it Ended.
    fn failed(process: &Process) -> Read {
        // SAFETY: valid handle opened with SYNCHRONIZE.
        if unsafe { WaitForSingleObject(process.0, ENDING_WAIT_MS) } == WAIT_OBJECT_0 {
            Read::Ended
        } else {
            Read::Unknown
        }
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
            return failed(process);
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
            return failed(process);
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
            return failed(process);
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

    /// The console host (conhost) of one terminal's console, kept open so its pid is no
    /// other process's while this is kept.
    pub struct Console {
        _host: Process,
        pid: u32,
    }

    impl Console {
        /// The console that the process behind `shell` (a handle with query access) is
        /// attached to, if its host is one this process started: the host of a pseudoconsole
        /// is started by the process that made it (`CreatePseudoConsole`). None if Windows
        /// does not say, or the shell is not attached to such a console yet: until it is,
        /// Windows names the process that started it.
        pub fn of(shell: HANDLE) -> Option<Self> {
            let me = std::process::id();
            let pid = console_host(shell).filter(|&pid| pid != 0 && pid != me)?;
            let host = open(pid, PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE).ok()?;
            let Read::Running(read) = snapshot(&host) else {
                return None;
            };
            // Asked again with the host open: the pid opened is the host's, not another's.
            (read.parent == Some(me) && console_host(shell) == Some(pid))
                .then_some(Self { _host: host, pid })
        }

        /// The pids of the processes attached to this console now, from one list of every
        /// process: each that runs is asked which console host it is attached to. None if the
        /// list was not read to its end, or a process that runs cannot be asked. A process
        /// this user cannot open at all (another user's, or one Windows protects) is not
        /// asked: a program this terminal started is this user's, and this user can open it.
        pub fn members(&self) -> Option<Vec<u32>> {
            let me = std::process::id();
            let mut next = every_process()?;
            let mut has_me = false;
            let mut members = Vec::new();
            loop {
                match next() {
                    Listed::Process { pid, .. } => {
                        has_me |= pid == me;
                        if pid == 0 || pid == me || pid == self.pid {
                            continue;
                        }
                        let access = PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE;
                        let Ok(process) = open(pid, access) else {
                            continue;
                        };
                        match console_host(process.0) {
                            Some(host) if host == self.pid => members.push(pid),
                            Some(_) => {}
                            None if matches!(failed(&process), Read::Ended) => {}
                            None => return None,
                        }
                    }
                    Listed::End => break,
                    Listed::Failed => return None,
                }
            }
            has_me.then_some(members)
        }
    }

    /// The pid of the console host the process is attached to, 0 if none; None if Windows
    /// does not say. Information class 49 is `ProcessOwnerInformation` in windows-sys and
    /// `ProcessConsoleHostProcess` in the NT headers others publish (phnt): a pointer-sized
    /// value whose two low bits are flags.
    fn console_host(process: HANDLE) -> Option<u32> {
        let mut host: usize = 0;
        // SAFETY: valid handle, and a buffer of the size this information class fills.
        let status = unsafe {
            NtQueryInformationProcess(
                process,
                ProcessOwnerInformation,
                (&raw mut host).cast(),
                std::mem::size_of::<usize>() as u32,
                std::ptr::null_mut(),
            )
        };
        if status < 0 {
            return None;
        }
        u32::try_from(host & !3).ok()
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

    /// `PROC_PPID_ONLY` in libproc.h: list the processes whose parent is the given pid.
    const PROC_PPID_ONLY: u32 = 6;

    /// The kernel lists the children of each pid when asked (`proc_listpids`), so a pid the
    /// process list could not read is never taken for one without a parent.
    pub fn children() -> Option<impl FnMut(u32) -> Option<Vec<u32>>> {
        Some(child_pids)
    }

    /// The pids whose parent is `parent`. None if the kernel did not say.
    fn child_pids(parent: u32) -> Option<Vec<u32>> {
        let width = std::mem::size_of::<libc::pid_t>();
        let mut capacity = 64usize;
        loop {
            let mut pids: Vec<libc::pid_t> = vec![0; capacity];
            let size = libc::c_int::try_from(capacity * width).ok()?;
            // SAFETY: this thread's errno, cleared to tell an error from a list of none.
            unsafe { *libc::__error() = 0 };
            // SAFETY: the buffer holds `size` bytes.
            let bytes = unsafe {
                libc::proc_listpids(PROC_PPID_ONLY, parent, pids.as_mut_ptr().cast(), size)
            };
            if bytes < 0 {
                return None;
            }
            if bytes == 0 {
                let error = std::io::Error::last_os_error().raw_os_error();
                return (error == Some(0)).then(Vec::new);
            }
            if bytes >= size {
                // The list may not have fit; it is read again with more room.
                if capacity >= 1 << 16 {
                    return None;
                }
                capacity *= 4;
                continue;
            }
            let count = usize::try_from(bytes).ok()? / width;
            return Some(
                pids[..count]
                    .iter()
                    .filter_map(|&pid| u32::try_from(pid).ok())
                    .filter(|&pid| pid != 0)
                    .collect(),
            );
        }
    }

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

    pub fn children() -> Option<impl FnMut(u32) -> Option<Vec<u32>>> {
        super::listed_children()
    }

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
mod tests;
