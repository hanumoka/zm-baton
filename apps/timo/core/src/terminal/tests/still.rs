//! Tests of the processes of the terminal held still while its console changes size (rounds 23
//! and 24 of the PR #64 review): the shell, a program it left, and what cannot be stopped; and
//! of a size not handed over because it would cut a line (round 25).

use std::os::windows::io::AsRawHandle;
use std::time::Instant;

use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
};

use super::*;
use crate::procs::Hold;

/// A shell that would end while its console changes size is held still until the change was
/// handed over, and goes on after: a program it left that waits for its end reads the new size
/// (round 23 of the PR #64 review, finding 249). A real shell that ends about a second after
/// it starts; the change takes 2.5 s.
#[test]
fn a_shell_is_held_still_while_its_console_changes_size() {
    struct Slow {
        shell: Hold,
        ended_meanwhile: Arc<Mutex<Option<bool>>>,
    }
    impl session::Pty for Slow {
        fn resize(&self, _rows: u16, _cols: u16) -> io::Result<()> {
            thread::sleep(Duration::from_millis(2500));
            let ended = matches!(self.shell.wait_for(Duration::ZERO), Ok(true));
            *lock(&self.ended_meanwhile) = Some(ended);
            Ok(())
        }
    }

    let mut shell = std::process::Command::new("cmd.exe")
        .args(["/d", "/c", "ping -n 2 127.0.0.1 >nul"])
        .spawn()
        .unwrap();
    let hold = || Hold::of(shell.as_raw_handle()).unwrap();
    let ended_meanwhile = Arc::new(Mutex::new(None));
    let (terminal, _keys, _seen) = terminal();
    {
        let mut inner = lock(&terminal.shared);
        let session = inner.session.as_mut().unwrap();
        session.process = Arc::new(Process { hold: Some(hold()) });
        session.pty = Box::new(Slow {
            shell: hold(),
            ended_meanwhile: Arc::clone(&ended_meanwhile),
        });
    }
    terminal.resize(10, 59).unwrap();
    assert_eq!(
        *lock(&ended_meanwhile),
        Some(false),
        "the shell ended meanwhile"
    );
    {
        let inner = lock(&terminal.shared);
        assert_eq!((inner.rows, inner.cols), (10, 59));
    }
    // Then it goes on, and ends.
    let deadline = Instant::now() + Duration::from_secs(30);
    while shell.try_wait().unwrap().is_none() {
        assert!(Instant::now() < deadline, "the shell was not let go");
        thread::sleep(Duration::from_millis(50));
    }
}

/// Given to this test binary as a second name to run, which names no test: the helpers of
/// `a_program_the_shell_left_is_held_still_while_its_console_changes_size` act only then. Run
/// without it (`cargo test -- --ignored`), they do nothing.
const STILL_RUN: &str = "timo-still-helper";

/// What `still_left` writes on the console once it waits on the shell.
const STILL_READY: &str = "timo-still-ready";

/// A handle on the process `pid` that may wait on it and read its code.
fn to_wait_on(pid: u32) -> Hold {
    // SAFETY: plain call; the handle is checked and then owned by the `Hold`.
    let handle = unsafe {
        OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
            0,
            pid,
        )
    };
    assert!(!handle.is_null(), "process {pid} cannot be opened");
    Hold::from_owned(handle)
}

