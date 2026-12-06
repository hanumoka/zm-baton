//! Tests of the Unix channel's folder, lock, socket and test-folder cleanup.
//!
//! Each test removes only what it made: every file and folder it makes is recorded with what
//! the OS said it was (`Cleanup`), and binding records what it makes in a test endpoint.
//! What else is there, from wherever, is left.

use std::os::unix::fs::PermissionsExt;

use super::*;

/// What a test made, in the order it made it.
enum Entry {
    /// A file or folder, and what the OS said it was.
    Path(PathBuf, Made),
    /// A test endpoint: what binding made in it, and its folder (`remove_test_folder`).
    Endpoint(Endpoint),
}

/// Removes what a test made, newest first: each file or folder only if it is still what was
/// made (`Folder::remove_if_same`), a folder only if it is empty by then.
#[derive(Default)]
struct Cleanup(Vec<Entry>);

impl Cleanup {
    /// Records what the test just made at `path`.
    fn made(&mut self, path: &Path) {
        let made = Made::of(&fs::symlink_metadata(path).unwrap());
        self.0.push(Entry::Path(path.to_owned(), made));
    }

    /// Records that what the test made as `made` is now at `path`.
    fn moved(&mut self, path: &Path, made: Made) {
        self.0.push(Entry::Path(path.to_owned(), made));
    }

    fn endpoint(&mut self, endpoint: &Endpoint) {
        self.0.push(Entry::Endpoint(endpoint.clone()));
    }

    fn remove(self) {
        for entry in self.0.into_iter().rev() {
            match entry {
                Entry::Path(path, made) => {
                    if let Ok(folder) = Folder::open(path.parent().unwrap()) {
                        let _ = folder.remove_if_same(&name_in(&path).unwrap(), made);
                    }
                }
                Entry::Endpoint(endpoint) => endpoint.remove_test_folder(),
            }
        }
    }
}

/// A folder made new for this test, which its cleanup removes last.
fn fresh(cleanup: &mut Cleanup) -> PathBuf {
    fresh_endpoint(cleanup).dir
}

fn fresh_endpoint(cleanup: &mut Cleanup) -> Endpoint {
    let endpoint = Endpoint::new(Some("unit")).unwrap();
    cleanup.endpoint(&endpoint);
    endpoint
}

/// A test endpoint named `t` in a folder the test makes at `dir`.
fn endpoint_at(cleanup: &mut Cleanup, dir: PathBuf) -> Endpoint {
    fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
    let endpoint = Endpoint {
        test: Some(TestFolder {
            made: Made::of(&fs::symlink_metadata(&dir).unwrap()),
            files: Arc::default(),
        }),
        ..Endpoint::at(dir, "t")
    };
    cleanup.endpoint(&endpoint);
    endpoint
}

/// A socket nobody listens on, as a core that ended leaves it.
fn dead_socket(cleanup: &mut Cleanup, path: &Path) -> Made {
    drop(std::os::unix::net::UnixListener::bind(path).unwrap());
    cleanup.made(path);
    Made::of(&fs::symlink_metadata(path).unwrap())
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
    let mut cleanup = Cleanup::default();
    let dir = fresh(&mut cleanup);
    let meta = fs::symlink_metadata(&dir).unwrap();
    assert_eq!(not_private(&dir, &meta), None);

    fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
    let meta = fs::symlink_metadata(&dir).unwrap();
    assert!(not_private(&dir, &meta).unwrap().contains("755"));
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
    cleanup.remove();
}

#[test]
fn a_symlink_in_place_of_the_folder_is_refused() {
    let mut cleanup = Cleanup::default();
    let base = fresh(&mut cleanup);
    let target = base.join("target");
    fs::DirBuilder::new().mode(0o700).create(&target).unwrap();
    cleanup.made(&target);
    let link = base.join("link");
    std::os::unix::fs::symlink(&target, &link).unwrap();
    cleanup.made(&link);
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
    cleanup.remove();
}

