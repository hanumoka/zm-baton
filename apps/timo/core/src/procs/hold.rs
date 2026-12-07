//! A handle the core keeps on its shell's process, to wait on it, find its console and end it,
//! and the other processes of a terminal's job held still a moment (`stop_others`).
//!
//! While a handle on a process is open, Windows gives its pid to no other process, also after
//! the process ended.

use std::collections::HashSet;
use std::io;
use std::os::windows::io::RawHandle;
use std::sync::OnceLock;
use std::time::Duration;

use windows_sys::Win32::Foundation::{
    CloseHandle, DUPLICATE_SAME_ACCESS, DuplicateHandle, ERROR_INVALID_PARAMETER, HANDLE,
    WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::System::JobObjects::IsProcessInJob;
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetExitCodeProcess, GetProcessId, INFINITE, OpenProcess,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SUSPEND_RESUME, TerminateProcess,
    WaitForSingleObject,
};

/// What `Hold::suspend` did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Suspended {
    /// Every thread of the process is stopped until `Hold::resume`.
    Yes,
    /// Windows says the process ended or is ending: nothing was stopped.
    Ending,
    /// Windows refused, with this status: nothing was stopped.
    No(i32),
}

/// What Windows answers to stopping a process that ended or is ending.
const STATUS_PROCESS_IS_TERMINATING: i32 = 0xC000_010A_u32 as i32;

// Not in windows-sys; ntdll exports them on every Windows Timo runs on (DEC-0301 3).
#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtSuspendProcess(process: HANDLE) -> i32;
    fn NtResumeProcess(process: HANDLE) -> i32;
}

/// Stops every thread of the process behind `handle`, which has PROCESS_SUSPEND_RESUME.
fn suspend(handle: HANDLE) -> Suspended {
    // SAFETY: a valid process handle; without that access Windows refuses, and says so.
    match unsafe { NtSuspendProcess(handle) } {
        status if status >= 0 => Suspended::Yes,
        STATUS_PROCESS_IS_TERMINATING => Suspended::Ending,
        status => Suspended::No(status),
    }
}

/// Lets the threads `suspend` stopped go on. Ok also if the process ended or is ending
/// (`STATUS_PROCESS_IS_TERMINATING`): nothing of it stays stopped, and a shell another process
/// ended while it was held was told as one that could not go on (round 25 of the PR #64
/// review, finding 274). Err with Windows' status if it refused three times: then the process
/// stays stopped.
fn resume(handle: HANDLE) -> Result<(), i32> {
    let mut status = 0;
    for _ in 0..3 {
        // SAFETY: as in `suspend`.
        status = unsafe { NtResumeProcess(handle) };
        if status >= 0 || status == STATUS_PROCESS_IS_TERMINATING {
            return Ok(());
        }
    }
    Err(status)
}

/// A handle of the core's own on one process, and the console it is attached to once that
/// was found (`console`).
pub struct Hold {
    handle: HANDLE,
    console: OnceLock<super::Console>,
}

// SAFETY: a process handle may be used and closed from any thread.
unsafe impl Send for Hold {}
// SAFETY: as above; the calls made through it do not change the handle.
unsafe impl Sync for Hold {}

impl Drop for Hold {
    fn drop(&mut self) {
        // SAFETY: a handle from DuplicateHandle, closed once.
        unsafe { CloseHandle(self.handle) };
    }
}