/// While the console changes size, a program the shell left is held still too, also once
/// another process ended the shell: it cannot write at the old size, which the change then
/// takes away (round 24 of the PR #64 review, finding 258). The shell and the program are this
/// test binary again (`still_shell`, `still_left`): the program ends as soon as Windows says
/// the shell ended. The change ends the shell after the core asked whether it ended, then
/// waits 1.5 s. It starts only once the program says it waits on the shell, and the program
/// must then end with the code of a wait that saw the shell end: before, the shell could end
/// before the program waited on it, and the test failed now and then (round 25, finding 271).
#[test]
fn a_program_the_shell_left_is_held_still_while_its_console_changes_size() {
    use crate::conpty::{self, Opened};

    struct EndsTheShell {
        shell: Hold,
        left: Hold,
        /// Whether the shell ended, and then whether the program left ended meanwhile.
        seen: Arc<Mutex<Option<(bool, bool)>>>,
    }
    impl session::Pty for EndsTheShell {
        fn resize(&self, _rows: u16, _cols: u16) -> io::Result<()> {
            self.shell.terminate();
            let shell = matches!(self.shell.wait_for(Duration::from_secs(5)), Ok(true));
            thread::sleep(Duration::from_millis(1500));
            let left = matches!(self.left.wait_for(Duration::ZERO), Ok(true));
            *lock(&self.seen) = Some((shell, left));
            Ok(())
        }
    }

    let Opened {
        console,
        mut input,
        mut output,
    } = conpty::open(24, 80).unwrap();
    let shown = Arc::new(Mutex::new(Vec::new()));
    {
        let shown = Arc::clone(&shown);
        thread::spawn(move || {
            let mut buf = [0u8; 4096];
            while let Ok(n @ 1..) = std::io::Read::read(&mut output, &mut buf) {
                lock(&shown).extend_from_slice(&buf[..n]);
            }
        });
    }
    let job = Arc::new(Job::new().unwrap());
    let mut command = conpty::Command::new(std::env::current_exe().unwrap());
    command.args([
        "--ignored",
        "--exact",
        "terminal::tests::still::still_shell",
        STILL_RUN,
    ]);
    let shell = console.spawn(&command, &job).unwrap();
    // The console asks where the cursor is before the shell runs; the core answers that in
    // Timo (`replies`).
    std::io::Write::write_all(&mut input, b"\x1b[1;1R").unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    let left = loop {
        if let Some(&pid) = job.pids().unwrap().iter().find(|&&pid| pid != shell.pid) {
            break to_wait_on(pid);
        }
        assert!(Instant::now() < deadline, "the shell started no program");
        thread::sleep(Duration::from_millis(20));
    };
    while !lock(&shown)
        .windows(STILL_READY.len())
        .any(|seen| seen == STILL_READY.as_bytes())
    {
        assert!(
            Instant::now() < deadline,
            "the program never waited on the shell"
        );
        thread::sleep(Duration::from_millis(20));
    }

    let seen = Arc::new(Mutex::new(None));
    let (mut terminal, _keys, _seen) = terminal();
    terminal.job = Arc::clone(&job);
    {
        let mut inner = lock(&terminal.shared);
        let session = inner.session.as_mut().unwrap();
        session.process = Arc::new(Process {
            hold: Some(Hold::of(shell.process.as_raw_handle()).unwrap()),
        });
        session.pty = Box::new(EndsTheShell {
            shell: Hold::of(shell.process.as_raw_handle()).unwrap(),
            left: to_wait_on(left.pid()),
            seen: Arc::clone(&seen),
        });
    }
    let mut live = terminal.attach().unwrap().events;
    terminal.resize(10, 59).unwrap();
    assert_eq!(
        *lock(&seen),
        Some((true, false)),
        "the shell did not end, or the program it left ran meanwhile"
    );
    // A shell that ended while it was held is not told as one that could not go on (round 25,
    // finding 274).
    let problems: Vec<_> = events(&mut live)
        .into_iter()
        .filter(|event| matches!(event, Event::Problem(_)))
        .collect();
    assert!(problems.is_empty(), "{problems:?}");
    // Then the program goes on: it sees the shell's end, and ends.
    assert!(
        left.wait_for(Duration::from_secs(30)).unwrap(),
        "the program the shell left was not let go"
    );
    assert_eq!(
        to_wait_on(left.pid()).wait().unwrap(),
        Some(0),
        "the program did not see the shell end"
    );
    assert!(job.end(Instant::now() + Duration::from_secs(5)));
    drop((console, input));
}

/// Run as the shell by the test of a program left held still: starts `still_left`, then waits
/// to be ended.
#[test]
#[ignore = "a helper: a test of the console's size runs it as its shell"]
fn still_shell() {
    if !std::env::args().any(|arg| arg == STILL_RUN) {
        return;
    }
    std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            "terminal::tests::still::still_left",
            STILL_RUN,
        ])
        .spawn()
        .unwrap();
    thread::sleep(Duration::from_secs(60));
    std::process::exit(5);
}