#[tokio::test]
async fn a_second_core_is_refused_and_a_left_socket_is_moved_aside_and_kept() {
    let mut cleanup = Cleanup::default();
    let base = fresh(&mut cleanup);
    let endpoint = endpoint_at(&mut cleanup, base.join("timo"));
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
    let left = Made::of(&fs::symlink_metadata(&endpoint.socket).unwrap());
    let second = Listener::bind(&endpoint).await.unwrap();
    // The left socket was not removed: it is kept under a new name.
    let names = names_in(&endpoint.dir);
    let aside: Vec<&String> = names.iter().filter(|n| n.starts_with(".t-")).collect();
    assert_eq!(names.len(), 3, "{names:?}");
    assert!(names.contains(&"t.lock".into()) && names.contains(&"t.sock".into()));
    let kept = Made::of(&fs::symlink_metadata(endpoint.dir.join(aside[0])).unwrap());
    assert_eq!(kept, left);
    let (conn, _) = connect(&endpoint).await.unwrap();
    drop(conn);
    drop(second);
    cleanup.remove();
}

/// A dead socket that binding did not make, moved aside, stays after the test folder is
/// cleaned up: only what binding made is the test's to remove.
#[tokio::test]
async fn a_moved_socket_binding_did_not_make_is_kept_by_the_cleanup() {
    let mut cleanup = Cleanup::default();
    let base = fresh(&mut cleanup);
    let endpoint = endpoint_at(&mut cleanup, base.join("timo"));
    let left = dead_socket(&mut cleanup, &endpoint.socket);
    let listener = Listener::bind(&endpoint).await.unwrap();
    let aside = names_in(&endpoint.dir)
        .into_iter()
        .find(|n| n.starts_with(".t-"))
        .unwrap();
    let aside = endpoint.dir.join(aside);
    // This test made it, so its own cleanup removes it at the end.
    cleanup.moved(&aside, left);
    drop(listener);
    endpoint.remove_test_folder();
    assert_eq!(Made::of(&fs::symlink_metadata(&aside).unwrap()), left);
    cleanup.remove();
}

#[tokio::test]
async fn a_running_core_keeps_its_socket_when_its_lock_file_was_replaced() {
    let mut cleanup = Cleanup::default();
    let base = fresh(&mut cleanup);
    let endpoint = endpoint_at(&mut cleanup, base.join("timo"));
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
    cleanup.remove();
}

#[tokio::test]
async fn a_file_that_is_not_a_socket_is_left_alone() {
    let mut cleanup = Cleanup::default();
    let base = fresh(&mut cleanup);
    let endpoint = endpoint_at(&mut cleanup, base.join("timo"));
    fs::write(&endpoint.socket, b"keep me").unwrap();
    cleanup.made(&endpoint.socket);
    assert!(matches!(
        Listener::bind(&endpoint).await,
        Err(BindError::NotPrivate(_))
    ));
    assert_eq!(fs::read(&endpoint.socket).unwrap(), b"keep me");
    cleanup.remove();
}

#[tokio::test]
async fn a_lock_that_is_a_link_is_refused() {
    let mut cleanup = Cleanup::default();
    let base = fresh(&mut cleanup);
    let endpoint = endpoint_at(&mut cleanup, base.join("timo"));
    let elsewhere = base.join("elsewhere");
    fs::write(&elsewhere, b"").unwrap();
    cleanup.made(&elsewhere);
    std::os::unix::fs::symlink(&elsewhere, &endpoint.lock).unwrap();
    cleanup.made(&endpoint.lock);
    assert!(Listener::bind(&endpoint).await.is_err());
    cleanup.remove();
}

