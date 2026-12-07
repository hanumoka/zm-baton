//! The files and folders of the PowerShell history test (`powershell_history.rs`): each made
//! new by one call, held while the shells write it, and removed only through a handle opened
//! from the one that made it.

use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::path::{Component, Path, PathBuf, Prefix};

use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_TAG_INFO,
    FILE_DISPOSITION_INFO, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_FLAG_POSIX_SEMANTICS, FILE_NAME_NORMALIZED, FILE_READ_ATTRIBUTES, FILE_READ_DATA,
    FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_STANDARD_INFO,
    FILE_WRITE_ATTRIBUTES, FILE_WRITE_DATA, FileAttributeTagInfo, FileDispositionInfo,
    FileStandardInfo, GetFileInformationByHandleEx, GetFinalPathNameByHandleW, MoveFileExW,
    ReOpenFile, SetFileInformationByHandle, VOLUME_NAME_DOS,
};
use windows_sys::Win32::System::IO::DeviceIoControl;

const SHARE_ALL: u32 = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;

/// Where a run's files are: in a folder, each name after a prefix of the run's own.
pub struct Files {
    pub prefix: PathBuf,
}

impl Files {
    pub fn path(&self, name: &str) -> PathBuf {
        let mut path = self.prefix.clone().into_os_string();
        path.push(name);
        PathBuf::from(path)
    }
}

/// How the run holds a file it made. Each handle may read the file's data, which is what
/// makes Windows keep its share mode: a handle that may only read attributes does not stop a
/// rename.
#[derive(Clone, Copy)]
pub enum Hold {
    /// The shells may read and write the file by its name, and nobody may rename or remove it
    /// while it is held (round 13 of the PR #64 review, finding 158).
    InPlace,
    /// It may also be renamed or removed: for the test of the clean-up, which moves one away.
    Movable,
}

impl Hold {
    fn share(self) -> u32 {
        match self {
            Self::InPlace => FILE_SHARE_READ | FILE_SHARE_WRITE,
            Self::Movable => SHARE_ALL,
        }
    }
}

/// A file the run made: its name then, the handle the call that made it returned, and a
/// handle opened from that one, not by a name, that may only read its attributes. The second
/// handle is the file the run made until the file is removed, under whatever name it has
/// then, so no file is taken for it by a name or an identifier (round 14 of the PR #64
/// review, finding 169). It may only read attributes, so it stops nobody.
pub struct Made {
    pub path: PathBuf,
    pub held: File,
    kept: File,
}

impl Made {
    /// The file `held`, made at `path` by the call that opened `held`.
    pub fn new(path: PathBuf, held: File) -> io::Result<Self> {
        let kept = keep(&held)?;
        Ok(Self { path, held, kept })
    }
}

/// A handle to `file`, opened from it, that may only read its attributes.
pub fn keep(file: &File) -> io::Result<File> {
    reopen(file, FILE_READ_ATTRIBUTES)
}

