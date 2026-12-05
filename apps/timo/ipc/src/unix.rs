//! macOS and other Unix: a Unix socket inside a folder only this user can enter.
//!
//! The folder is `$TMPDIR/timo-<uid>` (macOS gives every user a private `$TMPDIR`), or
//! `/tmp/timo-<uid>` without one. It must be a real folder owned by this user with no
//! access for group or others, in a folder where no other user can rename or replace it;
//! otherwise neither side uses it.
//!
//! A core holds a lock on a file in that folder for as long as it listens. Binding:
//! 1. Take the lock. If another core holds it, that core is running: stop.
//! 2. With the lock, no core listens on the socket path. A socket file of this user left
//!    there by a core that ended is removed. Anything else there is left alone and binding
//!    stops.
//! 3. Create the socket and allow only this user.

use std::fs;
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use tokio::net::{UnixListener, UnixStream};

use crate::endpoint::{BindError, BoxConn, ConnectError};

#[derive(Debug, Clone)]
pub struct Endpoint {
    dir: PathBuf,
    socket: PathBuf,
    lock: PathBuf,
}

fn uid() -> u32 {
    // SAFETY: getuid has no preconditions and cannot fail.
    unsafe { libc::getuid() }
}

impl Endpoint {
    pub fn new(test_name: Option<&str>) -> io::Result<Self> {
        let base = std::env::var_os("TMPDIR")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| PathBuf::from("/tmp"));
        let name = match test_name {
            None => "core".to_string(),
            Some(name) => format!("test-{name}"),
        };
        Ok(Self::at(base.join(format!("timo-{}", uid())), &name))
    }

    fn at(dir: PathBuf, name: &str) -> Self {
        Self {
            socket: dir.join(format!("{name}.sock")),
            lock: dir.join(format!("{name}.lock")),
            dir,
        }
    }

    pub fn describe(&self) -> String {
        self.socket.display().to_string()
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

/// Why the folder that holds ours is not safe, or None. Another user must not be able to
/// rename or replace our folder in it: it must belong to this user or to root, and must not
/// be writable by others unless the sticky bit keeps them to their own entries (as in /tmp).
fn parent_not_safe(dir: &Path) -> Option<String> {
    let parent = dir.parent()?;
    let meta = match fs::metadata(parent) {
        Ok(meta) => meta,
        Err(e) => return Some(format!("cannot read {}: {e}", parent.display())),
    };
    if meta.uid() != uid() && meta.uid() != 0 {
        return Some(format!(
            "{} belongs to user id {}",
            parent.display(),
            meta.uid()
        ));
    }
    let mode = meta.mode();
    if mode & 0o022 != 0 && mode & 0o1000 == 0 {
        return Some(format!(
            "others may write in {} (permissions {:o}) without the sticky bit",
            parent.display(),
            mode & 0o7777
        ));
    }
    None
}

/// Takes the lock that only one core can hold. AlreadyRunning if another core holds it.
fn take_lock(path: &Path) -> Result<fs::File, BindError> {
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)?;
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

pub struct Listener {
    listener: UnixListener,
    /// Held while the core listens; released when the core ends, however it ends.
    _lock: fs::File,
}

impl Listener {
    pub async fn bind(endpoint: &Endpoint) -> Result<Self, BindError> {
        let dir = &endpoint.dir;
        if let Some(why) = parent_not_safe(dir) {
            return Err(BindError::NotPrivate(why));
        }
        let meta = match fs::symlink_metadata(dir) {
            Ok(meta) => meta,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                fs::DirBuilder::new().mode(0o700).create(dir)?;
                fs::symlink_metadata(dir)?
            }
            Err(e) => return Err(e.into()),
        };
        if let Some(why) = not_private(dir, &meta) {
            return Err(BindError::NotPrivate(why));
        }

        let lock = take_lock(&endpoint.lock)?;
        let socket = &endpoint.socket;
        match fs::symlink_metadata(socket) {
            // Left by a core that ended without cleaning up (DEC-0290 1).
            Ok(meta) if meta.file_type().is_socket() && meta.uid() == uid() => {
                fs::remove_file(socket)?;
            }
            Ok(_) => {
                return Err(BindError::NotPrivate(format!(
                    "{} is not a socket of this user; it is left as it is",
                    socket.display()
                )));
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        let listener = UnixListener::bind(socket)?;
        fs::set_permissions(socket, fs::Permissions::from_mode(0o600))?;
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
    if let Some(why) = parent_not_safe(dir) {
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

    /// A folder under the temp folder that did not exist before. The tests remove only
    /// folders made here, never one that was already there.
    fn fresh_dir(prefix: &str) -> PathBuf {
        for n in 0u32.. {
            let dir = std::env::temp_dir().join(format!("{prefix}-{}-{n}", std::process::id()));
            match fs::DirBuilder::new().mode(0o700).create(&dir) {
                Ok(()) => return dir,
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => panic!("cannot make {}: {e}", dir.display()),
            }
        }
        unreachable!()
    }

    fn endpoint_in(base: &Path) -> Endpoint {
        Endpoint::at(base.join("timo"), "t")
    }

    #[test]
    fn a_folder_others_can_enter_is_refused() {
        let dir = fresh_dir("timo-perm-test");
        let meta = fs::symlink_metadata(&dir).unwrap();
        assert_eq!(not_private(&dir, &meta), None);

        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
        let meta = fs::symlink_metadata(&dir).unwrap();
        assert!(not_private(&dir, &meta).unwrap().contains("755"));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_symlink_in_place_of_the_folder_is_refused() {
        let base = fresh_dir("timo-link-test");
        let target = base.join("target");
        fs::DirBuilder::new().mode(0o700).create(&target).unwrap();
        let link = base.join("link");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let meta = fs::symlink_metadata(&link).unwrap();
        assert!(not_private(&link, &meta).unwrap().contains("not a folder"));
        fs::remove_dir_all(&base).unwrap();
    }

    #[tokio::test]
    async fn a_second_core_is_refused_and_a_left_socket_is_replaced() {
        let base = fresh_dir("timo-bind-test");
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
    async fn a_file_that_is_not_a_socket_is_left_alone() {
        let base = fresh_dir("timo-file-test");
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
    async fn a_folder_in_a_place_others_may_change_is_refused() {
        let base = fresh_dir("timo-parent-test");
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
}