#[tokio::test]
async fn a_folder_in_a_place_others_may_change_is_refused() {
    // The place others may write in is inside this test's private folder, so nobody else
    // can reach it while it is open.
    let mut cleanup = Cleanup::default();
    let base = fresh(&mut cleanup);
    let open = base.join("open");
    fs::DirBuilder::new().mode(0o700).create(&open).unwrap();
    cleanup.made(&open);
    fs::set_permissions(&open, fs::Permissions::from_mode(0o777)).unwrap();
    // Binding makes the endpoint's folder itself: what it is is known once it is made.
    let mut endpoint = Endpoint {
        test: Some(TestFolder {
            made: Made { dev: 0, ino: 0 },
            files: Arc::default(),
        }),
        ..Endpoint::at(open.join("timo"), "t")
    };
    assert!(matches!(
        Listener::bind(&endpoint).await,
        Err(BindError::NotPrivate(_))
    ));
    assert!(!endpoint.dir.exists(), "nothing is made there");
    fs::set_permissions(&open, fs::Permissions::from_mode(0o1777)).unwrap();
    let listener = Listener::bind(&endpoint).await.unwrap();
    if let Some(test) = endpoint.test.as_mut() {
        test.made = Made::of(&fs::symlink_metadata(&endpoint.dir).unwrap());
    }
    cleanup.endpoint(&endpoint);
    drop(listener);
    cleanup.remove();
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
    let mut cleanup = Cleanup::default();
    // A file where the lock would be, that binding did not make.
    let a = Endpoint::new(Some("left")).unwrap();
    cleanup.endpoint(&a);
    fs::write(&a.lock, b"keep").unwrap();
    cleanup.made(&a.lock);
    a.remove_test_folder();
    assert_eq!(fs::read(&a.lock).unwrap(), b"keep");
    // A file that took the name of the socket binding made.
    let b = Endpoint::new(Some("taken")).unwrap();
    cleanup.endpoint(&b);
    drop(Listener::bind(&b).await.unwrap());
    fs::remove_file(&b.socket).unwrap();
    fs::write(&b.socket, b"keep").unwrap();
    cleanup.made(&b.socket);
    b.remove_test_folder();
    assert_eq!(fs::read(&b.socket).unwrap(), b"keep");
    assert!(!b.lock.exists(), "what binding made is removed");
    assert_eq!(names_in(&b.dir), ["test-taken.sock"]);
    cleanup.remove();
    assert!(!a.dir.exists() && !b.dir.exists());
}

#[test]
fn a_folder_that_took_the_path_of_a_test_folder_loses_nothing() {
    let mut cleanup = Cleanup::default();
    let keep = fresh(&mut cleanup);
    let a = Endpoint::new(Some("moved")).unwrap();
    let a_made = a.test.as_ref().unwrap().made;
    // Another folder, with a file named like the test's lock and one more, takes the path.
    let moved_away = keep.join("moved-away");
    fs::rename(&a.dir, &moved_away).unwrap();
    cleanup.moved(&moved_away, a_made);
    fs::DirBuilder::new().mode(0o700).create(&a.dir).unwrap();
    cleanup.made(&a.dir);
    fs::write(&a.lock, b"keep").unwrap();
    cleanup.made(&a.lock);
    fs::write(a.dir.join("other"), b"keep").unwrap();
    cleanup.made(&a.dir.join("other"));
    a.remove_test_folder();
    assert_eq!(fs::read(&a.lock).unwrap(), b"keep");
    assert_eq!(fs::read(a.dir.join("other")).unwrap(), b"keep");
    // A folder that is not empty is not removed either, even when it is the one made.
    let b = Endpoint::new(Some("full")).unwrap();
    cleanup.endpoint(&b);
    fs::write(b.dir.join("other"), b"keep").unwrap();
    cleanup.made(&b.dir.join("other"));
    b.remove_test_folder();
    assert_eq!(fs::read(b.dir.join("other")).unwrap(), b"keep");
    cleanup.remove();
    assert!(!a.dir.exists() && !b.dir.exists() && !keep.exists());
}

