//! Tests of the pseudoconsole the core makes: the command line, and a released console that
//! closes once nothing is attached to it.

use std::io::{Read, Write};
use std::os::windows::io::AsRawHandle;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use windows_sys::Win32::System::Threading::WaitForSingleObject;

use super::*;

fn quoted(arg: &str) -> String {
    let mut line = Vec::new();
    append_quoted(OsStr::new(arg), &mut line);
    String::from_utf16(&line).unwrap()
}

#[test]
fn arguments_are_quoted_as_the_c_runtime_reads_them() {
    assert_eq!(quoted("plain"), "plain");
    assert_eq!(quoted(""), "\"\"");
    assert_eq!(quoted("two words"), "\"two words\"");
    assert_eq!(quoted("say \"hi\""), "\"say \\\"hi\\\"\"");
    assert_eq!(quoted(r"C:\a dir\"), r#""C:\a dir\\""#);
    assert_eq!(quoted(r"a\\b c"), r#""a\\b c""#);
    assert_eq!(quoted(r"no\space"), r"no\space");
}

#[test]
fn a_program_is_found_in_path_and_a_missing_one_is_an_error() {
    let cmd = Command::new("cmd").resolve().unwrap();
    assert!(cmd.is_absolute(), "{}", cmd.display());
    assert!(
        cmd.file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case("cmd.exe")),
        "{}",
        cmd.display()
    );
    let missing = Command::new("timo-test-no-such-shell").resolve();
    assert_eq!(missing.unwrap_err().kind(), io::ErrorKind::NotFound);
}

#[test]
fn an_argument_with_a_nul_is_refused() {
    let mut command = Command::new("cmd");
    command.arg("a\0b");
    assert!(command.command_line(Path::new("cmd.exe")).is_err());
}

/// A program is a full path or a bare name looked for in PATH; a path that names a folder
/// but is not full, or a program with a NUL, is refused before anything starts (round 10 of
/// the PR #64 review, finding 135).
#[test]
fn a_program_that_is_neither_a_full_path_nor_a_bare_name_is_refused() {
    for program in [
        r"tools\shell.exe",
        r".\cmd.exe",
        r"\Windows\System32\cmd.exe",
        r"C:cmd.exe",
        "cmd\0.exe",
    ] {
        let refused = Command::new(program).resolve();
        assert_eq!(
            refused.map_err(|e| e.kind()).unwrap_err(),
            io::ErrorKind::InvalidInput,
            "{program:?}"
        );
    }
    let full = Command::new("cmd").resolve().unwrap();
    assert_eq!(Command::new(&full).resolve().unwrap(), full);
}

/// What `released` started: kept until the test ends.
struct Started {
    shell: Child,
    _job: Job,
    console: PseudoConsole,
    _input: File,
    /// Gets the time the console's output ended.
    ended: mpsc::Receiver<Instant>,
}

/// Starts `line` under `cmd /d /c` in a released console and in a new job.
fn released(line: &str) -> Started {
    let Opened {
        console,
        mut input,
        mut output,
    } = open(24, 80).unwrap();
    let (ended, ended_at) = mpsc::channel();
    std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        while matches!(output.read(&mut buf), Ok(n) if n > 0) {}
        let _ = ended.send(Instant::now());
    });
    let job = Job::new().unwrap();
    let mut command = Command::new("cmd");
    command.args(["/d", "/c", line]);
    let shell = console.spawn(&command, &job).unwrap();
    console.release(Release::find().unwrap()).unwrap();
    // The console asks where the cursor is before the shell runs; the core answers that in
    // Timo (`replies`).
    input.write_all(b"\x1b[1;1R").unwrap();
    Started {
        shell,
        _job: job,
        console,
        _input: input,
        ended: ended_at,
    }
}

fn wait(child: &Child, within: Duration) -> bool {
    let ms = u32::try_from(within.as_millis()).unwrap();
    // SAFETY: a valid process handle.
    unsafe { WaitForSingleObject(child.process.as_raw_handle().cast(), ms) == 0 }
}

#[test]
fn a_released_console_closes_once_its_last_program_left() {
    // Only the shell: the console closes when it ends.
    let only = released("exit 3");
    assert!(wait(&only.shell, Duration::from_secs(10)));
    let shell_ended = Instant::now();
    let closed = only.ended.recv_timeout(Duration::from_secs(10)).unwrap();
    assert!(closed.saturating_duration_since(shell_ended) < Duration::from_secs(2));

    // A program the shell left on the console keeps it, about two seconds, until it ends.
    let left = released("start /b ping -n 3 127.0.0.1 >nul & exit 3");
    assert!(wait(&left.shell, Duration::from_secs(10)));
    let shell_ended = Instant::now();
    assert!(
        left.ended
            .recv_timeout(Duration::from_millis(1000))
            .is_err(),
        "closed while the program was attached"
    );
    let closed = left.ended.recv_timeout(Duration::from_secs(10)).unwrap();
    assert!(closed.saturating_duration_since(shell_ended) >= Duration::from_millis(1000));
}

#[test]
fn closing_a_released_console_tells_what_is_attached_to_close() {
    let started = released("ping -n 60 127.0.0.1 >nul");
    assert!(!wait(&started.shell, Duration::from_millis(500)), "it runs");
    let Started {
        shell,
        _job,
        console,
        _input,
        ended,
    } = started;
    drop(console);
    assert!(wait(&shell, Duration::from_secs(5)), "the close ended it");
    assert!(ended.recv_timeout(Duration::from_secs(5)).is_ok());
}