/// The program `still_shell` leaves: it ends as soon as Windows says the shell ended, or after a
/// minute with code 9.
#[test]
#[ignore = "a helper: the shell of a test of the console's size starts it"]
fn still_left() {
    if !std::env::args().any(|arg| arg == STILL_RUN) {
        return;
    }
    let crate::procs::Read::Running(me) = crate::procs::read(std::process::id()) else {
        std::process::exit(8);
    };
    let Some(parent) = me.parent else {
        std::process::exit(8);
    };
    // The test keeps a handle on the shell, so its pid names no other process, also once it
    // ended.
    // SAFETY: plain call; checked, then owned by the `Hold`.
    let shell = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, parent) };
    if shell.is_null() {
        std::process::exit(7);
    }
    let shell = Hold::from_owned(shell);
    // Not `println!`: the test harness would keep it.
    let mut out = std::io::stdout().lock();
    if std::io::Write::write_all(
        &mut out,
        format!(
            "{STILL_READY}
"
        )
        .as_bytes(),
    )
    .and_then(|()| std::io::Write::flush(&mut out))
    .is_err()
    {
        std::process::exit(6);
    }
    let ended = shell.wait_for(Duration::from_secs(60));
    std::process::exit(if matches!(ended, Ok(true)) { 0 } else { 9 });
}

/// What cannot be stopped while the console changes size is told once (round 24 of the PR #64
/// review, finding 266): a handle on the shell that may not stop it. Fewer rows or columns are
/// not handed over then, as that program may write what they would cut after the screen was
/// judged (round 27, finding 290); more are.
#[test]
fn a_shell_that_cannot_be_stopped_is_told_once_and_only_more_rows_and_columns_go() {
    let mut shell = std::process::Command::new("cmd.exe")
        .args(["/d", "/c", "ping -n 30 127.0.0.1 >nul"])
        .spawn()
        .unwrap();
    let (terminal, _keys, seen) = terminal();
    let mut live = terminal.attach().unwrap().events;
    lock(&terminal.shared).session.as_mut().unwrap().process = Arc::new(Process {
        hold: Some(to_wait_on(shell.id())),
    });
    terminal.resize(10, 59).unwrap();
    terminal.resize(11, 60).unwrap();
    assert!(lock(&seen.sizes).is_empty());
    terminal.resize(30, 100).unwrap();
    let events = events(&mut live);
    let told: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            Event::Problem(message) => Some(message.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(told.len(), 1, "{events:?}");
    assert!(
        told[0].contains("the shell could not be stopped (status 0xc0000022)"),
        "{}",
        told[0]
    );
    assert_eq!(*lock(&seen.sizes), [(30, 100)]);
    let _ = shell.kill();
    shell.wait().unwrap();
}

/// Fewer rows than a line with text below the cursor needs are not handed over: the console
/// and xterm.js would both take that line away, and not the same way (round 25 of the PR #64
/// review, finding 267). The columns are, at the rows the terminal has. With rows enough, or
/// with the line at or above the cursor, the rows are too; and the rows kept back are handed
/// over at the next keys once the line is gone. On the alternate screen the normal one counts.
#[test]
fn rows_that_would_cut_a_line_below_the_cursor_are_kept_back() {
    let (terminal, keys, seen) = terminal();
    let mut live = terminal.attach().unwrap().events;
    let draw = |bytes: &[u8]| lock(&terminal.shared).screens.process(bytes);
    // 24×80: text on row 20, the cursor on row 5.
    draw(b"[20;1Htimo-below[5;1H");
    terminal.resize(14, 80).unwrap();
    terminal.resize(19, 60).unwrap();
    assert_eq!(*lock(&seen.sizes), [(24, 60)]);
    let sizes: Vec<_> = events(&mut live)
        .into_iter()
        .filter_map(|event| match event {
            Event::Resized { rows, cols } => Some((rows, cols)),
            _ => None,
        })
        .collect();
    assert_eq!(sizes, [(24, 60)]);
    // Keys while the line is there change nothing; once it is gone, the rows go with them.
    terminal.input(b"a");
    assert_eq!(lock(&seen.sizes).len(), 1);
    draw(b"[20;1H[2K[5;1H");
    terminal.input(b"b");
    assert_eq!(
        keys.try_iter().collect::<Vec<_>>(),
        [b"a".to_vec(), b"b".to_vec()]
    );
    assert_eq!(*lock(&seen.sizes), [(24, 60), (19, 60)]);
    // Rows enough for a line.
    draw(b"[18;1Htimo-below[3;1H");
    terminal.resize(18, 60).unwrap();
    // The cursor below it: the console and xterm.js move the screen up alike.
    draw(b"[18;20H");
    terminal.resize(10, 60).unwrap();
    // The alternate screen up: the normal one has text below its cursor again.
    draw(b"[2;1H[?1049h[8;1Halt");
    terminal.resize(5, 60).unwrap();
    assert_eq!(*lock(&seen.sizes), [(24, 60), (19, 60), (18, 60), (10, 60)]);
}