impl Hold {
    /// A handle of its own on the process that `handle` names, with the same access.
    pub fn of(handle: RawHandle) -> io::Result<Self> {
        let mut own: HANDLE = std::ptr::null_mut();
        // SAFETY: `handle` is a valid process handle of this process; `own` receives the copy.
        let copied = unsafe {
            DuplicateHandle(
                GetCurrentProcess(),
                handle.cast(),
                GetCurrentProcess(),
                &mut own,
                0,
                0,
                DUPLICATE_SAME_ACCESS,
            )
        };
        if copied == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self {
            handle: own,
            console: OnceLock::new(),
        })
    }

    /// A process handle that this takes over and closes (tests).
    #[cfg(test)]
    pub(crate) fn from_owned(handle: HANDLE) -> Self {
        Self {
            handle,
            console: OnceLock::new(),
        }
    }

    /// The pseudoconsole the process is attached to (`super::Console::of`), found the first
    /// time it is asked for once the process is attached, and kept from then on. None until
    /// then: a shell attaches to its console only after it started, and once it ended Windows
    /// may no longer say.
    pub fn console(&self) -> Option<&super::Console> {
        if let Some(console) = self.console.get() {
            return Some(console);
        }
        let found = super::Console::of(self.handle)?;
        Some(self.console.get_or_init(|| found))
    }

    pub fn pid(&self) -> u32 {
        // SAFETY: a valid process handle.
        unsafe { GetProcessId(self.handle) }
    }

    /// Waits until the process ended. Ok with its exit code once Windows said the wait itself
    /// succeeded, None if it then gives no code; a code of 259 is then the code the process
    /// ended with. Err if the wait failed: whether the process ended is then not known.
    pub fn wait(&self) -> io::Result<Option<u32>> {
        // SAFETY: a valid process handle.
        let waited = unsafe { WaitForSingleObject(self.handle, INFINITE) };
        if waited != WAIT_OBJECT_0 {
            let e = io::Error::last_os_error();
            return Err(io::Error::other(format!(
                "the wait for the shell returned {waited:#x} ({e})"
            )));
        }
        let mut code = 0u32;
        // SAFETY: a valid process handle and an out pointer.
        if unsafe { GetExitCodeProcess(self.handle, &mut code) } == 0 {
            return Ok(None);
        }
        Ok(Some(code))
    }

    /// Waits up to `time` for the process to end: true if it ended. Err if the wait failed.
    pub fn wait_for(&self, time: Duration) -> io::Result<bool> {
        let ms = u32::try_from(time.as_millis()).unwrap_or(u32::MAX - 1);
        // SAFETY: a valid process handle.
        match unsafe { WaitForSingleObject(self.handle, ms) } {
            WAIT_OBJECT_0 => Ok(true),
            WAIT_TIMEOUT => Ok(false),
            waited => {
                let e = io::Error::last_os_error();
                Err(io::Error::other(format!(
                    "the wait for the shell returned {waited:#x} ({e})"
                )))
            }
        }
    }

    /// Stops every thread of the process until `resume`, so that it cannot end meanwhile: a
    /// process ends only by a thread of its own, or by another process that ends it.
    /// `Ending` if Windows says it ended or is ending (`STATUS_PROCESS_IS_TERMINATING`); then
    /// nothing was stopped. The handle CreateProcess gave the shell has the access it takes
    /// (PROCESS_SUSPEND_RESUME).
    pub fn suspend(&self) -> Suspended {
        suspend(self.handle)
    }

    /// Lets the threads `suspend` stopped go on, also Ok once the process ended. Err with
    /// Windows' status if it refused: then they stay stopped.
    pub fn resume(&self) -> Result<(), i32> {
        resume(self.handle)
    }

    /// Ends the process through this handle.
    pub fn terminate(&self) {
        // SAFETY: a valid process handle with the access CreateProcess gave the shell's
        // handle, which includes PROCESS_TERMINATE. A process that ended already is left so.
        unsafe { TerminateProcess(self.handle, 1) };
    }
}

/// How many times `stop_others` reads the job's list again, for processes that a process in
/// the job started before it was stopped itself.
const LIST_READINGS: usize = 8;

/// The processes of a terminal's job that `stop_others` stopped, and what it could not stop.
/// Dropping this lets them go on.
#[derive(Default)]
pub struct Stopped {
    processes: Vec<(u32, HANDLE)>,
    refused: Vec<String>,
}

