//! macOS and other Unix: a Unix socket inside a folder only this user can enter.
//!
//! The folder is `$TMPDIR/timo-<uid>` (macOS gives every user a private `$TMPDIR`), or
//! `/tmp/timo-<uid>` without one, with every symbolic link in that path resolved first. Both
//! sides use it only if:
//! - it is a real folder owned by this user with no access for group or others;
//! - every folder above it, up to `/`, is a real folder that belongs to this user or to root
//!   and that others cannot write in, unless the sticky bit keeps them to their own entries
//!   (as in /tmp). Then no other user can rename or replace anything on the way to it.
//!
//! Binding opens the folder once, checks it on that open folder, and looks every name up
//! through it (`Folder`), not by its path again. Only binding and connecting a socket take a
//! path, as the OS requires.
//!
//! Binding removes no file. Nothing can make sure that a file removed by name is the one that
//! was checked, while other processes of this user may change the folder. So a socket left
//! by a core that ended is moved to a new name, at once and only if that name is free, and
//! kept there if it is the same file (device and inode); anything else goes back to its name
//! (`Folder::set_aside`). Each such socket stays as a name starting with `.t-` until the
//! folder is cleaned (hardening backlog H-134).
//!
//! A core holds a lock on a file in that folder for as long as it listens. Binding:
//! 1. Take the lock. If another core holds it, that core is running: stop.
//! 2. If a socket file is there, connect to it by its path. If a core answers, it is running
//!    (one that started before the lock file it holds was replaced): stop, and leave its
//!    socket alone. If nothing listens, and the path still led to the same folder and the
//!    same socket before and after the connection, it was left by a core that ended: move it
//!    aside, as above. Anything else there is left alone and binding stops.
//! 3. Make the socket under a new name, allow only this user on it, check it, and move it to
//!    its own name only if that name is free. So the socket at that name is the one made
//!    here, and it was never open to others. If any of this fails, the socket made is left
//!    under its new name, and the error names it.
//!
//! A test endpoint has a folder made for it. It records the files binding made there, and
//! where binding moved one of them; a file it did not make stays wherever binding moved it.
//! `remove_test_folder` removes only the recorded ones, each moved to a new name first and
//! removed only if it is the same file (`Folder::remove_if_same`), and then the folder if it
//! is empty. What remains is the moment between that check and the removal, in a folder made
//! new for one test.

use std::ffi::{CStr, CString, OsStr};
use std::fs;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use tokio::net::{UnixListener, UnixStream};

use crate::endpoint::{BindError, BoxConn, ConnectError};

/// How long binding waits for a core behind a socket file that is there.
const PROBE_WAIT: Duration = Duration::from_secs(2);
/// How many new names are tried when one is taken (`new_name`).
const NAME_TRIES: u32 = 8;

#[derive(Debug, Clone)]
pub struct Endpoint {
    dir: PathBuf,
    socket: PathBuf,
    lock: PathBuf,
    /// A folder made for one test, removed by `remove_test_folder`.
    test: Option<TestFolder>,
}

/// A folder `Endpoint::new` made for one test, and the files binding made in it.
#[derive(Debug, Clone)]
struct TestFolder {
    made: Made,
    /// Each file binding made there, by name, as it was made. Every copy of the endpoint
    /// shares it, so what a listener made through one copy is removed through another.
    files: Arc<Mutex<Vec<(CString, Made)>>>,
}

/// What the OS said a file was when it was made: it is that file while these match.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Made {
    dev: u64,
    ino: u64,
}

impl Made {
    fn of(meta: &fs::Metadata) -> Self {
        Self {
            dev: meta.dev(),
            ino: meta.ino(),
        }
    }

    /// From what `fstatat` read, with the casts `MetadataExt::dev` and `ino` make (the types
    /// differ between systems).
    #[allow(clippy::unnecessary_cast)]
    fn of_stat(st: &libc::stat) -> Self {
        Self {
            dev: st.st_dev as u64,
            ino: st.st_ino as u64,
        }
    }
}

fn uid() -> u32 {
    // SAFETY: getuid has no preconditions and cannot fail.
    unsafe { libc::getuid() }
}

