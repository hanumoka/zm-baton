//! A handle the core keeps on its shell's process, to wait on it, find its console and end it.
//!
//! While a handle on a process is open, Windows gives its pid to no other process, also after
//! the process ended.

use std::io;
use std::os::windows::io::RawHandle;
use std::sync::OnceLock;
use std::time::Duration;

use windows_sys::Win32::Foundation::{
    CloseHandle, DUPLICATE_SAME_ACCESS, DuplicateHandle, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetExitCodeProcess, GetProcessId, INFINITE, TerminateProcess,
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
    /// nothing was stopped.
    pub fn suspend(&self) -> Suspended {
        // SAFETY: a valid process handle with the access CreateProcess gave the shell's
        // handle, which includes PROCESS_SUSPEND_RESUME.
        match unsafe { NtSuspendProcess(self.handle) } {
            status if status >= 0 => Suspended::Yes,
            STATUS_PROCESS_IS_TERMINATING => Suspended::Ending,
            status => Suspended::No(status),
        }
    }

    /// Lets the threads `suspend` stopped go on.
    pub fn resume(&self) {
        // SAFETY: as in `suspend`.
        unsafe { NtResumeProcess(self.handle) };
    }

    /// Ends the process through this handle.
    pub fn terminate(&self) {
        // SAFETY: a valid process handle with the access CreateProcess gave the shell's
        // handle, which includes PROCESS_TERMINATE. A process that ended already is left so.
        unsafe { TerminateProcess(self.handle, 1) };
    }
}

#[cfg(test)]
mod tests;
