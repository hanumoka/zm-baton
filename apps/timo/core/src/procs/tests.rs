//! Tests of finding, checking and ending the programs under the shell.

use std::collections::HashMap;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use super::*;

const MARKER: &str = "--started-by-timo-window=0123abcd";

#[test]
fn only_an_exact_argument_after_the_program_counts() {
    let line = |parts: &[&str]| parts.iter().map(OsString::from).collect::<Vec<_>>();
    assert!(carries(&line(&["timo-core", MARKER]), MARKER));
    assert!(!carries(&line(&[MARKER]), MARKER));
    assert!(!carries(
        &line(&["timo-core", "--started-by-timo-window=0123abcd0"]),
        MARKER
    ));
    assert!(!carries(&line(&["timo-core"]), MARKER));
}

fn program(pid: u32, start_time: u64) -> ProgramInfo {
    ProgramInfo {
        pid,
        name: format!("p{pid}"),
        start_time,
    }
}

fn running(parent: u32, start_time: u64) -> Read {
    Read::Running(Snapshot {
        parent: Some(parent),
        start_time,
        name: String::new(),
    })
}

/// The pids a fake list puts under each parent.
fn listed(pairs: &[(u32, &[u32])]) -> impl FnMut(u32) -> Option<Vec<u32>> {
    let map: HashMap<u32, Vec<u32>> = pairs.iter().map(|(p, c)| (*p, c.to_vec())).collect();
    move |parent| Some(map.get(&parent).cloned().unwrap_or_default())
}

fn pids(found: &[Found]) -> Vec<u32> {
    found.iter().map(|f| f.program.pid).collect()
}

#[test]
fn a_pid_that_went_to_another_process_is_not_taken_as_a_child() {
    let root = program(10, 100);
    // The list put 11, 12 and 13 under 10; 14 under 11.
    let children = listed(&[(10, &[11, 12, 13]), (11, &[14])]);
    let table = |pid| match pid {
        // Still the child the list saw.
        11 => running(10, 150),
        // Its pid went to a process another parent started after the list was read.
        12 => running(99, 160),
        // A child of an earlier process with the parent's pid.
        13 => running(10, 50),
        // Under 11.
        14 => running(11, 170),
        _ => Read::Ended,
    };
    let found = tree(&root, children, table).unwrap();
    assert_eq!(pids(&found), vec![11, 14]);
}

#[test]
fn a_child_that_cannot_be_read_makes_the_tree_unknown() {
    let root = program(10, 100);
    let table = |pid| match pid {
        11 => Read::Ended,
        _ => Read::Unknown,
    };
    assert_eq!(tree(&root, listed(&[(10, &[11, 12])]), table), None);
    let table = |pid| match pid {
        11 => Read::Ended,
        _ => running(10, 120),
    };
    let found = tree(&root, listed(&[(10, &[11, 12])]), table).unwrap();
    assert_eq!(found.len(), 1);
}

#[test]
fn a_list_that_cannot_be_read_makes_the_tree_unknown() {
    let root = program(10, 100);
    let table = |pid| running(if pid == 11 { 10 } else { 11 }, 150);
    // The children of 10 are known, those of 11 are not.
    let children = |parent| (parent == 10).then(|| vec![11]);
    assert_eq!(tree(&root, children, table), None);
}

#[test]
fn a_process_list_cut_short_is_unknown() {
    let me = std::process::id();
    let list = |entries: Vec<Listed>| {
        let mut entries = entries.into_iter();
        move || entries.next().unwrap_or(Listed::End)
    };
    let entry = |pid, parent| Listed::Process { pid, parent };
    let whole = children_from(list(vec![entry(me, 1), entry(9, me), Listed::End]));
    assert_eq!(whole.unwrap()[&me], [9]);
    // Cut after this process: what came after may be under the shell.
    assert!(children_from(list(vec![entry(me, 1), Listed::Failed])).is_none());
    assert!(children_from(list(vec![Listed::Failed])).is_none());
    // A list without this process was not read.
    assert!(children_from(list(vec![entry(9, 1), Listed::End])).is_none());
}

