//! The pseudoconsole the terminal's shell runs in (Windows ConPTY), made by the core itself.
//!
//! The core lets go of the console right after it starts the shell (`release`): from then on
//! Windows closes the console once no program is attached to it, and the core reads its
//! output to the end. So whether something is still attached is Windows' answer, not a count
//! the core makes (round 9 of the PR #64 review, finding 118). `ReleasePseudoConsole` exists
//! from Windows 11 24H2 (build 26100) and Windows Server 2025 on; without it no shell starts.
//!
//! Each shell starts in the terminal's job (`crate::procs::Job`) from its first instruction,
//! through the attribute list `CreateProcess` reads, so nothing it starts is outside the job.
//!
//! Closing the console (`Drop`) sends `CTRL_CLOSE_EVENT` to every program still attached to
//! it, and Windows ends each once it has handled that (Microsoft's `ClosePseudoConsole`
//! documentation). From 24H2 on, closing returns at once.

use std::ffi::{OsStr, OsString, c_void};
use std::fs::File;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Console::{
    COORD, ClosePseudoConsole, CreatePseudoConsole, HPCON, ResizePseudoConsole,
};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows_sys::Win32::System::Pipes::CreatePipe;
use windows_sys::Win32::System::Threading::{
    CreateProcessW, DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT,
    InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST,
    PROC_THREAD_ATTRIBUTE_JOB_LIST, PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, PROCESS_INFORMATION,
    STARTF_USESTDHANDLES, STARTUPINFOEXW, UpdateProcThreadAttribute,
};

use crate::procs::Job;

/// The console reports where the cursor is before its first program runs, and passes on keys
/// as Windows key events where a program asks for them; the same as portable-pty asked for.
const INHERIT_CURSOR: u32 = 0x1;
const RESIZE_QUIRK: u32 = 0x2;
const WIN32_INPUT_MODE: u32 = 0x4;

/// A program to start in the terminal: its name or path, its arguments, its folder.
#[derive(Clone, Debug)]
pub struct Command {
    program: OsString,
    args: Vec<OsString>,
    cwd: Option<PathBuf>,
}

impl Command {
    pub fn new(program: impl AsRef<OsStr>) -> Self {
        Self {
            program: program.as_ref().to_owned(),
            args: Vec::new(),
            cwd: None,
        }
    }

    pub fn arg(&mut self, arg: impl AsRef<OsStr>) -> &mut Self {
        self.args.push(arg.as_ref().to_owned());
        self
    }

    pub fn args<I, S>(&mut self, args: I) -> &mut Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        self.args
            .extend(args.into_iter().map(|arg| arg.as_ref().to_owned()));
        self
    }

    /// The folder it starts in. Without one, or if it is not a folder, it starts in the
    /// core's.
    pub fn cwd(&mut self, dir: impl AsRef<Path>) -> &mut Self {
        self.cwd = Some(dir.as_ref().to_owned());
        self
    }

    /// The program's path: as given if it is a full path, otherwise the first match in a
    /// folder of PATH that is a full path, as given or with `.exe`. The core's own folder and
    /// the current one are not searched. A path that names a folder but is not full is
    /// refused, and so is a program that holds a NUL (round 10 of the PR #64 review, finding
    /// 135).
    fn resolve(&self) -> io::Result<PathBuf> {
        if self.program.encode_wide().any(|c| c == 0) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("the program holds a NUL: {:?}", self.program),
            ));
        }
        let program = Path::new(&self.program);
        if program.is_absolute() {
            return Ok(program.to_owned());
        }
        if program.components().count() > 1 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "{} names a folder but is not a full path",
                    program.display()
                ),
            ));
        }
        let with_exe = program
            .extension()
            .is_none()
            .then(|| program.with_extension("exe"));
        std::env::var_os("PATH")
            .iter()
            .flat_map(std::env::split_paths)
            .filter(|dir| dir.is_absolute())
            .flat_map(|dir| {
                std::iter::once(dir.join(program)).chain(with_exe.as_ref().map(|p| dir.join(p)))
            })
            .find(|candidate| candidate.is_file())
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    format!("{} is not in any folder of PATH", program.display()),
                )
            })
    }

    /// The command line `CreateProcessW` reads: the program and each argument, quoted as the
    /// C runtime reads them back.
    fn command_line(&self, program: &Path) -> io::Result<Vec<u16>> {
        let mut line = Vec::new();
        append_quoted(program.as_os_str(), &mut line);
        for arg in &self.args {
            if arg.encode_wide().any(|c| c == 0) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("an argument holds a NUL: {arg:?}"),
                ));
            }
            line.push(u16::from(b' '));
            append_quoted(arg, &mut line);
        }
        line.push(0);
        Ok(line)
    }
}

