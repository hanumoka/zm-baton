//! Folders of the end-to-end tests' own: made new and empty, and emptied of only what a test
//! made in them (round 23 of the PR #64 review, finding 250).
//!
//! A folder or file is made new together with a handle on it, which the test keeps open: for a
//! folder Windows makes it and hands over the handle in one call (`NtCreateFile`), and a new
//! file comes with its handle. At the end each is opened again through that handle, not by its
//! path, and removed through the handle so opened: what took its name meanwhile, of anyone
//! else, is left as it is (round 24, finding 259; round 25, finding 268: the folder was told
//! by a number read through its path after Windows made it, so a folder or file put in its
//! place in between was taken for it). What cannot be removed is left and named on the test's
//! error output, with no panic while a test is dropped (finding 275), also if that output
//! cannot be written (round 26, finding 285). The test of this module moves and makes what
//! stands in for another's the same way: through handles, never by a path, so it writes over
//! and removes nothing of anyone else's either (finding 280).
//!
//! The handle kept on the folder has no right to remove it: a shell started in the folder opens
//! it without letting others remove it, and Windows would refuse that shell its folder. A
//! handle opened by the number Windows gives a file on its volume (`OpenFileById`) cannot
//! remove it either: Windows answers that a parameter is wrong (measured on Windows 26300).

use std::fs::{File, OpenOptions};
use std::io::{self, ErrorKind, Write};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Component, Path, PathBuf, Prefix};
use std::time::Duration;

use windows_sys::Wdk::Foundation::OBJECT_ATTRIBUTES;
use windows_sys::Wdk::Storage::FileSystem::{
    FILE_CREATE, FILE_DIRECTORY_FILE, FILE_OPEN, FILE_OPEN_REPARSE_POINT,
    FILE_SYNCHRONOUS_IO_NONALERT, NtCreateFile,
};
use windows_sys::Win32::Foundation::{
    ERROR_SHARING_VIOLATION, HANDLE, NTSTATUS, OBJ_CASE_INSENSITIVE, OBJECT_ATTRIBUTE_FLAGS,
    RtlNtStatusToDosError, STATUS_OBJECT_NAME_COLLISION, UNICODE_STRING,
};
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_ACCESS_RIGHTS, FILE_DISPOSITION_INFO, FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES,
    FILE_RENAME_INFO, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FileDispositionInfo,
    FileRenameInfo, SYNCHRONIZE, SetFileInformationByHandle,
};
use windows_sys::Win32::System::IO::IO_STATUS_BLOCK;

/// A file the test of this module writes.
const MARK: &str = "timo-e2e-mark";

/// Others may read, write, rename and remove what the test holds open: the shell runs in the
/// folder, and the test's own removal opens it again.
const SHARE_ALL: u32 = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;

/// The path Windows' own calls take for `path`, which is absolute: `\??\C:\…` or
/// `\??\UNC\server\share\…`.
fn nt_path(path: &Path) -> Vec<u16> {
    let mut rest = path.components();
    let start = match rest.next() {
        Some(Component::Prefix(prefix)) => prefix,
        _ => panic!("not an absolute path: {}", path.display()),
    };
    let mut out: Vec<u16> = r"\??\".encode_utf16().collect();
    match start.kind() {
        // `C:` of `C:\…` and of `\\?\C:\…` alike (round 26, finding 286).
        Prefix::Disk(drive) | Prefix::VerbatimDisk(drive) => {
            out.extend([u16::from(drive), u16::from(b':')]);
        }
        Prefix::UNC(server, share) | Prefix::VerbatimUNC(server, share) => {
            out.extend("UNC\\".encode_utf16());
            out.extend(server.encode_wide());
            out.push(u16::from(b'\\'));
            out.extend(share.encode_wide());
        }
        _ => panic!("not a path the tests make folders in: {}", path.display()),
    }
    for part in rest {
        match part {
            Component::RootDir => {}
            Component::Normal(name) => {
                out.push(u16::from(b'\\'));
                out.extend(name.encode_wide());
            }
            _ => panic!("not a plain path: {}", path.display()),
        }
    }
    out
}

