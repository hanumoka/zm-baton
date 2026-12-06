//! Windows: a handle the core keeps on its shell's process, waiting on it, and holding the
//! shell still while Timo checks what to end.
//!
//! While a handle on a process is open, Windows gives its pid to no other process, also after
//! the process ended. So with `Hold` open, the processes Windows lists under the shell's pid
//! were started by that shell, even once it ended (`super::walk_ended_in`).

use std::collections::HashSet;
use std::io;
use std::os::windows::io::RawHandle;
use std::sync::OnceLock;
use std::time::Duration;

use windows_sys::Win32::Foundation::{
    CloseHandle, DUPLICATE_SAME_ACCESS, DuplicateHandle, ERROR_INVALID_PARAMETER,
    ERROR_NO_MORE_FILES, GetLastError, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
#[cfg(target_arch = "x86_64")]
use windows_sys::Win32::System::Diagnostics::Debug::CONTEXT_CONTROL_AMD64 as CONTEXT_CONTROL;
#[cfg(target_arch = "aarch64")]
use windows_sys::Win32::System::Diagnostics::Debug::CONTEXT_CONTROL_ARM64 as CONTEXT_CONTROL;
use windows_sys::Win32::System::Diagnostics::Debug::{CONTEXT, GetThreadContext};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetExitCodeProcess, GetProcessId, GetProcessIdOfThread, INFINITE,
    OpenThread, ResumeThread, SuspendThread, THREAD_GET_CONTEXT, THREAD_QUERY_LIMITED_INFORMATION,
    THREAD_SUSPEND_RESUME, TerminateProcess, WaitForSingleObject,
};

/// How many times the threads are listed again while new ones keep appearing.
const SUSPEND_ROUNDS: usize = 16;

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

    /// Ends the process through this handle. A process held still ends too.
    pub fn terminate(&self) {
        // SAFETY: a valid process handle with the access CreateProcess gave the shell's
        // handle, which includes PROCESS_TERMINATE. A process that ended already is left so.
        unsafe { TerminateProcess(self.handle, 1) };
    }

    /// Whether the process ended (its handle is signalled now).
    fn ended(&self) -> bool {
        // SAFETY: a valid process handle.
        unsafe { WaitForSingleObject(self.handle, 0) == WAIT_OBJECT_0 }
    }

    /// Holds every thread of the process still, so it starts nothing, until the answer is
    /// dropped. The threads are listed again until one list has only threads already held:
    /// a thread held still starts no thread, so then none of the process's own is left
    /// running. A list changed if it had a thread not held yet, or one that ended or whose
    /// id went to another process before it was held: that thread may have started another
    /// first, so the threads are listed once more. Each one is known to be still (its
    /// context was read) before the next list. Err if the process ended meanwhile (it is not
    /// held still then, but ended: `Process::hold_still` says which), or if a thread of it
    /// could not be held or checked; the ones held go on again.
    ///
    /// What this does not hold: a thread another program or Windows starts in the process
    /// later (a debugger, or the thread that runs a console control handler). While Timo
    /// checks, it sends the terminal no keys, so no control event comes from Timo; and an end
    /// without asking ends the shell through this handle before the console closes, so its
    /// close handler does not run (`terminal::session::end_session`).
    pub fn suspend(&self) -> io::Result<Suspended> {
        let pid = self.pid();
        let mut held = Suspended(Vec::new());
        let mut seen: HashSet<u32> = HashSet::new();
        for _ in 0..SUSPEND_ROUNDS {
            let mut changed = false;
            for tid in threads_of(pid)? {
                if seen.contains(&tid) {
                    continue;
                }
                changed = true;
                match hold_thread(pid, tid) {
                    Ok(Some(thread)) => {
                        held.0.push(thread);
                        seen.insert(tid);
                    }
                    // The thread ended, or its id is another process's now.
                    Ok(None) => {}
                    Err(e) => return Err(e),
                }
            }
            if self.ended() {
                return Err(io::Error::other(
                    "the shell ended while it was being held still",
                ));
            }
            if !changed {
                return Ok(held);
            }
        }
        Err(io::Error::other(
            "the shell kept starting threads while it was being held still",
        ))
    }
}

/// The threads of one process, each held still once by `Hold::suspend`. Dropping it lets
/// them go on (a thread of a process that ended meanwhile stays ended).
pub struct Suspended(Vec<HANDLE>);

