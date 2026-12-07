//! The job every program started in the terminal belongs to (a Windows job object).
//!
//! Each shell starts in the terminal's job (`crate::conpty::PseudoConsole::spawn`). Windows
//! puts every process that a process in the job starts with `CreateProcess` into the job too,
//! when it starts, and keeps it there whatever happens to its parent (Microsoft's "Job
//! Objects" documentation). So the job names what was started in the terminal, also a program
//! whose parent ended, or the shell that started it (round 9 of the PR #64 review, findings
//! 119 and 120). A job that a program in the terminal makes for its own children lies inside
//! this one, so their processes are in both.
//!
//! The job allows no breakaway: a program that asks to start a process outside every job
//! (`CREATE_BREAKAWAY_FROM_JOB`) is refused with "access denied" (hardening backlog H-145).
//!
//! The job sets no limit: closing its handle, also when the core ends without ending the
//! terminal, ends nothing.

use std::io;
use std::thread;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{CloseHandle, ERROR_MORE_DATA, GetLastError, HANDLE};
use windows_sys::Win32::System::JobObjects::{
    CreateJobObjectW, JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JOBOBJECT_BASIC_PROCESS_ID_LIST,
    JobObjectBasicAccountingInformation, JobObjectBasicProcessIdList, QueryInformationJobObject,
    TerminateJobObject,
};

/// The core's handle on the terminal's job.
pub struct Job {
    handle: HANDLE,
}

// SAFETY: a job handle may be used and closed from any thread.
unsafe impl Send for Job {}
// SAFETY: as above; the calls made through it do not change the handle.
unsafe impl Sync for Job {}

impl Drop for Job {
    fn drop(&mut self) {
        // SAFETY: a handle from CreateJobObjectW, closed once.
        unsafe { CloseHandle(self.handle) };
    }
}

impl Job {
    /// A new job with no name, which no child process inherits a handle on.
    pub fn new() -> io::Result<Self> {
        // SAFETY: plain call; no attributes and no name. A null result is checked.
        let handle = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(Self { handle })
    }

    pub(crate) fn handle(&self) -> HANDLE {
        self.handle
    }

    /// The pids of the processes in the job now, as Windows lists them. A pid may belong to
    /// another process by the time it is read (`super::in_terminal` checks each).
    pub fn pids(&self) -> io::Result<Vec<u32>> {
        let header = size_of::<JOBOBJECT_BASIC_PROCESS_ID_LIST>() - size_of::<usize>();
        let mut room = 64usize;
        loop {
            // usize elements keep the list aligned for the struct Windows fills.
            let mut buffer = vec![0usize; header / size_of::<usize>() + room];
            let bytes = u32::try_from(buffer.len() * size_of::<usize>())
                .map_err(|_| io::Error::other("too many processes in the job"))?;
            // SAFETY: a valid job handle and a buffer of `bytes` bytes, aligned for the list.
            let read = unsafe {
                QueryInformationJobObject(
                    self.handle,
                    JobObjectBasicProcessIdList,
                    buffer.as_mut_ptr().cast(),
                    bytes,
                    std::ptr::null_mut(),
                )
            };
            // SAFETY: plain call right after the one it reports on.
            if read == 0 && unsafe { GetLastError() } != ERROR_MORE_DATA {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: the buffer begins with the list Windows filled, also when it says more
            // data is waiting.
            let list = unsafe { &*buffer.as_ptr().cast::<JOBOBJECT_BASIC_PROCESS_ID_LIST>() };
            let (assigned, listed) = (
                list.NumberOfAssignedProcesses as usize,
                list.NumberOfProcessIdsInList as usize,
            );
            if read == 0 || listed < assigned {
                room = room.max(assigned) * 2;
                continue;
            }
            // SAFETY: Windows wrote `listed` pids from the list's first entry, inside the buffer.
            let pids = unsafe { std::slice::from_raw_parts(list.ProcessIdList.as_ptr(), listed) };
            return Ok(pids
                .iter()
                .filter_map(|&pid| u32::try_from(pid).ok())
                .collect());
        }
    }

    /// How many processes in the job have not ended.
    fn active(&self) -> io::Result<u32> {
        // SAFETY: zero is a valid value of this plain struct.
        let mut info: JOBOBJECT_BASIC_ACCOUNTING_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: a valid job handle and a buffer of this information class's size.
        let read = unsafe {
            QueryInformationJobObject(
                self.handle,
                JobObjectBasicAccountingInformation,
                (&raw mut info).cast(),
                size_of::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>() as u32,
                std::ptr::null_mut(),
            )
        };
        if read == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(info.ActiveProcesses)
    }

    /// Ends every process in the job, and those started meanwhile, until none has not ended
    /// or `deadline` passed. Whether none is left.
    pub fn end(&self, deadline: Instant) -> bool {
        loop {
            // SAFETY: a valid job handle; the core's handle has every access to its own job.
            unsafe { TerminateJobObject(self.handle, 1) };
            if self.active().is_ok_and(|active| active == 0) {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            thread::sleep(Duration::from_millis(20));
        }
    }
}
