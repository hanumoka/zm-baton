//! The pipe the console writes the terminal's output to.
//!
//! The output thread used to take output from the pipe and only then wait for the terminal's
//! lock to put it on the core's screen. A size asked for in between was judged on a screen
//! without that output, and could cut the line the output wrote (round 26 of the PR #64
//! review, finding 278). Now output leaves the pipe only while the lock is held:
//! 1. the output thread waits until the pipe has output, and takes none (`Output::wait`);
//! 2. it takes the lock, then takes what the pipe has (`Output::take`) onto the screen;
//! 3. a size, before it is judged, takes what the pipe has onto the screen too, under the
//!    same lock.
//!
//! A pipe made by `CreatePipe` cannot do the third step while the output thread waits on it:
//! each call on such a handle, even the question how much the pipe has (`PeekNamedPipe`), waits
//! until the call before it returned. So the pipe is made as `CreatePipe` makes it, a named
//! pipe without a name that no program can open by a name, but with the core's end opened for
//! overlapped calls, which do not wait for each other. The console's end is opened as
//! `CreatePipe` opens it.

use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};

use windows_sys::Wdk::Foundation::OBJECT_ATTRIBUTES;
use windows_sys::Wdk::Storage::FileSystem::{
    FILE_CREATE, FILE_NON_DIRECTORY_FILE, FILE_OPEN, FILE_SYNCHRONOUS_IO_NONALERT, NtCreateFile,
    NtOpenFile,
};
use windows_sys::Win32::Foundation::{
    ERROR_BROKEN_PIPE, ERROR_IO_PENDING, GENERIC_READ, GENERIC_WRITE, HANDLE, NTSTATUS,
    OBJ_CASE_INSENSITIVE, RtlNtStatusToDosError, UNICODE_STRING,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_WRITE_ATTRIBUTES, ReadFile,
    SYNCHRONIZE,
};
use windows_sys::Win32::System::IO::{GetOverlappedResult, IO_STATUS_BLOCK, OVERLAPPED};
use windows_sys::Win32::System::Pipes::PeekNamedPipe;
use windows_sys::Win32::System::Threading::CreateEventW;

/// What the pipe holds of what the console wrote and the core did not take yet.
const QUOTA: u32 = 64 * 1024;

/// A pipe of bytes, read as bytes, whose calls wait (ntifs.h: `FILE_PIPE_BYTE_STREAM_TYPE`,
/// `FILE_PIPE_BYTE_STREAM_MODE`, `FILE_PIPE_QUEUE_OPERATION`).
const BYTES: u32 = 0;

/// How long a program that opens the pipe by its name waits for it, as `CreatePipe` sets it:
/// 120 seconds, counted from now in 100 ns.
const TIMEOUT: i64 = -120 * 10_000_000;

#[link(name = "ntdll", kind = "raw-dylib")]
unsafe extern "system" {
    /// Makes a named pipe (ntifs.h); windows-sys does not declare it.
    fn NtCreateNamedPipeFile(
        file: *mut HANDLE,
        access: u32,
        attributes: *const OBJECT_ATTRIBUTES,
        status: *mut IO_STATUS_BLOCK,
        share: u32,
        disposition: u32,
        options: u32,
        pipe_type: u32,
        read_mode: u32,
        completion_mode: u32,
        max_instances: u32,
        inbound_quota: u32,
        outbound_quota: u32,
        default_timeout: *const i64,
    ) -> NTSTATUS;
}

/// The core's end of the pipe.
pub struct Output {
    handle: OwnedHandle,
}

/// Makes the pipe: the core's end, and the end the console writes to.
pub fn output() -> io::Result<(Output, OwnedHandle)> {
    let folder: Vec<u16> = r"\Device\NamedPipe\".encode_utf16().collect();
    let folder = open(
        std::ptr::null_mut(),
        &folder,
        |handle, attributes, status| {
            // SAFETY: out pointers and attributes that outlive the call.
            unsafe {
                NtOpenFile(
                    handle,
                    GENERIC_READ | SYNCHRONIZE,
                    attributes,
                    status,
                    FILE_SHARE_READ | FILE_SHARE_WRITE,
                    FILE_SYNCHRONOUS_IO_NONALERT,
                )
            }
        },
    )?;
    // No name, under the folder of named pipes: what `CreatePipe` makes.
    let read = open(folder.as_raw_handle(), &[], |handle, attributes, status| {
        // SAFETY: as above; no option asks for calls that wait for each other.
        unsafe {
            NtCreateNamedPipeFile(
                handle,
                GENERIC_READ | FILE_WRITE_ATTRIBUTES | SYNCHRONIZE,
                attributes,
                status,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                FILE_CREATE,
                0,
                BYTES,
                BYTES,
                BYTES,
                1,
                QUOTA,
                0,
                &TIMEOUT,
            )
        }
    })?;
    // No name, under the core's end: the other end of the same pipe.
    let write = open(read.as_raw_handle(), &[], |handle, attributes, status| {
        // SAFETY: as above.
        unsafe {
            NtCreateFile(
                handle,
                GENERIC_WRITE | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
                attributes,
                status,
                std::ptr::null(),
                0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                FILE_OPEN,
                FILE_NON_DIRECTORY_FILE | FILE_SYNCHRONOUS_IO_NONALERT,
                std::ptr::null(),
                0,
            )
        }
    })?;
    Ok((Output { handle: read }, write))
}