/// Opens `file` again with `access`, from its handle and not by a name; a link is not
/// followed, so the handle is to the same file. (Windows opens no folder this way: measured on
/// Windows 11 build 26300, it refused every folder handle with error 5.)
fn reopen(file: &File, access: u32) -> io::Result<File> {
    // SAFETY: an open handle; the new handle belongs to the `File` made from it.
    let handle = unsafe {
        ReOpenFile(
            file.as_raw_handle(),
            access,
            SHARE_ALL,
            FILE_FLAG_OPEN_REPARSE_POINT,
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a handle just opened, owned by nothing else.
    Ok(unsafe { File::from_raw_handle(handle) })
}

/// Why `make` made no files: what happened, and the file it made and left, if there is one.
#[derive(Debug)]
pub struct NotMade {
    pub why: String,
    pub left: Option<PathBuf>,
}

/// Makes each of `names` new and empty in `folder`, under a prefix of the run's own (`label`
/// and a number), and holds it as `hold` says.
pub fn make(
    folder: &Path,
    label: &str,
    names: &[&str],
    hold: Hold,
) -> Result<(Files, Vec<Made>), NotMade> {
    make_with(folder, label, names, hold, |file, _| keep(file))
}

/// `make`, with `keep` opening the second handle to the file of each name (its number in
/// `names`).
/// 1. A name that is taken leaves that file as it is: the files made under that prefix are
///    removed, and the next number is tried.
/// 2. If the second handle to a file it made cannot be opened, the files made before it are
///    removed, and that file is left and named, and nothing more is made (round 14 of the
///    PR #64 review, finding 173). It returns; it does not panic.
pub fn make_with(
    folder: &Path,
    label: &str,
    names: &[&str],
    hold: Hold,
    keep: impl Fn(&File, usize) -> io::Result<File>,
) -> Result<(Files, Vec<Made>), NotMade> {
    'prefixes: for n in 0..100 {
        let files = Files {
            prefix: folder.join(format!("timo-history-{}-{label}-{n}-", std::process::id())),
        };
        let mut made = Vec::new();
        for (number, name) in names.iter().enumerate() {
            let path = files.path(name);
            let opened = OpenOptions::new()
                .write(true)
                .create_new(true)
                .access_mode(FILE_READ_DATA | FILE_READ_ATTRIBUTES)
                .share_mode(hold.share())
                .open(&path);
            let held = match opened {
                Ok(held) => held,
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                    clean(made);
                    continue 'prefixes;
                }
                Err(e) => {
                    let left = clean(made);
                    let why = format!("cannot make {} new: {e}{}", path.display(), said(&left));
                    return Err(NotMade { why, left: None });
                }
            };
            match keep(&held, number) {
                Ok(kept) => made.push(Made { path, held, kept }),
                Err(e) => {
                    drop(held);
                    let left = clean(made);
                    let why = format!(
                        "left {}: it was made, but no handle to remove it by could be opened ({e}){}",
                        path.display(),
                        said(&left)
                    );
                    return Err(NotMade {
                        why,
                        left: Some(path),
                    });
                }
            }
        }
        return Ok((files, made));
    }
    Err(NotMade {
        why: format!("no new names for {label}"),
        left: None,
    })
}

fn said(left: &[String]) -> String {
    left.iter().map(|line| format!("; {line}")).collect()
}

/// Marks the file `kept` is for removal, through a handle opened from it that may remove it.
/// It goes when the last handle to it is closed. What was removed already, by the run or by
/// anyone else, is not there to leave: that is no error.
fn remove_through(kept: &File) -> io::Result<()> {
    match reopen(kept, DELETE).and_then(|removing| mark_removed(&removing)) {
        Err(_) if removed(kept) => Ok(()),
        marked => marked,
    }
}

/// Marks what `handle` is for removal; `handle` must be one that may remove it. A folder must be
/// empty. A link is removed, not what it leads to.
fn mark_removed(handle: &File) -> io::Result<()> {
    let delete = FILE_DISPOSITION_INFO { DeleteFile: true };
    // SAFETY: an open handle that may delete, and the struct the class names.
    let set = unsafe {
        SetFileInformationByHandle(
            handle.as_raw_handle(),
            FileDispositionInfo,
            (&delete as *const FILE_DISPOSITION_INFO).cast(),
            size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    };
    if set == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Whether Windows says that `file` is being removed already. A file someone removed by its
/// name is: Windows took its name away at once and keeps it, with no name, until the last
/// handle to it is closed (measured on Windows 11 build 26300: no links, removal pending, under
/// `C:\$Extend\$Deleted`); it can be neither opened again nor marked for removal.
fn removed(file: &File) -> bool {
    let mut info = FILE_STANDARD_INFO {
        AllocationSize: 0,
        EndOfFile: 0,
        NumberOfLinks: 0,
        DeletePending: false,
        Directory: false,
    };
    // SAFETY: an open handle, and a struct of the size the class writes.
    let got = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileStandardInfo,
            (&mut info as *mut FILE_STANDARD_INFO).cast(),
            size_of::<FILE_STANDARD_INFO>() as u32,
        )
    };
    got != 0 && info.DeletePending
}

/// Removes the file the run made, under whatever name it has now. The run's handle, which may
/// not let anyone remove the file, is let go of first.
pub fn remove(made: Made) -> io::Result<()> {
    drop(made.held);
    remove_through(&made.kept)
}

/// Removes the file `kept` is a handle to (`keep`), under whatever name it has now.
pub fn remove_kept(kept: File) -> io::Result<()> {
    remove_through(&kept)
}

/// Removes the files the run made, and says what was left and why.
pub fn clean(made: Vec<Made>) -> Vec<String> {
    let mut left = Vec::new();
    for made in made {
        let path = made.path.clone();
        if let Err(e) = remove(made) {
            left.push(format!("left {} ({e})", path.display()));
        }
    }
    for line in &left {
        println!("{line}");
    }
    left
}