/// Opens `name`, or, with `root` and an empty name, what `root` is open on again (`NtCreateFile`).
fn nt_open(
    root: HANDLE,
    name: &[u16],
    flags: OBJECT_ATTRIBUTE_FLAGS,
    access: FILE_ACCESS_RIGHTS,
    disposition: u32,
    options: u32,
) -> Result<OwnedHandle, NTSTATUS> {
    let bytes = u16::try_from(name.len() * 2).expect("a short path");
    let object = UNICODE_STRING {
        Length: bytes,
        MaximumLength: bytes,
        Buffer: name.as_ptr().cast_mut(),
    };
    let attributes = OBJECT_ATTRIBUTES {
        Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
        RootDirectory: root,
        ObjectName: &object,
        Attributes: flags,
        SecurityDescriptor: std::ptr::null(),
        SecurityQualityOfService: std::ptr::null(),
    };
    let mut handle = std::ptr::null_mut();
    // SAFETY: zero is a valid value of this plain struct.
    let mut done: IO_STATUS_BLOCK = unsafe { std::mem::zeroed() };
    // SAFETY: valid pointers to the structs above, which outlive the call; so does the name's
    // buffer, and `root` is null or a valid handle.
    let status = unsafe {
        NtCreateFile(
            &mut handle,
            access | SYNCHRONIZE,
            &attributes,
            &mut done,
            std::ptr::null(),
            0,
            SHARE_ALL,
            disposition,
            options | FILE_SYNCHRONOUS_IO_NONALERT,
            std::ptr::null(),
            0,
        )
    };
    if status < 0 {
        return Err(status);
    }
    // SAFETY: a handle NtCreateFile just gave, owned from here on.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

/// The error Windows' own status names.
fn error_of(status: NTSTATUS) -> io::Error {
    // SAFETY: plain call.
    io::Error::from_raw_os_error(unsafe { RtlNtStatusToDosError(status) } as i32)
}

/// Makes the folder `path`, which must not be there, and gives a handle on the folder made.
fn make_dir(path: &Path) -> io::Result<OwnedHandle> {
    nt_open(
        std::ptr::null_mut(),
        &nt_path(path),
        OBJ_CASE_INSENSITIVE,
        FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES,
        FILE_CREATE,
        FILE_DIRECTORY_FILE,
    )
    .map_err(|status| {
        if status == STATUS_OBJECT_NAME_COLLISION {
            ErrorKind::AlreadyExists.into()
        } else {
            error_of(status)
        }
    })
}

/// Removes what `held` is open on, opened again through `held`, not by a path. Gone as the
/// last handle on it closes; a folder only if nothing is in it.
fn remove(held: &impl AsRawHandle) -> io::Result<()> {
    let opened = nt_open(
        held.as_raw_handle(),
        &[],
        0,
        DELETE,
        FILE_OPEN,
        FILE_OPEN_REPARSE_POINT,
    )
    .map_err(error_of)?;
    let delete = FILE_DISPOSITION_INFO { DeleteFile: true };
    // SAFETY: a valid handle opened with DELETE, and a buffer of this information class's size.
    let set = unsafe {
        SetFileInformationByHandle(
            opened.as_raw_handle(),
            FileDispositionInfo,
            (&raw const delete).cast(),
            size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    };
    if set == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Moves what `held` is open on to `to`, opened again through `held`, not by a path. Fails if
/// something is at `to` already.
fn rename(held: &impl AsRawHandle, to: &Path) -> io::Result<()> {
    let opened = nt_open(
        held.as_raw_handle(),
        &[],
        0,
        DELETE,
        FILE_OPEN,
        FILE_OPEN_REPARSE_POINT,
    )
    .map_err(error_of)?;
    let name: Vec<u16> = to.as_os_str().encode_wide().collect();
    let size = size_of::<FILE_RENAME_INFO>() + name.len() * 2;
    // Room for the name after the struct, aligned as the struct is.
    let mut room = vec![0u64; size.div_ceil(8)];
    let info = room.as_mut_ptr().cast::<FILE_RENAME_INFO>();
    // SAFETY: `room` holds the struct and the name after it; zero is a valid struct, and
    // `ReplaceIfExists` stays false.
    unsafe {
        (*info).FileNameLength = u32::try_from(name.len() * 2).unwrap();
        std::ptr::copy_nonoverlapping(
            name.as_ptr(),
            (&raw mut (*info).FileName).cast::<u16>(),
            name.len(),
        );
    }
    // SAFETY: a valid handle opened with DELETE, and the information of this class in `room`.
    let set = unsafe {
        SetFileInformationByHandle(
            opened.as_raw_handle(),
            FileRenameInfo,
            info.cast(),
            u32::try_from(size).unwrap(),
        )
    };
    if set == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// A folder of a test's own, new and empty when made, and the files the test made in it, each
/// with the handle it came with: they are removed when this is dropped (`remove`). Dropped also
/// when the test fails by a panic; a test binary that ends at once (`std::process::exit`)
/// leaves them, with the pid that made them in the folder's name (round 24 of the PR #64
/// review, finding 264).
pub struct Own {
    pub dir: PathBuf,
    folder: OwnedHandle,
    files: Vec<(PathBuf, File)>,
}

impl Own {
    /// A new, empty folder of the test's own in the temp folder: one that is there already, of
    /// an earlier run or of anyone else, is left as it is, and the next name is tried (round 23
    /// of the PR #64 review, finding 250: the test emptied and then removed a folder of the
    /// same name with whatever was in it).
    pub fn new(name: &str) -> Self {
        for n in 0.. {
            let dir = std::env::temp_dir().join(format!("{name}-{}-{n}", std::process::id()));
            if let Some(own) = Self::at(&dir) {
                return own;
            }
        }
        unreachable!()
    }

    /// The folder `dir`, made new; None if something is there already.
    fn at(dir: &Path) -> Option<Self> {
        match make_dir(dir) {
            Ok(folder) => Some(Self {
                dir: dir.to_path_buf(),
                folder,
                files: Vec::new(),
            }),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => None,
            Err(e) => panic!("cannot make {}: {e}", dir.display()),
        }
    }

    /// Makes the file `name` in the folder, new, with `contents`. A file there already, of
    /// anyone else, is not written over: the test fails.
    pub fn make(&mut self, name: &str, contents: &[u8]) {
        let path = self.dir.join(name);
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .share_mode(SHARE_ALL)
            .open(&path)
            .unwrap_or_else(|e| panic!("cannot make {}: {e}", path.display()));
        self.files.push((path, file));
        let (_, file) = self.files.last_mut().unwrap();
        file.write_all(contents).unwrap();
    }

    /// The handle the file `name` came with.
    fn file(&self, name: &str) -> &File {
        let path = self.dir.join(name);
        &self.files.iter().find(|(made, _)| *made == path).unwrap().1
    }
}

impl Drop for Own {
    /// Removes the files the test made, then the folder if nothing else is in it. A shell of
    /// the test that was just ended may hold the folder a moment longer, as its current folder:
    /// while Windows says so, this tries again for up to five seconds. What stays is named.
    fn drop(&mut self) {
        for (path, file) in &self.files {
            if let Err(e) = remove(file) {
                left(path, &e.to_string());
            }
        }
        self.files.clear();
        for _ in 0..100 {
            match remove(&self.folder) {
                Ok(()) => return,
                Err(e) if e.raw_os_error() == Some(ERROR_SHARING_VIOLATION as i32) => {
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(e) => {
                    left(&self.dir, &e.to_string());
                    return;
                }
            }
        }
        left(&self.dir, "still in use");
    }
}

/// Names on the test's error output what it left, if that output can be written: a drop does
/// not panic for it (round 26, finding 285).
fn left(path: &Path, why: &str) {
    let _ = writeln!(io::stderr(), "the test left {}: {why}", path.display());
}

/// A folder there already, with a file the test did not make, is left as it is, file and all
/// (round 23, finding 250). So are a file and a folder that took the name of the test's own
/// (round 24, finding 259; round 25, finding 268), and a folder of the test's own that has
/// something else in it, which is named and does not end the test (finding 275).
#[test]
fn what_is_not_the_tests_own_is_left_as_it_is() {
    let name = "timo-e2e-folder";
    // Stands in for a folder of someone else's; removed at the end, also if the test fails.
    let mut theirs = Own::new(name);
    theirs.make(MARK, b"theirs");
    let mut ours = Own::new(name);
    assert_ne!(ours.dir, theirs.dir);
    ours.make(MARK, b"");
    let dir = ours.dir.clone();
    drop(ours);
    assert!(!dir.exists(), "the test's own folder stays");
    assert_eq!(std::fs::read(theirs.dir.join(MARK)).unwrap(), b"theirs");

    // The test's file moved away, and a file of another's in its place: that one stays, and so
    // does the folder it is in, without a panic. What stands in for another's is made new and
    // moved, written and removed through its handles, never by a path (finding 280).
    let mut ours = Own::new(name);
    ours.make(MARK, b"");
    let dir = ours.dir.clone();
    let file = dir.join(MARK);
    let moved = dir.join("timo-e2e-moved");
    rename(ours.file(MARK), &moved).unwrap();
    let mut another = OpenOptions::new()
        .write(true)
        .create_new(true)
        .share_mode(SHARE_ALL)
        .open(&file)
        .unwrap();
    another.write_all(b"another's").unwrap();
    let folder = ours.folder.try_clone().unwrap();
    drop(ours);
    assert!(!moved.exists(), "the test's own file stays");
    assert_eq!(std::fs::read(&file).unwrap(), b"another's");
    assert!(
        dir.exists(),
        "a folder with another's file in it was removed"
    );
    // What stood in for another's goes, then the folder, through the handles they came with.
    remove(&another).unwrap();
    drop(another);
    remove(&folder).unwrap();
    drop(folder);
    assert!(!dir.exists(), "the test's own folder stays");

    // The test's folder moved away, and a folder of another's in its place: that one stays.
    let ours = Own::new(name);
    let moved = ours.dir.with_extension("moved");
    rename(&ours.folder, &moved).unwrap();
    let another = Own::at(&ours.dir).unwrap();
    drop(ours);
    assert!(!moved.exists(), "the test's own folder stays");
    assert!(another.dir.exists(), "a folder of another's was removed");
    drop(another);
    drop(theirs);
}

/// A path with the long-path prefix names the same drive as one without (round 26, finding
/// 286); so do the two forms of a UNC path.
#[test]
fn both_forms_of_a_path_name_the_same_place() {
    let nt = |path: &str| String::from_utf16(&nt_path(Path::new(path))).unwrap();
    assert_eq!(nt(r"C:\Users\timo\x"), r"\??\C:\Users\timo\x");
    assert_eq!(nt(r"\\?\C:\Users\timo\x"), r"\??\C:\Users\timo\x");
    assert_eq!(nt(r"\\server\share\x"), r"\??\UNC\server\share\x");
    assert_eq!(nt(r"\\?\UNC\server\share\x"), r"\??\UNC\server\share\x");
}
