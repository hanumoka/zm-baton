//! macOS and other Unix: a Unix socket inside a folder only this user can enter.
//!
//! The folder is `$TMPDIR/timo-<uid>` (macOS gives every user a private `$TMPDIR`), or
//! `/tmp/timo-<uid>` without one. It must be a real folder owned by this user with no
//! access for group or others; otherwise neither side uses it.

use std::fs;
use std::io;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

use tokio::net::{UnixListener, UnixStream};

use crate::endpoint::{BindError, BoxConn, ConnectError};

#[derive(Debug, Clone)]
pub struct Endpoint {
    dir: PathBuf,
    socket: PathBuf,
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
        let dir = base.join(format!("timo-{}", uid()));
        let file = match test_name {
            None => "core.sock".to_string(),
            Some(name) => format!("test-{name}.sock"),
        };
        let socket = dir.join(file);
        Ok(Self { dir, socket })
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

pub struct Listener {
    listener: UnixListener,
}

impl Listener {
    pub async fn bind(endpoint: &Endpoint) -> Result<Self, BindError> {
        let dir = &endpoint.dir;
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

        let socket = &endpoint.socket;
        let listener = match UnixListener::bind(socket) {
            Ok(listener) => listener,
            Err(e) if e.kind() == io::ErrorKind::AddrInUse => {
                if std::os::unix::net::UnixStream::connect(socket).is_ok() {
                    return Err(BindError::AlreadyRunning);
                }
                // A core that ended without cleaning up left the socket file behind (DEC-0290 1).
                fs::remove_file(socket)?;
                UnixListener::bind(socket)?
            }
            Err(e) => return Err(e.into()),
        };
        fs::set_permissions(socket, fs::Permissions::from_mode(0o600))?;
        Ok(Self { listener })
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

    #[test]
    fn a_folder_others_can_enter_is_refused() {
        let dir = std::env::temp_dir().join(format!("timo-perm-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
        let meta = fs::symlink_metadata(&dir).unwrap();
        assert_eq!(not_private(&dir, &meta), None);

        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
        let meta = fs::symlink_metadata(&dir).unwrap();
        assert!(not_private(&dir, &meta).unwrap().contains("755"));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_symlink_in_place_of_the_folder_is_refused() {
        let base = std::env::temp_dir().join(format!("timo-link-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir(&base).unwrap();
        let target = base.join("target");
        fs::DirBuilder::new().mode(0o700).create(&target).unwrap();
        let link = base.join("link");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let meta = fs::symlink_metadata(&link).unwrap();
        assert!(not_private(&link, &meta).unwrap().contains("not a folder"));
        fs::remove_dir_all(&base).unwrap();
    }
}
