//! Tests of the Unix channel's folder, lock, socket and test-folder cleanup.

use std::os::unix::fs::PermissionsExt;

use super::*;

/// A folder made new for one test under the temp folder.
struct Fresh {
    dir: PathBuf,
    made: Made,
}

impl Fresh {
    /// Removes the folder and what the test put in it (`clean`), only while the path still
    /// names the folder that was made.
    fn remove(self) {
        clean(&self.dir, Some(self.made));
    }
}

fn fresh() -> Fresh {
    let endpoint = Endpoint::new(Some("unit")).unwrap();
    Fresh {
        made: endpoint.test.unwrap().made,
        dir: endpoint.dir,
    }
}

/// Removes a test's folder and what in it belongs to this user, through open folders and
/// without following links, only while the folder is `made` (if given). Each folder is made
/// private first, so nobody else can add to it meanwhile; what belongs to another user is
/// left, and the folder with it.
fn clean(dir: &Path, made: Option<Made>) {
    let folder = Folder::open(dir).unwrap();
    if let Some(made) = made {
        assert_eq!(folder.made().unwrap(), made, "another folder took the path");
    }
    remove_own(&folder);
    fs::remove_dir(dir).unwrap();
}

fn remove_own(folder: &Folder) {
    folder
        .file
        .set_permissions(fs::Permissions::from_mode(0o700))
        .unwrap();
    for entry in fs::read_dir(&folder.path).unwrap() {
        let name = CString::new(entry.unwrap().file_name().as_bytes()).unwrap();
        let Ok(st) = folder.stat(&name) else {
            continue;
        };
        if st.st_uid != uid() {
            continue;
        }
        if st.st_mode & libc::S_IFMT == libc::S_IFDIR {
            let flags = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW;
            let inner = Folder {
                file: folder.open_file(&name, flags, 0).unwrap(),
                path: folder.path_of(&name),
            };
            remove_own(&inner);
            // SAFETY: a valid folder descriptor and a NUL-terminated name.
            cvt(unsafe { libc::unlinkat(folder.fd(), name.as_ptr(), libc::AT_REMOVEDIR) }).unwrap();
        } else {
            folder.unlink(&name).unwrap();
        }
    }
}

fn endpoint_in(base: &Path) -> Endpoint {
    Endpoint::at(base.join("timo"), "t")
}

fn names_in(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn a_folder_others_can_enter_is_refused() {
    let fresh = fresh();
    let dir = &fresh.dir;
    let meta = fs::symlink_metadata(dir).unwrap();
    assert_eq!(not_private(dir, &meta), None);

    fs::set_permissions(dir, fs::Permissions::from_mode(0o755)).unwrap();
    let meta = fs::symlink_metadata(dir).unwrap();
    assert!(not_private(dir, &meta).unwrap().contains("755"));
    fresh.remove();
}

#[test]
fn a_symlink_in_place_of_the_folder_is_refused() {
    let fresh = fresh();
    let base = fresh.dir.clone();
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
    // So is the folder itself, when binding opens it.
    assert!(matches!(private_dir(&link), Err(BindError::NotPrivate(_))));
    fresh.remove();
}

#[tokio::test]
async fn a_second_core_is_refused_and_a_left_socket_is_replaced() {
    let fresh = fresh();
    let base = fresh.dir.clone();
    let endpoint = endpoint_in(&base);
    let first = Listener::bind(&endpoint).await.unwrap();
    // Only this user may use the socket, and nothing is left under a new name.
    let mode = fs::symlink_metadata(&endpoint.socket).unwrap().mode();
    assert_eq!(mode & 0o777, 0o600);
    assert_eq!(names_in(&endpoint.dir), ["t.lock", "t.sock"]);
    assert!(matches!(
        Listener::bind(&endpoint).await,
        Err(BindError::AlreadyRunning)
    ));
    // The socket file stays when a core ends without cleaning up.
    drop(first);
    assert!(endpoint.socket.exists());
    let second = Listener::bind(&endpoint).await.unwrap();
    assert_eq!(names_in(&endpoint.dir), ["t.lock", "t.sock"]);
    let (conn, _) = connect(&endpoint).await.unwrap();
    drop(conn);
    drop(second);
    fresh.remove();
}

#[tokio::test]
async fn a_running_core_keeps_its_socket_when_its_lock_file_was_replaced() {
    let fresh = fresh();
    let base = fresh.dir.clone();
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
    fresh.remove();
}

#[tokio::test]
async fn a_file_that_is_not_a_socket_is_left_alone() {
    let fresh = fresh();
    let base = fresh.dir.clone();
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
    fresh.remove();
}

#[tokio::test]
async fn a_lock_that_is_a_link_is_refused() {
    let fresh = fresh();
    let base = fresh.dir.clone();
    let endpoint = endpoint_in(&base);
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&endpoint.dir)
        .unwrap();
    let elsewhere = base.join("elsewhere");
    fs::write(&elsewhere, b"").unwrap();
    std::os::unix::fs::symlink(&elsewhere, &endpoint.lock).unwrap();
    assert!(Listener::bind(&endpoint).await.is_err());
    fresh.remove();
}