fn lock<T>(shared: &Mutex<T>) -> MutexGuard<'_, T> {
    shared
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The temp folder with every symbolic link in its path resolved.
fn temp_base() -> io::Result<PathBuf> {
    let base = std::env::var_os("TMPDIR")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| PathBuf::from("/tmp"));
    fs::canonicalize(base)
}

/// Tells test folders of one process apart.
static TEST_FOLDERS: AtomicU32 = AtomicU32::new(0);
/// Tells the new names of one process apart.
static NEW_NAMES: AtomicU32 = AtomicU32::new(0);

/// A name for a file that only this process gives. Short, so a socket path with it stays
/// within the OS limit (104 bytes on macOS).
fn new_name() -> CString {
    let n = NEW_NAMES.fetch_add(1, Ordering::Relaxed);
    CString::new(format!(".t-{}-{n}", std::process::id())).expect("digits have no NUL")
}

impl Endpoint {
    /// The core's endpoint, or with a test name one in a folder made new for it, so a test
    /// never touches the real folder or another test's files. A test folder is made only in a
    /// place that passes the same checks as the real one (`ancestors_not_safe`).
    pub fn new(test_name: Option<&str>) -> io::Result<Self> {
        let base = temp_base()?;
        let Some(name) = test_name else {
            return Ok(Self::at(base.join(format!("timo-{}", uid())), "core"));
        };
        loop {
            let n = TEST_FOLDERS.fetch_add(1, Ordering::Relaxed);
            let dir = base.join(format!("timo-test-{}-{}-{n}", uid(), std::process::id()));
            if let Some(why) = ancestors_not_safe(&dir) {
                return Err(io::Error::new(io::ErrorKind::PermissionDenied, why));
            }
            match fs::DirBuilder::new().mode(0o700).create(&dir) {
                Ok(()) => {
                    let made = Made::of(&fs::symlink_metadata(&dir)?);
                    return Ok(Self {
                        test: Some(TestFolder {
                            made,
                            files: Arc::default(),
                        }),
                        ..Self::at(dir, &format!("test-{name}"))
                    });
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
        }
    }

    fn at(dir: PathBuf, name: &str) -> Self {
        Self {
            socket: dir.join(format!("{name}.sock")),
            lock: dir.join(format!("{name}.lock")),
            dir,
            test: None,
        }
    }

    pub fn describe(&self) -> String {
        self.socket.display().to_string()
    }

    /// Removes the folder `new` made for a test: each file binding made in it, if it is still
    /// that file, and then the folder if nothing else is in it. Nothing else, also if another
    /// folder took its path meanwhile.
    pub fn remove_test_folder(&self) {
        if let Some(test) = &self.test {
            let files = lock(&test.files).clone();
            let _ = remove_made(&self.dir, test.made, &files);
        }
    }

    /// Records a file binding made, if this is a test endpoint.
    fn made_file(&self, name: &CStr, made: Made) {
        if let Some(test) = &self.test {
            lock(&test.files).push((name.to_owned(), made));
        }
    }

    /// Records that binding moved `made` from `from` to `to`, if this is a test endpoint and
    /// binding made it: a file binding did not make is not the test's to remove, wherever
    /// it is moved.
    fn moved_file(&self, from: &CStr, to: &CStr, made: Made) {
        if let Some(test) = &self.test {
            let mut files = lock(&test.files);
            if files
                .iter()
                .any(|(name, file)| name.as_c_str() == from && *file == made)
            {
                files.push((to.to_owned(), made));
            }
        }
    }
}

/// Removes `files` from the folder `dir` if each is still the file that was made, and then
/// `dir` if it is empty, only while `dir` is the folder that was made. Removing a folder by
/// its path succeeds only if it is empty: a folder that took the path loses nothing.
fn remove_made(dir: &Path, made: Made, files: &[(CString, Made)]) -> io::Result<()> {
    let folder = Folder::open(dir)?;
    if folder.made()? != made {
        return Err(io::Error::other(format!(
            "{} is not the folder that was made",
            dir.display()
        )));
    }
    for (name, file) in files {
        folder.remove_if_same(name, *file)?;
    }
    fs::remove_dir(dir)
}

/// What `Folder::remove_if_same` and `Folder::set_aside` did.
#[derive(Debug, PartialEq, Eq)]
enum Removal {
    Removed,
    /// The file checked is kept under this new name.
    Aside(CString),
    /// Nothing had the name.
    Gone,
    /// Something else had the name; it is kept, as this says.
    Kept(String),
}

fn cvt(result: libc::c_int) -> io::Result<libc::c_int> {
    if result == -1 {
        Err(io::Error::last_os_error())
    } else {
        Ok(result)
    }
}

/// An open folder: names are looked up in it, not by its path again.
struct Folder {
    file: fs::File,
    path: PathBuf,
}

impl Folder {
    /// Opens the folder at `path`. A symbolic link or anything but a folder is refused.
    fn open(path: &Path) -> io::Result<Self> {
        let file = fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(path)?;
        Ok(Self {
            file,
            path: path.to_owned(),
        })
    }

    fn fd(&self) -> RawFd {
        self.file.as_raw_fd()
    }

    fn made(&self) -> io::Result<Made> {
        Ok(Made::of(&self.file.metadata()?))
    }

    fn path_of(&self, name: &CStr) -> PathBuf {
        self.path.join(OsStr::from_bytes(name.to_bytes()))
    }

    /// What has `name` now, without following a link.
    fn stat(&self, name: &CStr) -> io::Result<libc::stat> {
        // SAFETY: stat is plain data; zero is a valid value.
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        // SAFETY: a valid folder descriptor, a NUL-terminated name and a buffer to fill.
        cvt(unsafe {
            libc::fstatat(self.fd(), name.as_ptr(), &mut st, libc::AT_SYMLINK_NOFOLLOW)
        })?;
        Ok(st)
    }

    fn open_file(
        &self,
        name: &CStr,
        flags: libc::c_int,
        mode: libc::mode_t,
    ) -> io::Result<fs::File> {
        // SAFETY: a valid folder descriptor and a NUL-terminated name.
        let fd = cvt(unsafe {
            libc::openat(
                self.fd(),
                name.as_ptr(),
                flags | libc::O_CLOEXEC,
                libc::c_uint::from(mode),
            )
        })?;
        // SAFETY: a new descriptor that nothing else owns.
        Ok(unsafe { fs::File::from_raw_fd(fd) })
    }

    fn chmod(&self, name: &CStr, mode: libc::mode_t) -> io::Result<()> {
        // SAFETY: a valid folder descriptor and a NUL-terminated name.
        cvt(unsafe { libc::fchmodat(self.fd(), name.as_ptr(), mode, 0) })?;
        Ok(())
    }

    /// Gives `from` the name `to`, at once, only if nothing has that name.
    fn rename_exclusive(&self, from: &CStr, to: &CStr) -> io::Result<()> {
        rename_exclusive(self.fd(), from, to)
    }

    /// Whether the path of this folder still leads to it, and `name` in it is still the file
    /// `made`.
    fn still_has(&self, name: &CStr, made: Made) -> bool {
        let same_folder = Folder::open(&self.path)
            .and_then(|now| now.made())
            .is_ok_and(|now| self.made().is_ok_and(|was| now == was));
        same_folder && self.stat(name).is_ok_and(|st| Made::of_stat(&st) == made)
    }

    /// Moves `name` to a new name, at once and only if that name is free. None if nothing
    /// had `name`.
    fn move_aside(&self, name: &CStr) -> io::Result<Option<CString>> {
        let mut tries = 0;
        loop {
            let aside = new_name();
            match self.rename_exclusive(name, &aside) {
                Ok(()) => return Ok(Some(aside)),
                Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists && tries < NAME_TRIES => {
                    tries += 1;
                }
                Err(e) => return Err(e),
            }
        }
    }

    /// Puts what was moved to `aside` back to `name`, or, if that name was taken again
    /// meanwhile, leaves it under `aside`; either way it is kept.
    fn put_back(&self, aside: &CStr, name: &CStr, why: &str) -> Removal {
        let path = self.path_of(name);
        Removal::Kept(match self.rename_exclusive(aside, name) {
            Ok(()) => format!("{} {why}; it is left as it is", path.display()),
            Err(_) => format!(
                "{} {why}, and its name was taken again; what had it is kept as {}",
                path.display(),
                self.path_of(aside).display()
            ),
        })
    }

    /// Moves `name` out of the way if it is the file `made`, and keeps it under a new name
    /// (`Removal::Aside`): nothing is removed. Anything else is put back (`put_back`).
    fn set_aside(&self, name: &CStr, made: Made) -> io::Result<Removal> {
        let Some(aside) = self.move_aside(name)? else {
            return Ok(Removal::Gone);
        };
        if self.stat(&aside).is_ok_and(|st| Made::of_stat(&st) == made) {
            return Ok(Removal::Aside(aside));
        }
        Ok(self.put_back(&aside, name, "changed after it was checked"))
    }

    /// For a folder made for one test only: removes `name` if it is the file or empty folder
    /// `made`. It is moved to a new name first, so what is checked is what is removed;
    /// anything else, or a folder that is not empty, is put back (`put_back`).
    fn remove_if_same(&self, name: &CStr, made: Made) -> io::Result<Removal> {
        let Some(aside) = self.move_aside(name)? else {
            return Ok(Removal::Gone);
        };
        let st = match self.stat(&aside) {
            Ok(st) if Made::of_stat(&st) == made => st,
            _ => return Ok(self.put_back(&aside, name, "changed after it was checked")),
        };
        let flags = if st.st_mode & libc::S_IFMT == libc::S_IFDIR {
            libc::AT_REMOVEDIR
        } else {
            0
        };
        // SAFETY: a valid folder descriptor and a NUL-terminated name.
        match cvt(unsafe { libc::unlinkat(self.fd(), aside.as_ptr(), flags) }) {
            Ok(_) => Ok(Removal::Removed),
            Err(_) => Ok(self.put_back(&aside, name, "could not be removed")),
        }
    }
}

#[cfg(target_os = "macos")]
fn rename_exclusive(dir: RawFd, from: &CStr, to: &CStr) -> io::Result<()> {
    // SAFETY: a valid folder descriptor and NUL-terminated names.
    cvt(unsafe { libc::renameatx_np(dir, from.as_ptr(), dir, to.as_ptr(), libc::RENAME_EXCL) })?;
    Ok(())
}

#[cfg(target_os = "linux")]
fn rename_exclusive(dir: RawFd, from: &CStr, to: &CStr) -> io::Result<()> {
    // SAFETY: a valid folder descriptor and NUL-terminated names.
    cvt(unsafe { libc::renameat2(dir, from.as_ptr(), dir, to.as_ptr(), libc::RENAME_NOREPLACE) })?;
    Ok(())
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn rename_exclusive(_: RawFd, _: &CStr, _: &CStr) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "this OS cannot rename a file only if the new name is free",
    ))
}