/// Calls `call` to open `name` under `root` (a null handle for none), and owns what it opened.
fn open(
    root: HANDLE,
    name: &[u16],
    call: impl FnOnce(*mut HANDLE, *const OBJECT_ATTRIBUTES, *mut IO_STATUS_BLOCK) -> NTSTATUS,
) -> io::Result<OwnedHandle> {
    let bytes = u16::try_from(name.len() * 2).map_err(io::Error::other)?;
    let name = UNICODE_STRING {
        Length: bytes,
        MaximumLength: bytes,
        Buffer: name.as_ptr().cast_mut(),
    };
    let attributes = OBJECT_ATTRIBUTES {
        Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
        RootDirectory: root,
        ObjectName: &name,
        Attributes: OBJ_CASE_INSENSITIVE,
        SecurityDescriptor: std::ptr::null(),
        SecurityQualityOfService: std::ptr::null(),
    };
    let mut handle = std::ptr::null_mut();
    // SAFETY: zero is a valid value of this plain struct.
    let mut status: IO_STATUS_BLOCK = unsafe { std::mem::zeroed() };
    let done = call(&mut handle, &attributes, &mut status);
    if done < 0 {
        // SAFETY: converts a status; no pointer.
        let code = unsafe { RtlNtStatusToDosError(done) };
        return Err(io::Error::from_raw_os_error(code as i32));
    }
    // SAFETY: the call succeeded, so the handle is new and this process owns it.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

impl Output {
    /// Waits until the pipe has output, and takes none of it. False once the pipe has nothing
    /// and the console closed its end. A read of no bytes waits so on a pipe.
    pub fn wait(&self) -> io::Result<bool> {
        let mut none = [0u8; 1];
        Ok(self.read(&mut none[..0])?.is_some())
    }

    /// Takes what the pipe has now, up to `buf`'s length, without waiting for more: `Some(0)`
    /// if it has nothing now, `None` once it has nothing and the console closed its end.
    pub fn take(&self, buf: &mut [u8]) -> io::Result<Option<usize>> {
        let mut available = 0;
        // SAFETY: no buffer; one out pointer that outlives the call.
        let asked = unsafe {
            PeekNamedPipe(
                self.handle.as_raw_handle(),
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                &mut available,
                std::ptr::null_mut(),
            )
        };
        if asked == 0 {
            return broken_or(io::Error::last_os_error());
        }
        if available == 0 {
            return Ok(Some(0));
        }
        let len = buf.len().min(available as usize);
        self.read(&mut buf[..len])
    }

    /// One read, waited for. `None` once the pipe has nothing and the console closed its end.
    fn read(&self, buf: &mut [u8]) -> io::Result<Option<usize>> {
        // SAFETY: no attributes and no name; a new event this process owns once it is not null.
        let event = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
        if event.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: as above.
        let event = unsafe { OwnedHandle::from_raw_handle(event) };
        // SAFETY: zero is a valid value of this plain struct.
        let mut overlapped: OVERLAPPED = unsafe { std::mem::zeroed() };
        overlapped.hEvent = event.as_raw_handle();
        let len = u32::try_from(buf.len()).unwrap_or(u32::MAX);
        let handle = self.handle.as_raw_handle();
        // SAFETY: `buf` and `overlapped` outlive the read: it is waited for below, unless it did
        // not start.
        let started = unsafe {
            ReadFile(
                handle,
                buf.as_mut_ptr(),
                len,
                std::ptr::null_mut(),
                &mut overlapped,
            )
        };
        if started == 0 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(ERROR_IO_PENDING as i32) {
                return broken_or(error);
            }
        }
        let mut read = 0;
        // SAFETY: the read started on this handle with this struct; waits until it finished.
        if unsafe { GetOverlappedResult(handle, &overlapped, &mut read, 1) } == 0 {
            return broken_or(io::Error::last_os_error());
        }
        Ok(Some(read as usize))
    }
}

/// Waits for output and takes it, as a read of a pipe does: for the tests that read a console
/// on a thread of their own.
#[cfg(test)]
impl io::Read for Output {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        loop {
            if !self.wait()? {
                return Ok(0);
            }
            match Output::take(self, buf)? {
                None => return Ok(0),
                Some(0) => {}
                Some(n) => return Ok(n),
            }
        }
    }
}

/// `None` if the console closed its end, the error otherwise.
fn broken_or(error: io::Error) -> io::Result<Option<usize>> {
    if error.raw_os_error() == Some(ERROR_BROKEN_PIPE as i32) {
        Ok(None)
    } else {
        Err(error)
    }
}

#[cfg(test)]
mod tests {
    use std::fs::File;
    use std::io::Write;
    use std::sync::mpsc;
    use std::thread;
    use std::time::Duration;

    use super::*;

    #[test]
    fn a_wait_takes_nothing_and_does_not_hold_up_a_take() {
        let (output, write) = output().unwrap();
        let output = std::sync::Arc::new(output);
        let mut write = File::from(write);
        let (waited, done) = mpsc::channel();
        let waiting = std::sync::Arc::clone(&output);
        thread::spawn(move || waited.send(waiting.wait().unwrap()).unwrap());
        // Nothing yet: the wait goes on, and the pipe can still be asked.
        thread::sleep(Duration::from_millis(100));
        assert!(done.try_recv().is_err());
        let mut buf = [0u8; 16];
        assert_eq!(output.take(&mut buf).unwrap(), Some(0));
        write.write_all(b"abc").unwrap();
        assert!(done.recv_timeout(Duration::from_secs(5)).unwrap());
        // The wait took nothing.
        assert_eq!(output.take(&mut buf).unwrap(), Some(3));
        assert_eq!(&buf[..3], b"abc");
        assert_eq!(output.take(&mut buf).unwrap(), Some(0));
        // What is left once the console closed its end is still taken, then the end.
        write.write_all(b"de").unwrap();
        drop(write);
        assert!(output.wait().unwrap());
        assert_eq!(output.take(&mut buf).unwrap(), Some(2));
        assert_eq!(output.take(&mut buf).unwrap(), None);
        assert!(!output.wait().unwrap());
    }
}