/// Appends `arg`, quoted if it is empty or holds a space, tab, line feed, vertical tab or
/// quote, with backslashes before a quote and at the end doubled: the rules by which the
/// Microsoft C runtime splits a command line into arguments, as portable-pty 0.9 applied them
/// for the core before.
fn append_quoted(arg: &OsStr, line: &mut Vec<u16>) {
    let arg: Vec<u16> = arg.encode_wide().collect();
    let special = |c: &u16| matches!(*c, 0x20 | 0x09 | 0x0a | 0x0b | 0x22);
    if !arg.is_empty() && !arg.iter().any(special) {
        line.extend(arg);
        return;
    }
    let backslash = u16::from(b'\\');
    line.push(u16::from(b'"'));
    let mut i = 0;
    while i < arg.len() {
        let mut backslashes = 0;
        while i < arg.len() && arg[i] == backslash {
            i += 1;
            backslashes += 1;
        }
        if i == arg.len() {
            line.extend(std::iter::repeat_n(backslash, backslashes * 2));
            break;
        }
        let before_quote = arg[i] == u16::from(b'"');
        let doubled = if before_quote {
            backslashes * 2 + 1
        } else {
            backslashes
        };
        line.extend(std::iter::repeat_n(backslash, doubled));
        line.push(arg[i]);
        i += 1;
    }
    line.push(u16::from(b'"'));
}

fn wide(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain(Some(0)).collect()
}

/// A pseudoconsole, closed when dropped.
pub struct PseudoConsole {
    handle: HPCON,
}

// SAFETY: a pseudoconsole handle may be used and closed from any thread.
unsafe impl Send for PseudoConsole {}
// SAFETY: as above; resizing and releasing do not change the handle.
unsafe impl Sync for PseudoConsole {}

/// A new pseudoconsole and the core's ends of its two pipes.
pub struct Opened {
    pub console: PseudoConsole,
    /// Keys for the programs in the console.
    pub input: File,
    /// What the console writes; it ends once the console closed. The core waits for it without
    /// taking it, and takes it under the terminal's lock (`crate::pipe`).
    pub output: crate::pipe::Output,
}

/// A process started in a pseudoconsole: the core's handle on it, closed when dropped.
pub struct Child {
    pub process: OwnedHandle,
    pub pid: u32,
}