fn is_socket(st: &libc::stat) -> bool {
    st.st_mode & libc::S_IFMT == libc::S_IFSOCK
}

/// The last part of `path`, for a lookup in its folder.
fn name_in(path: &Path) -> io::Result<CString> {
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::other(format!("{} has no file name", path.display())))?;
    Ok(CString::new(name.as_bytes())?)
}

/// Why the folder may not be used, or None if it is private to this user.
fn not_private(dir: &Path, meta: &fs::Metadata) -> Option<String> {
    if !meta.file_type().is_dir() {
        return Some(format!("{} is not a folder", dir.display()));
    }
    if meta.uid() != uid() {
        return Some(format!(
            "{} belongs to user id {}",
            dir.display(),
            meta.uid()
        ));
    }
    let mode = meta.mode() & 0o777;
    if mode & 0o077 != 0 {
        return Some(format!(
            "{} has permissions {mode:o}; only its owner may enter it",
            dir.display()
        ));
    }
    None
}

/// Why a folder above ours is not safe, or None. Each, up to `/`, must be a real folder
/// (not a symbolic link), belong to this user or to root, and not be writable by others
/// unless the sticky bit keeps them to their own entries.
fn ancestors_not_safe(dir: &Path) -> Option<String> {
    for folder in dir.ancestors().skip(1) {
        let meta = match fs::symlink_metadata(folder) {
            Ok(meta) => meta,
            Err(e) => return Some(format!("cannot read {}: {e}", folder.display())),
        };
        if !meta.file_type().is_dir() {
            return Some(format!("{} is not a folder", folder.display()));
        }
        if meta.uid() != uid() && meta.uid() != 0 {
            return Some(format!(
                "{} belongs to user id {}",
                folder.display(),
                meta.uid()
            ));
        }
        let mode = meta.mode();
        if mode & 0o022 != 0 && mode & 0o1000 == 0 {
            return Some(format!(
                "others may write in {} (permissions {:o}) without the sticky bit",
                folder.display(),
                mode & 0o7777
            ));
        }
    }
    None
}

