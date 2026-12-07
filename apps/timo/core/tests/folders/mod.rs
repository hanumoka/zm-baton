//! Folders of the end-to-end tests' own: made new and empty, and emptied of only what a test
//! made in them (round 23 of the PR #64 review, finding 250).
//!
//! A file or folder is removed only through a handle on which Windows says it is the one the
//! test made (its volume and its number there), and that handle deletes it: one that took its
//! name meanwhile, of anyone else, is left as it is (round 24, finding 259).

use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::time::Duration;

use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_DISPOSITION_INFO, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_ID_INFO, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    FileDispositionInfo, FileIdInfo, GetFileInformationByHandleEx, SetFileInformationByHandle,
};

/// A file the test of this module writes.
const MARK: &str = "timo-e2e-mark";

/// Which file or folder Windows says a handle is on: its volume, and its number there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Id {
    volume: u64,
    number: [u8; 16],
}

fn id_of(file: &File) -> Id {
    // SAFETY: zero is a valid value of this plain struct.
    let mut info: FILE_ID_INFO = unsafe { std::mem::zeroed() };
    // SAFETY: a valid handle, and a buffer of this information class's size.
    let read = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileIdInfo,
            (&raw mut info).cast(),
            size_of::<FILE_ID_INFO>() as u32,
        )
    };
    assert_ne!(read, 0, "{}", std::io::Error::last_os_error());
    Id {
        volume: info.VolumeSerialNumber,
        number: info.FileId.Identifier,
    }
}

/// Opens what is at `path` itself, not what a link there points to, to read which it is and to
/// delete it.
fn open_to_delete(path: &Path) -> std::io::Result<File> {
    OpenOptions::new()
        .access_mode(DELETE | FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
}

/// What `remove_if` did.
#[derive(Debug, PartialEq, Eq)]
enum Removal {
    Removed,
    /// Nothing is there, or Windows says what is there is not the one asked for.
    NotThere,
    /// It is the one, and Windows did not remove it: a folder with something in it, or one
    /// that a process has as its current folder.
    Kept,
}

/// Removes what is at `path` if Windows says it is `id`, through the handle it said so on.
fn remove_if(path: &Path, id: Id) -> Removal {
    let file = match open_to_delete(path) {
        Ok(file) => file,
        Err(e) if e.kind() == ErrorKind::NotFound => return Removal::NotThere,
        Err(_) => return Removal::Kept,
    };
    if id_of(&file) != id {
        return Removal::NotThere;
    }
    let delete = FILE_DISPOSITION_INFO { DeleteFile: true };
    // SAFETY: a valid handle opened with DELETE, and a buffer of this information class's size.
    let set = unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileDispositionInfo,
            (&raw const delete).cast(),
            size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    };
    // Deleted as the handle closes.
    if set == 0 {
        Removal::Kept
    } else {
        Removal::Removed
    }
}

/// A folder of a test's own, new and empty when made, and the files the test made in it: they
/// are removed when this is dropped (`remove_if`). Dropped also when the test fails by a panic;
/// a test binary that ends at once (`std::process::exit`) leaves them, with the pid that made
/// them in the folder's name (round 24 of the PR #64 review, finding 264).
pub struct Own {
    pub dir: PathBuf,
    dir_id: Id,
    files: Vec<(PathBuf, Id)>,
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

    /// The folder `dir`, made new; None if something is there already. Which folder it is, is
    /// read right after Windows made it: Windows makes a folder without a handle on it.
    fn at(dir: &Path) -> Option<Self> {
        match std::fs::create_dir(dir) {
            Ok(()) => {}
            Err(e) if e.kind() == ErrorKind::AlreadyExists => return None,
            Err(e) => panic!("cannot make {}: {e}", dir.display()),
        }
        let opened = open_to_delete(dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
        Some(Self {
            dir: dir.to_path_buf(),
            dir_id: id_of(&opened),
            files: Vec::new(),
        })
    }

    /// Makes the file `name` in the folder, new, with `contents`. A file there already, of
    /// anyone else, is not written over: the test fails.
    pub fn make(&mut self, name: &str, contents: &[u8]) {
        let path = self.dir.join(name);
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .unwrap_or_else(|e| panic!("cannot make {}: {e}", path.display()));
        self.files.push((path, id_of(&file)));
        file.write_all(contents).unwrap();
    }
}

impl Drop for Own {
    /// Removes the files the test made, then the folder if nothing else is in it. A shell of
    /// the test that was just ended may hold the folder a moment longer, as its current folder:
    /// while the folder is empty, this tries again for up to five seconds.
    fn drop(&mut self) {
        for (path, id) in &self.files {
            remove_if(path, *id);
        }
        for _ in 0..100 {
            if remove_if(&self.dir, self.dir_id) != Removal::Kept {
                return;
            }
            let empty = std::fs::read_dir(&self.dir).is_ok_and(|mut list| list.next().is_none());
            if !empty {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

/// A folder there already, with a file the test did not make, is left as it is, file and all
/// (round 23, finding 250). So are a file and a folder that took the name of the test's own
/// (round 24, finding 259).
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

    // A file of another's in place of the test's own: it stays, and so does the folder.
    let mut ours = Own::new(name);
    ours.make(MARK, b"");
    let file = ours.dir.join(MARK);
    std::fs::remove_file(&file).unwrap();
    let mut another = Own {
        dir: ours.dir.clone(),
        dir_id: ours.dir_id,
        files: Vec::new(),
    };
    another.make(MARK, b"another's");
    drop(ours);
    assert_eq!(std::fs::read(&file).unwrap(), b"another's");
    drop(another);
    assert!(!file.exists());

    // A folder of another's in place of the test's own: it stays.
    let ours = Own::new(name);
    let moved = Own {
        dir: ours.dir.with_extension("moved"),
        dir_id: ours.dir_id,
        files: Vec::new(),
    };
    std::fs::rename(&ours.dir, &moved.dir).unwrap();
    let another = Own::at(&ours.dir).unwrap();
    drop(ours);
    assert!(another.dir.exists(), "a folder of another's was removed");
    drop((another, moved));
}