/// Gives `from` the name `to`, only if nothing has that name.
pub fn move_new(from: &Path, to: &Path) -> io::Result<()> {
    let (from, to) = (wide(from), wide(to));
    // SAFETY: two NUL-terminated paths; no flag, so an existing name is not replaced.
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain(Some(0)).collect()
}

/// The path Windows gives for an open handle: every link on the way followed, each name as
/// the folder has it.
fn final_path(file: &File) -> io::Result<PathBuf> {
    let mut buf = vec![0u16; 512];
    loop {
        // SAFETY: an open handle, and a buffer of the length given.
        let n = unsafe {
            GetFinalPathNameByHandleW(
                file.as_raw_handle(),
                buf.as_mut_ptr(),
                buf.len() as u32,
                FILE_NAME_NORMALIZED | VOLUME_NAME_DOS,
            )
        } as usize;
        if n == 0 {
            return Err(io::Error::last_os_error());
        }
        if n < buf.len() {
            buf.truncate(n);
            return Ok(PathBuf::from(OsString::from_wide(&buf)));
        }
        // Too short: `n` is the length it needs.
        buf.resize(n, 0);
    }
}

/// `\\?\C:\…` as `C:\…`; any other kind of path (a network share, a volume with no drive
/// letter) is none.
fn on_a_drive(full: &Path) -> Option<PathBuf> {
    let mut parts = full.components();
    let Some(Component::Prefix(prefix)) = parts.next() else {
        return None;
    };
    let Prefix::VerbatimDisk(letter) = prefix.kind() else {
        return None;
    };
    let mut path = PathBuf::from(format!("{}:\\", char::from(letter)));
    for part in parts {
        match part {
            Component::RootDir => {}
            Component::Normal(name) => path.push(name),
            _ => return None,
        }
    }
    Some(path)
}

/// The folder `path` names, by a path with no link in it: the path Windows gives for a handle
/// opened by `path`, which follows each link on the way (round 14 of the PR #64 review,
/// finding 168). Only a folder on a drive letter is taken: one on a network share or on a
/// volume with no drive letter is refused.
pub fn real_folder(path: &Path) -> io::Result<PathBuf> {
    let folder = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .share_mode(SHARE_ALL)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)?;
    let full = final_path(&folder)?;
    on_a_drive(&full).ok_or_else(|| {
        io::Error::other(format!(
            "{} is reached as {}, not on a drive letter",
            path.display(),
            full.display()
        ))
    })
}

/// Checks that the path of each file in `made` leads to that file, and goes on leading to it
/// while the run holds the files (round 14 of the PR #64 review, finding 168):
/// 1. The path Windows gives for the run's handle is the file's path: the file is there, by
///    that name, in those folders.
/// 2. No folder on that path, from the drive's root down, is a link (`no_link_above`). So
///    the path leads through those folders and no others.
///
/// While the run holds a file, Windows renames none of the folders above it (error 5), and
/// makes none of them a junction, as they are not empty (error 145): the stand-in test of the
/// path checks both. A symbolic link needs a privilege a user does not have by default (on
/// Windows 11 build 26300, PowerShell could not make one without it). What a drive letter
/// names is not checked: a drive letter defined again is outside this test.
pub fn fixed(made: &[Made]) -> io::Result<()> {
    for made in made {
        let full = final_path(&made.held)?;
        if on_a_drive(&full).as_deref() != Some(made.path.as_path()) {
            return Err(io::Error::other(format!(
                "{} is at {}",
                made.path.display(),
                full.display()
            )));
        }
        no_link_above(&made.path)?;
    }
    Ok(())
}