/// Checks the folders above, creates the folder if it is not there, opens it, and checks it
/// on the open folder, which every name below is then looked up in.
fn private_dir(dir: &Path) -> Result<Folder, BindError> {
    if let Some(why) = ancestors_not_safe(dir) {
        return Err(BindError::NotPrivate(why));
    }
    match fs::DirBuilder::new().mode(0o700).create(dir) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e.into()),
    }
    let folder = match Folder::open(dir) {
        Ok(folder) => folder,
        Err(e) if matches!(e.raw_os_error(), Some(libc::ELOOP | libc::ENOTDIR)) => {
            return Err(BindError::NotPrivate(format!(
                "{} is not a folder",
                dir.display()
            )));
        }
        Err(e) => return Err(e.into()),
    };
    match not_private(dir, &folder.file.metadata()?) {
        Some(why) => Err(BindError::NotPrivate(why)),
        None => Ok(folder),
    }
}

/// Takes the lock that only one core can hold. AlreadyRunning if another core holds it.
fn take_lock(folder: &Folder, endpoint: &Endpoint) -> Result<fs::File, BindError> {
    let name = name_in(&endpoint.lock)?;
    let flags = libc::O_RDWR | libc::O_NOFOLLOW | libc::O_NONBLOCK;
    let file = match folder.open_file(&name, flags | libc::O_CREAT | libc::O_EXCL, 0o600) {
        Ok(file) => {
            endpoint.made_file(&name, Made::of(&file.metadata()?));
            file
        }
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => folder.open_file(&name, flags, 0)?,
        Err(e) => return Err(e.into()),
    };
    // Checked on the open file, so it is the one that was opened.
    let meta = file.metadata()?;
    if !meta.file_type().is_file() || meta.uid() != uid() {
        return Err(BindError::NotPrivate(format!(
            "{} is not a file of this user",
            endpoint.lock.display()
        )));
    }
    // SAFETY: a valid descriptor owned by `file`.
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        let e = io::Error::last_os_error();
        return Err(if e.raw_os_error() == Some(libc::EWOULDBLOCK) {
            BindError::AlreadyRunning
        } else {
            e.into()
        });
    }
    Ok(file)
}