#[test]
fn the_toolhelp_list_has_this_process_and_its_children() {
    let mut child = start_child(&[]);
    let mut children = platform::children().expect("the list was read");
    assert!(children(std::process::id()).unwrap().contains(&child.id()));
    let _ = child.kill();
    let _ = child.wait();
}

#[test]
fn what_runs_under_the_shell_is_a_descendant_and_a_console_member_only_is_not() {
    let root = program(10, 100);
    let children = listed(&[(10, &[11]), (11, &[12])]);
    let table = |pid| match pid {
        11 => running(10, 150),
        12 => running(11, 160),
        _ => Read::Ended,
    };
    let found = tree(&root, children, table).unwrap();
    assert!(found.iter().all(|f| f.descendant), "{found:?}");
    // The console lists the shell itself, one already found, and two only it knows of. Those
    // two are shown with the identity read through the console's handle, never read again
    // by pid, and are not descendants.
    let members = vec![
        program(10, 100),
        program(12, 160),
        program(20, 170),
        program(21, 30),
    ];
    let all = with_members(found, &root, members);
    let marks: Vec<(u32, u64, bool)> = all
        .iter()
        .map(|f| (f.program.pid, f.program.start_time, f.descendant))
        .collect();
    assert_eq!(
        marks,
        [
            (11, 150, true),
            (12, 160, true),
            (20, 170, false),
            (21, 30, false)
        ]
    );
}

/// Not run by itself: other tests start this test binary running only this, with or
/// without the marker among its arguments.
#[test]
#[ignore = "started by another test"]
fn sleeping_child() {
    std::thread::sleep(Duration::from_secs(30));
}

fn start_child(extra: &[&str]) -> Child {
    // libtest takes the arguments after `--` as name filters; with `--exact` the marker
    // matches no test, so only `sleeping_child` runs.
    Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "procs::tests::sleeping_child", "--ignored", "--"])
        .args(extra)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap()
}

#[test]
fn a_running_child_is_read_with_its_parent_and_an_ended_one_as_ended() {
    let mut child = start_child(&[]);
    match read(child.id()) {
        Read::Running(now) => assert_eq!(now.parent, Some(std::process::id())),
        other => panic!("expected the child running, got {other:?}"),
    }
    let info = lookup(child.id()).unwrap();
    let _ = child.kill();
    child.wait().unwrap();
    assert_eq!(liveness(&info), Liveness::Ended);
}

#[test]
fn the_marker_is_read_from_a_running_process() {
    let mut marked = start_child(&[MARKER]);
    let mut plain = start_child(&[]);
    let marked_info = lookup(marked.id()).unwrap();
    let plain_info = lookup(plain.id()).unwrap();

    assert!(has_argument(&marked_info, MARKER));
    assert!(!has_argument(&plain_info, MARKER));

    let _ = marked.kill();
    let _ = plain.kill();
    marked.wait().unwrap();
    plain.wait().unwrap();
    assert!(!has_argument(&marked_info, MARKER), "an ended process");
}

#[test]
fn a_process_is_ended_only_with_its_own_start_time() {
    let mut child = start_child(&[]);
    let info = lookup(child.id()).unwrap();
    // One tick later: the same pid, but the start time of another process.
    let later = ProgramInfo {
        start_time: info.start_time + 1,
        ..info.clone()
    };
    assert_eq!(liveness(&info), Liveness::Running);
    assert_eq!(liveness(&later), Liveness::Ended);
    assert!(!kill(&later), "a later start time is another process");
    assert_eq!(
        liveness(&info),
        Liveness::Running,
        "the real one keeps running"
    );

    assert!(kill(&info));
    child.wait().unwrap();
    assert_eq!(liveness(&info), Liveness::Ended);
    assert!(!kill(&info), "an ended process is not ended again");
}

#[test]
fn the_tree_under_a_process_is_found_and_an_ended_root_is_unknown() {
    let mut child = start_child(&[]);
    let me = lookup(std::process::id()).unwrap();
    let under_me = descendants(&me).unwrap();
    assert!(
        under_me.iter().any(|p| p.pid == child.id()),
        "the child is under this test: {under_me:?}"
    );

    let child_info = lookup(child.id()).unwrap();
    let _ = child.kill();
    child.wait().unwrap();
    assert_eq!(descendants(&child_info), None);
}