/// Fails if a folder above `path`, up to its root, is a link: opened without following it, a
/// reparse point whose tag says that it names another place (a junction, a symbolic link, a
/// volume mount point). A folder that is another kind of reparse point (a cloud file's, for
/// one) leads to itself and passes.
pub fn no_link_above(path: &Path) -> io::Result<()> {
    /// The bit of a reparse tag that says it names another place (`IsReparseTagNameSurrogate`).
    const NAMES_ANOTHER_PLACE: u32 = 0x2000_0000;
    for folder in path.ancestors().skip(1) {
        let opened = OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES)
            .share_mode(SHARE_ALL)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(folder)?;
        let mut info = FILE_ATTRIBUTE_TAG_INFO {
            FileAttributes: 0,
            ReparseTag: 0,
        };
        // SAFETY: an open handle, and a struct of the size the class writes.
        let got = unsafe {
            GetFileInformationByHandleEx(
                opened.as_raw_handle(),
                FileAttributeTagInfo,
                (&mut info as *mut FILE_ATTRIBUTE_TAG_INFO).cast(),
                size_of::<FILE_ATTRIBUTE_TAG_INFO>() as u32,
            )
        };
        if got == 0 {
            return Err(io::Error::last_os_error());
        }
        if info.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
            && info.ReparseTag & NAMES_ANOTHER_PLACE != 0
        {
            return Err(io::Error::other(format!(
                "{} is a link (reparse tag {:#010x})",
                folder.display(),
                info.ReparseTag
            )));
        }
    }
    Ok(())
}

/// A folder the test made, and the handle the call that made it returned. The handle may make
/// it a junction and remove it, and lets anyone else open it for anything.
pub struct Folder {
    pub path: PathBuf,
    handle: File,
}

/// Makes the folder `path` new and opens it, in one call: `CreateFileW` with the folder
/// attribute, `FILE_FLAG_POSIX_SEMANTICS` and `FILE_FLAG_BACKUP_SEMANTICS` makes a folder
/// (measured on Windows 11 build 26300), and fails on a name that is taken. What it made is
/// checked to be a folder; if it is not, it is removed and the call fails.
pub fn make_folder(path: &Path) -> io::Result<Folder> {
    let handle = OpenOptions::new()
        .write(true)
        .create_new(true)
        .access_mode(FILE_READ_ATTRIBUTES | FILE_WRITE_ATTRIBUTES | FILE_WRITE_DATA | DELETE)
        .share_mode(SHARE_ALL)
        .attributes(FILE_ATTRIBUTE_DIRECTORY)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_POSIX_SEMANTICS)
        .open(path)?;
    if !handle.metadata()?.is_dir() {
        let _ = mark_removed(&handle);
        return Err(io::Error::other(format!(
            "{} was made a file, not a folder",
            path.display()
        )));
    }
    Ok(Folder {
        path: path.to_owned(),
        handle,
    })
}

/// Removes the folder the test made, under whatever name it has now. It must be empty. If it
/// is a junction, the junction is removed and not the folder it leads to.
pub fn remove_folder(folder: Folder) -> io::Result<()> {
    mark_removed(&folder.handle)
}

/// Makes `link`, a folder the test made, a junction to `target`; if it is one, it leads to
/// `target` instead, through the handle that made it, so this is the folder the test made.
/// Windows refuses a folder that is not empty (error 145).
pub fn point(link: &Folder, target: &Path) -> io::Result<()> {
    /// `FSCTL_SET_REPARSE_POINT`.
    const SET_REPARSE_POINT: u32 = 0x0009_00a4;
    /// `IO_REPARSE_TAG_MOUNT_POINT`: a junction.
    const JUNCTION: u32 = 0xa000_0003;
    let name: Vec<u16> = OsString::from(format!(r"\??\{}", target.display()))
        .encode_wide()
        .collect();
    let name_bytes = u16::try_from(name.len() * 2).map_err(io::Error::other)?;
    // The substitute name and an empty print name, each ended by a NUL.
    let data_len = 8 + name_bytes + 2 + 2;
    let mut buffer = Vec::with_capacity(8 + usize::from(data_len));
    buffer.extend_from_slice(&JUNCTION.to_le_bytes());
    buffer.extend_from_slice(&data_len.to_le_bytes());
    buffer.extend_from_slice(&0u16.to_le_bytes());
    // Substitute name at 0, print name after its NUL.
    for field in [0, name_bytes, name_bytes + 2, 0] {
        buffer.extend_from_slice(&field.to_le_bytes());
    }
    for unit in name.iter().chain([&0, &0]) {
        buffer.extend_from_slice(&unit.to_le_bytes());
    }
    let mut returned = 0u32;
    // SAFETY: an open handle, and a buffer of the length given; no output.
    let set = unsafe {
        DeviceIoControl(
            link.handle.as_raw_handle(),
            SET_REPARSE_POINT,
            buffer.as_ptr().cast(),
            buffer.len() as u32,
            std::ptr::null_mut(),
            0,
            &mut returned,
            std::ptr::null_mut(),
        )
    };
    if set == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