// SAFETY: thread handles may be used and closed from any thread.
unsafe impl Send for Suspended {}

impl Drop for Suspended {
    fn drop(&mut self) {
        for &thread in &self.0 {
            // SAFETY: a thread handle opened with THREAD_SUSPEND_RESUME, suspended once by
            // this, resumed once and closed once.
            unsafe {
                ResumeThread(thread);
                CloseHandle(thread);
            }
        }
    }
}

/// A Toolhelp snapshot, closed when dropped.
struct Snapshot(HANDLE);

impl Drop for Snapshot {
    fn drop(&mut self) {
        // SAFETY: a handle from CreateToolhelp32Snapshot, closed once.
        unsafe { CloseHandle(self.0) };
    }
}

/// The ids of every thread of `pid`, from one list Windows gave to its end.
fn threads_of(pid: u32) -> io::Result<Vec<u32>> {
    // SAFETY: plain call; the result is checked.
    let list = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) };
    if list == INVALID_HANDLE_VALUE || list.is_null() {
        return Err(io::Error::last_os_error());
    }
    let list = Snapshot(list);
    let mut threads = Vec::new();
    let mut entry = THREADENTRY32 {
        dwSize: size_of::<THREADENTRY32>() as u32,
        ..Default::default()
    };
    // SAFETY: a valid snapshot handle and an entry whose size is set.
    let mut read = unsafe { Thread32First(list.0, &mut entry) };
    while read != 0 {
        if entry.th32OwnerProcessID == pid {
            threads.push(entry.th32ThreadID);
        }
        // SAFETY: as above.
        read = unsafe { Thread32Next(list.0, &mut entry) };
    }
    // SAFETY: plain call, right after the failed one.
    if unsafe { GetLastError() } != ERROR_NO_MORE_FILES {
        return Err(io::Error::other("the list of threads was cut short"));
    }
    Ok(threads)
}

/// Opens thread `tid`, checks on that handle that it belongs to `pid`, holds it still and
/// waits until it is (reading its context returns only once it is). None if no thread has
/// that id now, or it belongs to another process. Err if Windows does not say which process
/// the thread belongs to: it may be one of `pid`'s, which is then not held.
fn hold_thread(pid: u32, tid: u32) -> io::Result<Option<HANDLE>> {
    let access = THREAD_SUSPEND_RESUME | THREAD_GET_CONTEXT | THREAD_QUERY_LIMITED_INFORMATION;
    // SAFETY: plain call; a null result is checked.
    let thread = unsafe { OpenThread(access, 0, tid) };
    if thread.is_null() {
        // SAFETY: plain call right after the failing one.
        return if unsafe { GetLastError() } == ERROR_INVALID_PARAMETER {
            Ok(None)
        } else {
            Err(io::Error::last_os_error())
        };
    }
    let close = |result| {
        // SAFETY: the handle opened above, closed once.
        unsafe { CloseHandle(thread) };
        result
    };
    // SAFETY: a valid thread handle.
    let owner = unsafe { GetProcessIdOfThread(thread) };
    if owner == 0 {
        let e = io::Error::last_os_error();
        return close(Err(e));
    }
    if owner != pid {
        return close(Ok(None));
    }
    // SAFETY: a valid thread handle opened with THREAD_SUSPEND_RESUME.
    if unsafe { SuspendThread(thread) } == u32::MAX {
        let e = io::Error::last_os_error();
        return close(Err(e));
    }
    // Windows reads a thread's context only into memory aligned to 16 bytes, which
    // `CONTEXT` itself does not ask for.
    #[repr(C, align(16))]
    struct Aligned(CONTEXT);
    // SAFETY: zero is a valid value of this plain struct.
    let mut context: Aligned = unsafe { std::mem::zeroed() };
    context.0.ContextFlags = CONTEXT_CONTROL;
    // SAFETY: a suspended thread opened with THREAD_GET_CONTEXT and a context to fill.
    if unsafe { GetThreadContext(thread, &mut context.0) } == 0 {
        let e = io::Error::last_os_error();
        // SAFETY: suspended once above; let it go on before closing.
        unsafe { ResumeThread(thread) };
        return close(Err(e));
    }
    Ok(Some(thread))
}

#[cfg(test)]
mod tests;
