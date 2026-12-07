//! Folders of the end-to-end tests' own: made new and empty, and emptied of only what a test
//! wrote in them (round 23 of the PR #64 review, finding 250).

use std::path::{Path, PathBuf};
use std::time::Duration;

/// A file the test of this module writes.
const MARK: &str = "timo-e2e-mark";

/// A folder of a test's own (`new_folder`) and the files the test writes in it: they are
/// removed when this is dropped, also when the test failed (`remove_own`).
pub struct Own {
    pub dir: PathBuf,
    pub files: &'static [&'static str],
}

impl Drop for Own {
    fn drop(&mut self) {
        remove_own(&self.dir, self.files);
    }
}

/// Removes the files a test wrote in its folder, then the folder if nothing else is in it. A
/// shell of the test that was just ended may hold the folder a moment longer, as its current
/// folder: while the folder is empty, this tries again for up to five seconds.
pub fn remove_own(dir: &Path, files: &[&str]) {
    for file in files {
        let _ = std::fs::remove_file(dir.join(file));
    }
    for _ in 0..100 {
        let empty = || std::fs::read_dir(dir).is_ok_and(|mut list| list.next().is_none());
        match std::fs::remove_dir(dir) {
            Err(_) if empty() => std::thread::sleep(Duration::from_millis(50)),
            _ => return,
        }
    }
}

/// A folder there already, with a file the test did not write, is left as it is, file and all
/// (round 23, finding 250).
#[test]
fn a_folder_there_already_is_left_as_it_is() {
    let name = "timo-e2e-folder";
    let theirs = std::env::temp_dir().join(format!("{name}-{}-0", std::process::id()));
    std::fs::create_dir(&theirs).unwrap();
    // Stands in for a folder of someone else's; removed at the end, also if the test fails.
    let _stand_in = Own {
        dir: theirs.clone(),
        files: &[MARK],
    };
    std::fs::write(theirs.join(MARK), b"theirs").unwrap();
    let ours = new_folder(name);
    assert_ne!(ours, theirs);
    std::fs::write(ours.join(MARK), b"").unwrap();
    remove_own(&ours, &[MARK]);
    assert!(!ours.exists(), "the test's own folder stays");
    remove_own(&theirs, &["go"]);
    assert_eq!(std::fs::read(theirs.join(MARK)).unwrap(), b"theirs");
}

/// A new, empty folder of this test's own in the temp folder: one that is there already, of an
/// earlier run or of anyone else, is left as it is, and the next name is tried (round 23 of
/// the PR #64 review, finding 250: the test emptied and then removed a folder of the same name
/// with whatever was in it).
pub fn new_folder(name: &str) -> PathBuf {
    for n in 0.. {
        let dir = std::env::temp_dir().join(format!("{name}-{}-{n}", std::process::id()));
        match std::fs::create_dir(&dir) {
            Ok(()) => return dir,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => panic!("cannot make {}: {e}", dir.display()),
        }
    }
    unreachable!()
}