/// Moves a socket file left by a core that ended out of the way (`Folder::set_aside`).
/// AlreadyRunning if a core answers on it. The OS connects only by path; its answer counts
/// only if the path led to the same folder and the name to the same socket both before and
/// after the connection. Otherwise nothing is moved.
async fn clear_socket(folder: &Folder, endpoint: &Endpoint) -> Result<(), BindError> {
    let socket = &endpoint.socket;
    let name = name_in(socket)?;
    let checked = match folder.stat(&name) {
        Ok(st) if is_socket(&st) && st.st_uid == uid() => Made::of_stat(&st),
        Ok(_) => {
            return Err(BindError::NotPrivate(format!(
                "{} is not a socket of this user; it is left as it is",
                socket.display()
            )));
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    let changed = || {
        BindError::NotPrivate(format!(
            "{} or its folder changed while it was checked; it is left as it is",
            socket.display()
        ))
    };
    if !folder.still_has(&name, checked) {
        return Err(changed());
    }
    let probe = tokio::time::timeout(PROBE_WAIT, UnixStream::connect(socket)).await;
    let same = folder.still_has(&name, checked);
    match probe {
        Ok(Ok(_)) => Err(BindError::AlreadyRunning),
        Ok(Err(e)) if e.kind() == io::ErrorKind::ConnectionRefused && same => {
            match folder.set_aside(&name, checked)? {
                Removal::Aside(aside) => {
                    endpoint.moved_file(&name, &aside, checked);
                    Ok(())
                }
                Removal::Gone => Ok(()),
                Removal::Kept(why) => Err(BindError::NotPrivate(why)),
                Removal::Removed => unreachable!("set_aside removes nothing"),
            }
        }
        Ok(Err(e)) if e.kind() == io::ErrorKind::ConnectionRefused => Err(changed()),
        Ok(Err(e)) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Ok(Err(e)) => Err(e.into()),
        // Something holds it and does not answer: it is not taken as left.
        Err(_) => Err(BindError::AlreadyRunning),
    }
}

/// Makes the socket under a new name, allows only this user on it, checks it, and gives it
/// its own name only if nothing has that name.
fn bind_socket(folder: &Folder, endpoint: &Endpoint) -> Result<UnixListener, BindError> {
    let name = name_in(&endpoint.socket)?;
    let mut tries = 0;
    let (temp, listener) = loop {
        let temp = new_name();
        match UnixListener::bind(folder.path_of(&temp)) {
            Ok(listener) => break (temp, listener),
            Err(e) if e.kind() == io::ErrorKind::AddrInUse && tries < NAME_TRIES => tries += 1,
            Err(e) => return Err(e.into()),
        }
    };
    // Looked up in the open folder: if the bind went elsewhere, it is not found here.
    let temp_path = folder.path_of(&temp);
    let checked = folder.chmod(&temp, 0o600).and_then(|()| folder.stat(&temp));
    let made = match checked {
        Ok(st) if is_socket(&st) && st.st_uid == uid() && st.st_mode & 0o077 == 0 => {
            Made::of_stat(&st)
        }
        result => {
            // Left under its new name (binding removes nothing), and named here.
            if let Ok(st) = &result
                && is_socket(st)
                && st.st_uid == uid()
            {
                endpoint.made_file(&temp, Made::of_stat(st));
            }
            return Err(BindError::NotPrivate(format!(
                "the socket made as {} could not be kept to this user, or changed before it \
                 was used; what has that name is left there",
                temp_path.display()
            )));
        }
    };
    endpoint.made_file(&temp, made);
    if let Err(e) = folder.rename_exclusive(&temp, &name) {
        return Err(if e.kind() == io::ErrorKind::AlreadyExists {
            BindError::NotPrivate(format!(
                "{} was taken while the socket was made; it is left as it is, and the socket \
                 made is left as {}",
                endpoint.socket.display(),
                temp_path.display()
            ))
        } else {
            io::Error::new(
                e.kind(),
                format!("{e}; the socket made is left as {}", temp_path.display()),
            )
            .into()
        });
    }
    endpoint.made_file(&name, made);
    Ok(listener)
}

pub struct Listener {
    listener: UnixListener,
    /// Held while the core listens; released when the core ends, however it ends.
    _lock: fs::File,
}

impl Listener {
    pub async fn bind(endpoint: &Endpoint) -> Result<Self, BindError> {
        let folder = private_dir(&endpoint.dir)?;
        let lock = take_lock(&folder, endpoint)?;
        clear_socket(&folder, endpoint).await?;
        let listener = bind_socket(&folder, endpoint)?;
        Ok(Self {
            listener,
            _lock: lock,
        })
    }

    pub async fn accept(&mut self) -> io::Result<BoxConn> {
        loop {
            let (stream, _) = self.listener.accept().await?;
            match stream.peer_cred() {
                Ok(cred) if cred.uid() == uid() => return Ok(Box::new(stream)),
                // Another user, or unknown: drop it and keep listening.
                _ => continue,
            }
        }
    }
}

pub async fn connect(endpoint: &Endpoint) -> Result<(BoxConn, Option<u32>), ConnectError> {
    let dir = &endpoint.dir;
    if let Some(why) = ancestors_not_safe(dir) {
        return Err(ConnectError::NotThisUser(why));
    }
    let meta = match fs::symlink_metadata(dir) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Err(ConnectError::NotRunning),
        Err(e) => return Err(e.into()),
    };
    if let Some(why) = not_private(dir, &meta) {
        return Err(ConnectError::NotThisUser(why));
    }
    let stream = match UnixStream::connect(&endpoint.socket).await {
        Ok(stream) => stream,
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
            ) =>
        {
            return Err(ConnectError::NotRunning);
        }
        Err(e) => return Err(e.into()),
    };
    let cred = stream.peer_cred()?;
    if cred.uid() != uid() {
        return Err(ConnectError::NotThisUser(format!(
            "the core runs as user id {}",
            cred.uid()
        )));
    }
    let pid = cred.pid().and_then(|pid| u32::try_from(pid).ok());
    Ok((Box::new(stream), pid))
}

#[cfg(test)]
mod tests;