/// Makes a pipe; the read end first. Neither end is inherited.
fn pipe() -> io::Result<(OwnedHandle, OwnedHandle)> {
    let (mut read, mut write): (HANDLE, HANDLE) = (std::ptr::null_mut(), std::ptr::null_mut());
    // SAFETY: out pointers to two handles; no attributes, so neither is inheritable.
    if unsafe { CreatePipe(&mut read, &mut write, std::ptr::null(), 0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: both are new handles this process owns from here on.
    Ok(unsafe {
        (
            OwnedHandle::from_raw_handle(read),
            OwnedHandle::from_raw_handle(write),
        )
    })
}

fn size(rows: u16, cols: u16) -> COORD {
    let clamp = |n: u16| i16::try_from(n.max(1)).unwrap_or(i16::MAX);
    COORD {
        X: clamp(cols),
        Y: clamp(rows),
    }
}

/// Makes a pseudoconsole of this size.
pub fn open(rows: u16, cols: u16) -> io::Result<Opened> {
    let (input_read, input_write) = pipe()?;
    let (output, output_write) = crate::pipe::output()?;
    let mut handle: HPCON = 0;
    // SAFETY: two valid pipe ends and an out pointer. The console takes copies of the ends it
    // is given, so the core's are closed below.
    let made = unsafe {
        CreatePseudoConsole(
            size(rows, cols),
            raw(&input_read),
            raw(&output_write),
            INHERIT_CURSOR | RESIZE_QUIRK | WIN32_INPUT_MODE,
            &mut handle,
        )
    };
    drop((input_read, output_write));
    if made < 0 {
        return Err(failed("CreatePseudoConsole", made));
    }
    Ok(Opened {
        console: PseudoConsole { handle },
        input: File::from(input_write),
        output,
    })
}

/// A call that returned a failing HRESULT.
fn failed(call: &str, result: i32) -> io::Error {
    io::Error::other(format!("{call} failed: HRESULT {result:#010x}"))
}

fn raw(handle: &OwnedHandle) -> HANDLE {
    std::os::windows::io::AsRawHandle::as_raw_handle(handle).cast()
}

type ReleaseFn = unsafe extern "system" fn(HPCON) -> i32;

/// How this Windows releases a console (`ReleasePseudoConsole`). Found before a shell starts,
/// so that on a Windows without it no shell starts at all (round 10 of the PR #64 review,
/// finding 130).
#[derive(Clone, Copy)]
pub struct Release(ReleaseFn);

impl Release {
    /// Err if this Windows cannot release a console (before Windows 11 24H2).
    pub fn find() -> io::Result<Self> {
        release_fn().map(Self).ok_or_else(unsupported)
    }
}

/// Why no shell starts on a Windows without `ReleasePseudoConsole`.
pub fn unsupported() -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        "Timo needs Windows 11 24H2 (build 26100), Windows Server 2025 or later: this Windows \
         has no ReleasePseudoConsole, so the terminal could not close itself once nothing \
         runs in it",
    )
}

/// `ReleasePseudoConsole` from kernel32, if this Windows has it.
fn release_fn() -> Option<ReleaseFn> {
    static FOUND: OnceLock<Option<ReleaseFn>> = OnceLock::new();
    *FOUND.get_or_init(|| {
        // SAFETY: kernel32 is loaded in every process; the name is NUL-terminated.
        let kernel32 = unsafe { GetModuleHandleW(wide(OsStr::new("kernel32.dll")).as_ptr()) };
        if kernel32.is_null() {
            return None;
        }
        // SAFETY: a loaded module and a NUL-terminated name.
        let found = unsafe { GetProcAddress(kernel32, c"ReleasePseudoConsole".as_ptr().cast()) }?;
        // SAFETY: the function Microsoft documents as `HRESULT ReleasePseudoConsole(HPCON)`.
        Some(unsafe {
            std::mem::transmute::<unsafe extern "system" fn() -> isize, ReleaseFn>(found)
        })
    })
}

/// A process attribute list, deleted when dropped. `values` are what its entries point to:
/// they must live as long as the list.
struct Attributes<'a> {
    buffer: Vec<usize>,
    _values: std::marker::PhantomData<&'a ()>,
}

impl Attributes<'_> {
    fn list(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        self.buffer.as_mut_ptr().cast()
    }
}

impl Drop for Attributes<'_> {
    fn drop(&mut self) {
        // SAFETY: a list that InitializeProcThreadAttributeList set up, deleted once.
        unsafe { DeleteProcThreadAttributeList(self.list()) };
    }
}