#[tokio::test]
async fn a_folder_in_a_place_others_may_change_is_refused() {
    // The place others may write in is inside this test's private folder, so nobody else
    // can reach it while it is open.
    let fresh = fresh();
    let open = fresh.dir.join("open");
    fs::DirBuilder::new().mode(0o700).create(&open).unwrap();
    fs::set_permissions(&open, fs::Permissions::from_mode(0o777)).unwrap();
    let endpoint = endpoint_in(&open);
    assert!(matches!(
        Listener::bind(&endpoint).await,
        Err(BindError::NotPrivate(_))
    ));
    assert!(!endpoint.dir.exists(), "nothing is made there");
    fs::set_permissions(&open, fs::Permissions::from_mode(0o1777)).unwrap();
    let listener = Listener::bind(&endpoint).await.unwrap();
    drop(listener);
    fresh.remove();
}

#[tokio::test]
async fn test_folders_are_new_and_only_what_binding_made_there_is_removed() {
    let a = Endpoint::new(Some("x")).unwrap();
    let b = Endpoint::new(Some("x")).unwrap();
    assert_ne!(a.dir, b.dir);
    // Binding through a copy of the endpoint: the original still knows what was made.
    drop(Listener::bind(&a.clone()).await.unwrap());
    assert!(a.socket.exists() && a.lock.exists());
    a.remove_test_folder();
    assert!(!a.dir.exists());
    assert!(b.dir.exists());
    // Nothing was made in b: the empty folder goes.
    b.remove_test_folder();
    assert!(!b.dir.exists());
    let real = Endpoint::new(None).unwrap();
    assert!(
        real.test.is_none(),
        "the real folder is never removed by a test"
    );
}

#[tokio::test]
async fn files_binding_did_not_make_are_left() {
    // A file where the lock would be, that binding did not make.
    let a = Endpoint::new(Some("left")).unwrap();
    fs::write(&a.lock, b"keep").unwrap();
    a.remove_test_folder();
    assert_eq!(fs::read(&a.lock).unwrap(), b"keep");
    // A file that took the name of the socket binding made.
    let b = Endpoint::new(Some("taken")).unwrap();
    drop(Listener::bind(&b).await.unwrap());
    fs::remove_file(&b.socket).unwrap();
    fs::write(&b.socket, b"keep").unwrap();
    b.remove_test_folder();
    assert_eq!(fs::read(&b.socket).unwrap(), b"keep");
    assert!(!b.lock.exists(), "what binding made is removed");
    assert_eq!(names_in(&b.dir), ["test-taken.sock"]);
    for dir in [&a.dir, &b.dir] {
        clean(dir, None);
    }
}

#[test]
fn a_folder_that_took_the_path_of_a_test_folder_loses_nothing() {
    let a = Endpoint::new(Some("moved")).unwrap();
    let keep = fresh();
    // Another folder, with a file named like the test's lock and one more, takes the path.
    let moved_away = keep.dir.join("moved-away");
    fs::rename(&a.dir, &moved_away).unwrap();
    fs::DirBuilder::new().mode(0o700).create(&a.dir).unwrap();
    fs::write(&a.lock, b"keep").unwrap();
    fs::write(a.dir.join("other"), b"keep").unwrap();
    a.remove_test_folder();
    assert_eq!(fs::read(&a.lock).unwrap(), b"keep");
    assert_eq!(fs::read(a.dir.join("other")).unwrap(), b"keep");
    // A folder that is not empty is not removed either, even when it is the one made.
    let b = Endpoint::new(Some("full")).unwrap();
    fs::write(b.dir.join("other"), b"keep").unwrap();
    b.remove_test_folder();
    assert_eq!(fs::read(b.dir.join("other")).unwrap(), b"keep");
    for dir in [&a.dir, &b.dir] {
        clean(dir, None);
    }
    keep.remove();
}

#[test]
fn what_took_the_place_of_a_checked_socket_is_left_alone() {
    let fresh = fresh();
    let folder = Folder::open(&fresh.dir).unwrap();
    let name = c"t.sock";
    let socket = folder.path_of(name);
    drop(std::os::unix::net::UnixListener::bind(&socket).unwrap());
    let checked = Made::of_stat(&folder.stat(name).unwrap());
    // A file takes the name after the check.
    fs::remove_file(&socket).unwrap();
    fs::write(&socket, b"keep me").unwrap();
    assert!(matches!(
        folder.remove_if_same(name, checked).unwrap(),
        Removal::Kept(_)
    ));
    assert_eq!(fs::read(&socket).unwrap(), b"keep me");
    // Another socket takes it: kept too.
    fs::remove_file(&socket).unwrap();
    drop(std::os::unix::net::UnixListener::bind(&socket).unwrap());
    assert!(matches!(
        folder.remove_if_same(name, checked).unwrap(),
        Removal::Kept(_)
    ));
    assert!(socket.exists());
    // The socket that was checked is removed; nothing has the name then.
    let now = Made::of_stat(&folder.stat(name).unwrap());
    assert_eq!(folder.remove_if_same(name, now).unwrap(), Removal::Removed);
    assert!(!socket.exists());
    assert_eq!(folder.remove_if_same(name, now).unwrap(), Removal::Gone);
    assert!(
        names_in(&fresh.dir).is_empty(),
        "nothing is left under a new name"
    );
    drop(folder);
    fresh.remove();
}
