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
//! The checks, the removal of a left socket, the bind and the permission change each look the
//! path up again. Between them only this user or root can change that path, so a race there
//! is with this user's own processes, which DEC-0290 1 trusts.
//!
//! A core holds a lock on a file in that folder for as long as it listens. Binding:
//! 1. Take the lock. If another core holds it, that core is running: stop.
//! 2. If a socket file is there, connect to it. If a core answers, it is running (one that
//!    started before the lock file it holds was replaced): stop, and leave its socket alone.
//!    If nothing listens, it was left by a core that ended: remove it. Anything else there is
//!    left alone and binding stops.
//! 3. Create the socket and allow only this user.

use std::fs;
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use tokio::net::{UnixListener, UnixStream};

use crate::endpoint::{BindError, BoxConn, ConnectError};

/// How long binding waits for a core behind a socket file that is there.
const PROBE_WAIT: Duration = Duration::from_secs(2);

#[derive(Debug, Clone)]
pub struct Endpoint {
    dir: PathBuf,
    socket: PathBuf,
    lock: PathBuf,
    /// A folder made for one test, removed by `remove_test_folder`.
    test: bool,
}

fn uid() -> u32 {
    // SAFETY: getuid has no preconditions and cannot fail.
    unsafe { libc::getuid() }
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

impl Endpoint {
    /// The core's endpoint, or with a test name one in a folder made new for it, so a test
    /// never touches the real folder or another test's files.
    pub fn new(test_name: Option<&str>) -> io::Result<Self> {
        let base = temp_base()?;
        let Some(name) = test_name else {
            return Ok(Self::at(base.join(format!("timo-{}", uid())), "core"));
        };
        loop {
            let n = TEST_FOLDERS.fetch_add(1, Ordering::Relaxed);
            let dir = base.join(format!("timo-test-{}-{}-{n}", uid(), std::process::id()));
            match fs::DirBuilder::new().mode(0o700).create(&dir) {
                Ok(()) => {
                    return Ok(Self {
                        test: true,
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
            test: false,
        }
    }

    pub fn describe(&self) -> String {
        self.socket.display().to_string()
    }

    /// Removes the folder `new` made for a test, with what is in it. Nothing else.
    pub fn remove_test_folder(&self) {
        if self.test {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }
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

/// Checks the folder and those above it; creates the folder if it is not there.
fn private_dir(dir: &Path) -> Result<(), BindError> {
    if let Some(why) = ancestors_not_safe(dir) {
        return Err(BindError::NotPrivate(why));
    }
    match fs::DirBuilder::new().mode(0o700).create(dir) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e.into()),
    }
    let meta = fs::symlink_metadata(dir)?;
    match not_private(dir, &meta) {
        Some(why) => Err(BindError::NotPrivate(why)),
        None => Ok(()),
    }
}

/// Takes the lock that only one core can hold. AlreadyRunning if another core holds it.
fn take_lock(path: &Path) -> Result<fs::File, BindError> {
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
        .open(path)?;
    // Checked on the open file, so it is the one that was opened.
    let meta = file.metadata()?;
    if !meta.file_type().is_file() || meta.uid() != uid() {
        return Err(BindError::NotPrivate(format!(
            "{} is not a file of this user",
            path.display()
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

/// Removes a socket file left by a core that ended. AlreadyRunning if a core answers on it.
async fn clear_socket(socket: &Path) -> Result<(), BindError> {
    match fs::symlink_metadata(socket) {
        Ok(meta) if meta.file_type().is_socket() && meta.uid() == uid() => {}
        Ok(_) => {
            return Err(BindError::NotPrivate(format!(
                "{} is not a socket of this user; it is left as it is",
                socket.display()
            )));
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
    }
    match tokio::time::timeout(PROBE_WAIT, UnixStream::connect(socket)).await {
        Ok(Ok(_)) => Err(BindError::AlreadyRunning),
        Ok(Err(e)) if e.kind() == io::ErrorKind::ConnectionRefused => {
            fs::remove_file(socket)?;
            Ok(())
        }
        Ok(Err(e)) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Ok(Err(e)) => Err(e.into()),
        // Something holds it and does not answer: it is not taken as left.
        Err(_) => Err(BindError::AlreadyRunning),
    }
}

pub struct Listener {
    listener: UnixListener,
    /// Held while the core listens; released when the core ends, however it ends.
    _lock: fs::File,
}

impl Listener {
    pub async fn bind(endpoint: &Endpoint) -> Result<Self, BindError> {
        private_dir(&endpoint.dir)?;
        let lock = take_lock(&endpoint.lock)?;
        clear_socket(&endpoint.socket).await?;
        let listener = UnixListener::bind(&endpoint.socket)?;
        fs::set_permissions(&endpoint.socket, fs::Permissions::from_mode(0o600))?;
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
mod tests {
    use super::*;

    /// A folder made new for this test under the temp folder; removed at the end. The tests
    /// never remove a folder they did not make.
    fn fresh_dir() -> PathBuf {
        let endpoint = Endpoint::new(Some("unit")).unwrap();
        assert!(endpoint.test);
        endpoint.dir
    }

    fn endpoint_in(base: &Path) -> Endpoint {
        Endpoint::at(base.join("timo"), "t")
    }

    #[test]
    fn a_folder_others_can_enter_is_refused() {
        let dir = fresh_dir();
        let meta = fs::symlink_metadata(&dir).unwrap();
        assert_eq!(not_private(&dir, &meta), None);

        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
        let meta = fs::symlink_metadata(&dir).unwrap();
        assert!(not_private(&dir, &meta).unwrap().contains("755"));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_symlink_in_place_of_the_folder_is_refused() {
        let base = fresh_dir();
        let target = base.join("target");
        fs::DirBuilder::new().mode(0o700).create(&target).unwrap();
        let link = base.join("link");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let meta = fs::symlink_metadata(&link).unwrap();
        assert!(not_private(&link, &meta).unwrap().contains("not a folder"));
        // A link anywhere above the folder is refused too.
        let inside = link.join("timo");
        assert!(
            ancestors_not_safe(&inside)
                .unwrap()
                .contains("not a folder")
        );
        fs::remove_dir_all(&base).unwrap();
    }

    #[tokio::test]
    async fn a_second_core_is_refused_and_a_left_socket_is_replaced() {
        let base = fresh_dir();
        let endpoint = endpoint_in(&base);
        let first = Listener::bind(&endpoint).await.unwrap();
        assert!(matches!(
            Listener::bind(&endpoint).await,
            Err(BindError::AlreadyRunning)
        ));
        // The socket file stays when a core ends without cleaning up.
        drop(first);
        assert!(endpoint.socket.exists());
        let second = Listener::bind(&endpoint).await.unwrap();
        drop(second);
        fs::remove_dir_all(&base).unwrap();
    }

    #[tokio::test]
    async fn a_running_core_keeps_its_socket_when_its_lock_file_was_replaced() {
        let base = fresh_dir();
        let endpoint = endpoint_in(&base);
        let first = Listener::bind(&endpoint).await.unwrap();
        // The lock file is removed and made again: a new core can take the new one.
        fs::remove_file(&endpoint.lock).unwrap();
        assert!(matches!(
            Listener::bind(&endpoint).await,
            Err(BindError::AlreadyRunning)
        ));
        assert!(endpoint.socket.exists(), "the running core's socket stays");
        let (conn, _) = connect(&endpoint).await.unwrap();
        drop(conn);
        drop(first);
        fs::remove_dir_all(&base).unwrap();
    }

    #[tokio::test]
    async fn a_file_that_is_not_a_socket_is_left_alone() {
        let base = fresh_dir();
        let endpoint = endpoint_in(&base);
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&endpoint.dir)
            .unwrap();
        fs::write(&endpoint.socket, b"keep me").unwrap();
        assert!(matches!(
            Listener::bind(&endpoint).await,
            Err(BindError::NotPrivate(_))
        ));
        assert_eq!(fs::read(&endpoint.socket).unwrap(), b"keep me");
        fs::remove_dir_all(&base).unwrap();
    }

    #[tokio::test]
    async fn a_lock_that_is_a_link_is_refused() {
        let base = fresh_dir();
        let endpoint = endpoint_in(&base);
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&endpoint.dir)
            .unwrap();
        let elsewhere = base.join("elsewhere");
        fs::write(&elsewhere, b"").unwrap();
        std::os::unix::fs::symlink(&elsewhere, &endpoint.lock).unwrap();
        assert!(Listener::bind(&endpoint).await.is_err());
        fs::remove_dir_all(&base).unwrap();
    }

    #[tokio::test]
    async fn a_folder_in_a_place_others_may_change_is_refused() {
        let base = fresh_dir();
        fs::set_permissions(&base, fs::Permissions::from_mode(0o777)).unwrap();
        let endpoint = endpoint_in(&base);
        assert!(matches!(
            Listener::bind(&endpoint).await,
            Err(BindError::NotPrivate(_))
        ));
        assert!(!endpoint.dir.exists(), "nothing is made there");
        fs::set_permissions(&base, fs::Permissions::from_mode(0o1777)).unwrap();
        let listener = Listener::bind(&endpoint).await.unwrap();
        drop(listener);
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn test_folders_are_new_and_only_they_are_removed() {
        let a = Endpoint::new(Some("x")).unwrap();
        let b = Endpoint::new(Some("x")).unwrap();
        assert_ne!(a.dir, b.dir);
        a.remove_test_folder();
        assert!(!a.dir.exists());
        assert!(b.dir.exists());
        b.remove_test_folder();
        let real = Endpoint::new(None).unwrap();
        assert!(!real.test, "the real folder is never removed by a test");
    }
}
