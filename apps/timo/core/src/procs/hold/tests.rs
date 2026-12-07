//! Tests of the core's own handle on a process: waiting on it, ending it, finding its console.

use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};

use super::*;
use crate::procs;

/// `cmd /d /c <line>`, with nothing to read or write.
fn cmd(line: &str) -> Child {
    Command::new("cmd")
        .args(["/d", "/c"])
        .raw_arg(line)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap()
}

#[test]
fn an_exit_code_of_259_is_a_code_and_a_wait_that_fails_is_not_an_end() {
    let mut ended = cmd("exit 259");
    let hold = Hold::of(ended.as_raw_handle()).unwrap();
    assert_eq!(hold.wait().unwrap(), Some(259));
    ended.wait().unwrap();

    // A handle that may not wait (no SYNCHRONIZE) on a process that runs: Windows still gives
    // its code, 259 (STILL_ACTIVE), so the wait's own answer has to say whether it ended.
    let mut running = cmd("ping -n 30 127.0.0.1 >nul");
    // SAFETY: plain call; the handle is checked and then owned by the `Hold`.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, running.id()) };
    assert!(!handle.is_null());
    let no_wait = Hold::from_owned(handle);
    assert!(no_wait.wait().is_err(), "a wait that failed is not an end");
    let _ = running.kill();
    running.wait().unwrap();
}

/// The `ping` processes `list` gives, counted. None if it gives no list.
fn pings_in(list: Option<Vec<procs::Found>>) -> Option<usize> {
    list.map(|found| {
        found
            .iter()
            .filter(|f| f.program.name.eq_ignore_ascii_case("ping.exe"))
            .count()
    })
}

/// A program the shell started through another program that ended has a parent that no
/// longer runs, so the tree under the shell does not have it; its console does, while the
/// shell runs and after it ended.
#[test]
fn a_program_whose_parent_ended_is_found_through_the_console() {
    use portable_pty::{CommandBuilder, PtySize, native_pty_system};

    let size = PtySize {
        rows: 24,
        cols: 80,
        pixel_width: 0,
        pixel_height: 0,
    };
    let pair = native_pty_system().openpty(size).unwrap();
    let mut reader = pair.master.try_clone_reader().unwrap();
    std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        while matches!(std::io::Read::read(&mut reader, &mut buf), Ok(n) if n > 0) {}
    });
    let mut command = CommandBuilder::new("cmd");
    command.args([
        "/d",
        "/c",
        "cmd /d /c start /b ping -n 60 127.0.0.1 >nul & ping -n 60 127.0.0.1 >nul",
    ]);
    let child = pair.slave.spawn_command(command).unwrap();
    // The console asks where the cursor is before the shell runs; the core answers that in
    // Timo (`replies`).
    let mut writer = pair.master.take_writer().unwrap();
    std::io::Write::write_all(&mut writer, b"[1;1R").unwrap();
    let hold = Hold::of(child.as_raw_handle().unwrap()).unwrap();
    let shell = procs::lookup(child.process_id().unwrap()).unwrap();

    let deadline = Instant::now() + Duration::from_secs(5);
    while hold.console().is_none() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        hold.console().is_some(),
        "Windows names the shell's console"
    );
    while pings_in(procs::walk_in(&shell, hold.console())) != Some(2) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(
        pings_in(procs::walk_in(&shell, hold.console())),
        Some(2),
        "the console has both"
    );
    assert_eq!(
        pings_in(procs::walk(&shell)),
        Some(1),
        "the tree misses the one whose parent ended"
    );

    hold.terminate();
    assert!(hold.wait().is_ok());
    let left = procs::walk_ended_in(&shell, hold.console()).unwrap();
    assert_eq!(pings_in(Some(left.clone())), Some(2), "both are left");
    // The one the shell started is under it; the one whose parent ended is only in the
    // console, so the core shows it and does not end it itself.
    let under: Vec<bool> = left.iter().map(|f| f.descendant).collect();
    assert_eq!(under.iter().filter(|&&d| d).count(), 1, "{left:?}");
    assert_eq!(
        procs::under_held(&shell).map(|under| under.len()),
        Some(1),
        "the shell's handle keeps its pid, so what it started is still found under it"
    );
    for found in &left {
        procs::kill(&found.program);
    }
    drop(pair);
}