/// The two attributes a shell starts with: this console, and the job as its only one.
fn attributes<'a>(console: HPCON, jobs: &'a [HANDLE; 1]) -> io::Result<Attributes<'a>> {
    let mut bytes = 0usize;
    // SAFETY: asks only for the size of a list of two attributes; that call fails by design.
    unsafe { InitializeProcThreadAttributeList(std::ptr::null_mut(), 2, 0, &mut bytes) };
    let mut buffer = vec![0usize; bytes.div_ceil(size_of::<usize>())];
    // SAFETY: a buffer of the size Windows asked for, aligned for a pointer.
    if unsafe { InitializeProcThreadAttributeList(buffer.as_mut_ptr().cast(), 2, 0, &mut bytes) }
        == 0
    {
        // The list was not set up, so there is nothing to delete; the buffer is freed as it
        // goes out of scope (round 10 of the PR #64 review, finding 134).
        return Err(io::Error::last_os_error());
    }
    // From here on the list is deleted when dropped.
    let mut attributes = Attributes {
        buffer,
        _values: std::marker::PhantomData,
    };
    // SAFETY: the pseudoconsole attribute takes the handle's value itself; the job attribute
    // points to `jobs`, which lives as long as the list (`'a`).
    let set = unsafe {
        UpdateProcThreadAttribute(
            attributes.list(),
            0,
            PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
            console as *const c_void,
            size_of::<HPCON>(),
            std::ptr::null_mut(),
            std::ptr::null(),
        ) != 0
            && UpdateProcThreadAttribute(
                attributes.list(),
                0,
                PROC_THREAD_ATTRIBUTE_JOB_LIST as usize,
                jobs.as_ptr().cast(),
                size_of::<HANDLE>(),
                std::ptr::null_mut(),
                std::ptr::null(),
            ) != 0
    };
    if !set {
        return Err(io::Error::last_os_error());
    }
    Ok(attributes)
}

impl PseudoConsole {
    pub fn resize(&self, rows: u16, cols: u16) -> io::Result<()> {
        // SAFETY: a valid pseudoconsole handle.
        let resized = unsafe { ResizePseudoConsole(self.handle, size(rows, cols)) };
        if resized < 0 {
            return Err(failed("ResizePseudoConsole", resized));
        }
        Ok(())
    }

    /// Starts `command` attached to this console, in `job`. It gets no handle of the core's
    /// and no standard handle of the core's: it reads and writes the console.
    pub fn spawn(&self, command: &Command, job: &Job) -> io::Result<Child> {
        let program = command.resolve()?;
        let mut line = command.command_line(&program)?;
        let program = wide(program.as_os_str());
        let folder = command
            .cwd
            .as_ref()
            .filter(|dir| dir.is_dir())
            .map(|dir| wide(dir.as_os_str()));
        let jobs = [job.handle()];
        let mut attributes = attributes(self.handle, &jobs)?;
        // SAFETY: zero is a valid value of this plain struct.
        let mut startup: STARTUPINFOEXW = unsafe { std::mem::zeroed() };
        startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        // Invalid standard handles, so it does not take the core's (portable-pty does the same).
        startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        startup.StartupInfo.hStdInput = INVALID_HANDLE_VALUE;
        startup.StartupInfo.hStdOutput = INVALID_HANDLE_VALUE;
        startup.StartupInfo.hStdError = INVALID_HANDLE_VALUE;
        startup.lpAttributeList = attributes.list();
        // SAFETY: zero is a valid value of this plain struct.
        let mut started: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: NUL-terminated program path and folder, a writable NUL-terminated command
        // line, no handles inherited, the core's environment, and an extended startup info
        // whose attribute list lives until after the call.
        let created = unsafe {
            CreateProcessW(
                program.as_ptr(),
                line.as_mut_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                0,
                EXTENDED_STARTUPINFO_PRESENT,
                std::ptr::null(),
                folder
                    .as_ref()
                    .map_or(std::ptr::null(), |folder| folder.as_ptr()),
                &startup.StartupInfo,
                &mut started,
            )
        };
        if created == 0 {
            return Err(io::Error::last_os_error());
        }
        drop(attributes);
        // SAFETY: the thread handle CreateProcessW gave, closed once; the process handle is
        // owned from here on.
        unsafe { CloseHandle(started.hThread) };
        Ok(Child {
            // SAFETY: as above.
            process: unsafe { OwnedHandle::from_raw_handle(started.hProcess.cast()) },
            pid: started.dwProcessId,
        })
    }

    /// Lets Windows close the console once no program is attached to it.
    pub fn release(&self, release: Release) -> io::Result<()> {
        // SAFETY: a valid pseudoconsole handle, and the function `Release::find` found.
        let released = unsafe { (release.0)(self.handle) };
        if released < 0 {
            return Err(failed("ReleasePseudoConsole", released));
        }
        Ok(())
    }
}

impl Drop for PseudoConsole {
    fn drop(&mut self) {
        // SAFETY: a handle from CreatePseudoConsole, closed once.
        unsafe { ClosePseudoConsole(self.handle) };
    }
}

#[cfg(test)]
mod tests;