impl Stopped {
    /// What could not be stopped, and why, as told to the user.
    pub fn refused(&self) -> &[String] {
        &self.refused
    }

    /// Lets every process stopped go on. Those Windows did not let go on, and why, as told to
    /// the user: they stay stopped until the terminal ends (「종료」), or another program ends
    /// them. One that ended meanwhile is not among them.
    pub fn go_on(&mut self) -> Vec<String> {
        let mut stuck = Vec::new();
        for (pid, handle) in self.processes.drain(..) {
            if let Err(status) = resume(handle) {
                stuck.push(format!(
                    "process {pid} could not be let go on (status {status:#010x}) and stays \
                     stopped until the terminal ends"
                ));
            }
            // SAFETY: a handle from OpenProcess, closed once.
            unsafe { CloseHandle(handle) };
        }
        stuck
    }

    /// Stops the process `pid`, if Windows says it is in `job`.
    fn stop(&mut self, job: &super::Job, pid: u32) {
        let access = PROCESS_SUSPEND_RESUME | PROCESS_QUERY_LIMITED_INFORMATION;
        // SAFETY: plain call; a null result is checked.
        let handle = unsafe { OpenProcess(access, 0, pid) };
        if handle.is_null() {
            let e = io::Error::last_os_error();
            // Unless no process has the pid any more: then it ended.
            if e.raw_os_error() != Some(ERROR_INVALID_PARAMETER as i32) {
                self.refused.push(format!(
                    "process {pid} could not be opened to stop it ({e})"
                ));
            }
            return;
        }
        let mut inside = 0;
        // SAFETY: valid process and job handles, and an out pointer.
        let asked = unsafe { IsProcessInJob(handle, job.handle(), &mut inside) };
        let kept = if asked == 0 {
            let e = io::Error::last_os_error();
            self.refused.push(format!(
                "whether process {pid} is in the terminal could not be found out ({e})"
            ));
            false
        } else if inside == 0 {
            // The pid went to a process outside the terminal: left alone (DEC-0300).
            false
        } else {
            match suspend(handle) {
                Suspended::Yes => {
                    self.processes.push((pid, handle));
                    true
                }
                Suspended::Ending => false,
                Suspended::No(status) => {
                    self.refused.push(format!(
                        "process {pid} could not be stopped (status {status:#010x})"
                    ));
                    false
                }
            }
        };
        if !kept {
            // SAFETY: a handle from OpenProcess, closed once.
            unsafe { CloseHandle(handle) };
        }
    }
}

impl Drop for Stopped {
    fn drop(&mut self) {
        let _ = self.go_on();
    }
}

/// Stops every process in `job` but those in `skip` and this one, also those that a process in
/// it started before it was stopped itself: the job's list is read again while a reading
/// finds another, up to `LIST_READINGS` readings. A pid of the list is stopped only through a
/// handle on which Windows says the process is in the job: a pid that went to a process
/// outside the terminal meanwhile is left alone (DEC-0300). Nothing is ended.
pub fn stop_others(job: &super::Job, skip: &[u32]) -> Stopped {
    let mut stopped = Stopped::default();
    let mut seen: HashSet<u32> = skip.iter().copied().collect();
    seen.insert(std::process::id());
    for reading in 0..=LIST_READINGS {
        let pids = match job.pids() {
            Ok(pids) => pids,
            Err(e) => {
                stopped.refused.push(format!(
                    "the terminal's processes could not be listed ({e})"
                ));
                break;
            }
        };
        let new: Vec<u32> = pids.into_iter().filter(|&pid| seen.insert(pid)).collect();
        if new.is_empty() {
            break;
        }
        if reading == LIST_READINGS {
            stopped.refused.push(format!(
                "processes kept starting in the terminal: {} were not stopped",
                new.len()
            ));
            break;
        }
        for pid in new {
            stopped.stop(job, pid);
        }
    }
    stopped
}

#[cfg(test)]
mod tests;