#[test]
fn what_took_the_place_of_a_checked_socket_is_left_and_the_one_checked_is_kept() {
    let mut cleanup = Cleanup::default();
    let dir = fresh(&mut cleanup);
    let folder = Folder::open(&dir).unwrap();
    let name = c"t.sock";
    let socket = folder.path_of(name);
    let checked = dead_socket(&mut cleanup, &socket);
    // A file takes the name after the check.
    fs::remove_file(&socket).unwrap();
    fs::write(&socket, b"keep me").unwrap();
    cleanup.made(&socket);
    assert!(matches!(
        folder.set_aside(name, checked).unwrap(),
        Removal::Kept(_)
    ));
    assert_eq!(fs::read(&socket).unwrap(), b"keep me");
    // Another socket takes it: kept too.
    fs::remove_file(&socket).unwrap();
    let now = dead_socket(&mut cleanup, &socket);
    assert!(matches!(
        folder.set_aside(name, checked).unwrap(),
        Removal::Kept(_)
    ));
    assert!(socket.exists());
    // The socket that was checked is moved out of the way and kept, not removed.
    let Removal::Aside(aside) = folder.set_aside(name, now).unwrap() else {
        panic!("the socket checked is moved aside");
    };
    let aside = folder.path_of(&aside);
    cleanup.moved(&aside, now);
    assert!(!socket.exists());
    assert_eq!(Made::of(&fs::symlink_metadata(&aside).unwrap()), now);
    assert_eq!(folder.set_aside(name, now).unwrap(), Removal::Gone);
    // Removing (test folders only) checks the same way.
    let aside_name = name_in(&aside).unwrap();
    assert!(matches!(
        folder.remove_if_same(&aside_name, checked).unwrap(),
        Removal::Kept(_)
    ));
    assert!(aside.exists());
    drop(folder);
    cleanup.remove();
    assert!(!dir.exists());
}

#[tokio::test]
async fn a_socket_whose_folder_path_now_leads_elsewhere_is_left() {
    let mut cleanup = Cleanup::default();
    let base = fresh(&mut cleanup);
    let endpoint = endpoint_at(&mut cleanup, base.join("timo"));
    drop(std::os::unix::net::UnixListener::bind(&endpoint.socket).unwrap());
    let first = Made::of(&fs::symlink_metadata(&endpoint.socket).unwrap());
    let folder = Folder::open(&endpoint.dir).unwrap();
    // The folder checked moves away, and another, with a socket of the same name, takes its
    // path.
    let moved = base.join("moved");
    fs::rename(&endpoint.dir, &moved).unwrap();
    cleanup.moved(&moved, endpoint.test.as_ref().unwrap().made);
    cleanup.moved(&moved.join("t.sock"), first);
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&endpoint.dir)
        .unwrap();
    cleanup.made(&endpoint.dir);
    dead_socket(&mut cleanup, &endpoint.socket);
    assert!(matches!(
        clear_socket(&folder, &endpoint).await,
        Err(BindError::NotPrivate(_))
    ));
    assert_eq!(names_in(&moved), ["t.sock"], "nothing moved or removed");
    assert_eq!(names_in(&endpoint.dir), ["t.sock"]);
    drop(folder);
    cleanup.remove();
    assert!(!base.exists());
}

#[test]
fn cleaning_up_removes_only_what_the_test_made() {
    let mut cleanup = Cleanup::default();
    let endpoint = fresh_endpoint(&mut cleanup);
    let dir = endpoint.dir.clone();
    let mine = dir.join("mine");
    fs::write(&mine, b"").unwrap();
    cleanup.made(&mine);
    let swapped = dir.join("swapped");
    fs::write(&swapped, b"").unwrap();
    cleanup.made(&swapped);
    // Meanwhile something else of this user adds a file and a folder, and replaces one the
    // test made.
    fs::write(dir.join("theirs"), b"keep").unwrap();
    fs::DirBuilder::new()
        .mode(0o700)
        .create(dir.join("their-folder"))
        .unwrap();
    fs::remove_file(&swapped).unwrap();
    fs::write(&swapped, b"keep").unwrap();
    cleanup.remove();
    assert!(!mine.exists());
    assert_eq!(names_in(&dir), ["swapped", "their-folder", "theirs"]);

    // What stands in for the other here was made by this test after all: it goes now.
    let mut rest = Cleanup::default();
    for name in ["swapped", "their-folder", "theirs"] {
        rest.made(&dir.join(name));
    }
    rest.remove();
    assert!(names_in(&dir).is_empty());
    endpoint.remove_test_folder();
    assert!(!dir.exists());
}
