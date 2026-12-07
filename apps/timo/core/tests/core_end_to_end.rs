//! The core end to end, with the real default shell, over the real channel: attach and see
//! output, find a running program, attach again and read the record of the output, then shut
//! down and check the program is gone (zm-docs DEC-0289 2, DEC-0290 1, DEC-0300). Also: a
//! window of another protocol version is refused before it can ask for anything, the shell's
//! last output comes before the news that it ended, a client that attaches later gets its exit
//! code at the same place in the record, a size asked for once the shell ended changes neither
//! the record nor the windows, a shell that cannot be restarted leaves the record, and a
//! program the shell left on its console keeps the terminal until it ends: Windows
//! closes the console once nothing is attached to it (`conpty`). A program the shell started
//! in a console of its own through another program that ended is still listed once the shell
//! ended (the terminal's job, `procs::Job`), and two windows that ask to quit at once both get
//! the list before the core ends it with the terminal.

use std::future::Future;
use std::num::NonZeroU16;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use timo_core::conpty::Command;
use timo_core::{default_shell, serve};
use timo_ipc::{
    BoxConn, ConnectError, Control, Endpoint, Frame, FrameCodec, PROTOCOL_VERSION, Programs,
    connect,
};
use tokio::time::timeout;
use tokio_util::codec::Framed;

mod folders;
use folders::Own;

type Conn = Framed<BoxConn, FrameCodec>;

const ROWS: u16 = 30;
const COLS: u16 = 100;
const WAIT: Duration = Duration::from_secs(30);

const LONG_COMMAND: &str = "ping -n 120 127.0.0.1\r";
const LONG_PROGRAM: &str = "ping";

async fn open(endpoint: &Endpoint) -> Conn {
    let deadline = Instant::now() + WAIT;
    let conn = loop {
        match connect(endpoint).await {
            Ok(conn) => break conn,
            Err(ConnectError::NotRunning) if Instant::now() < deadline => {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            Err(e) => panic!("cannot connect: {e}"),
        }
    };
    let mut conn = Framed::new(conn, FrameCodec::new());
    conn.send(Frame::Control(Control::Hello {
        protocol: PROTOCOL_VERSION,
        client: "test".into(),
    }))
    .await
    .unwrap();
    match conn.next().await {
        Some(Ok(Frame::Control(Control::Welcome { .. }))) => conn,
        other => panic!("expected Welcome, got {other:?}"),
    }
}

fn size(n: u16) -> NonZeroU16 {
    NonZeroU16::new(n).unwrap()
}

/// A client-side screen, to read what the core sent.
struct Screen {
    parser: vt100::Parser,
}

impl Screen {
    fn new(rows: u16, cols: u16) -> Self {
        Self {
            parser: vt100::Parser::new(size(rows), size(cols), 2000),
        }
    }

    fn text(&self) -> String {
        self.parser.screen().contents()
    }
}

/// Reads output into `screen` until `done` says the text is there. The core answers the
/// terminal's queries itself, as the window expects, so this client answers none.
async fn read_until(conn: &mut Conn, screen: &mut Screen, done: impl Fn(&str) -> bool) {
    let result = timeout(WAIT, async {
        while !done(&screen.text()) {
            match conn.next().await {
                Some(Ok(Frame::Output(bytes))) => screen.parser.process(&bytes),
                Some(Ok(Frame::Control(Control::Resized { rows, cols }))) => {
                    screen.parser.set_size(size(rows), size(cols));
                }
                Some(Ok(_)) => {}
                other => panic!("connection ended: {other:?}"),
            }
        }
    })
    .await;
    assert!(result.is_ok(), "timed out; screen:\n{}", screen.text());
}

/// Attaches as the window does: reads the record into a screen of the size it began with,
/// changing the size where it says, then asks for this client's size. The core answers with
/// `Resized`, which `read_until` applies.
async fn attach(conn: &mut Conn) -> Screen {
    let (screen, _) = attach_and_end(conn).await;
    conn.send(Frame::Control(Control::Resize {
        cols: COLS,
        rows: ROWS,
    }))
    .await
    .unwrap();
    screen
}

/// Reads the record, and returns the screen and the exit code if the record says the shell
/// has ended (`None` if it does not).
async fn attach_and_end(conn: &mut Conn) -> (Screen, Option<Option<u32>>) {
    conn.send(Frame::Control(Control::Attach {})).await.unwrap();
    let mut screen = loop {
        match conn.next().await {
            Some(Ok(Frame::Control(Control::Attached { rows, cols }))) => {
                break Screen::new(rows, cols);
            }
            Some(Ok(_)) => {}
            other => panic!("expected Attached, got {other:?}"),
        }
    };
    let mut ended = None;
    loop {
        match conn.next().await {
            Some(Ok(Frame::Output(bytes))) => {
                assert!(ended.is_none(), "output after the shell ended");
                screen.parser.process(&bytes);
            }
            Some(Ok(Frame::Control(Control::Resized { rows, cols }))) => {
                screen.parser.set_size(size(rows), size(cols));
            }
            Some(Ok(Frame::Control(Control::ShellExited { code }))) => ended = Some(code),
            Some(Ok(Frame::Control(Control::Live))) => break,
            other => panic!("expected the record, got {other:?}"),
        }
    }
    (screen, ended)
}

/// A window of another protocol version is refused in the handshake: the core reads nothing
/// it sends after its `Hello`, so its `Shutdown` ends nothing. The core may close the
/// connection before the `Shutdown` is written, so that write may fail; the `Hello` may not.
/// The version before this one is a window of version 6, which does not remember a core it
/// asked to end and could attach to it again before it read the request (round 16 of the
/// PR #64 review, finding 188).
async fn another_version_is_refused(endpoint: &Endpoint) {
    let conn = connect(endpoint).await.unwrap();
    let mut conn = Framed::new(conn, FrameCodec::new());
    let hello = Frame::Control(Control::Hello {
        protocol: PROTOCOL_VERSION - 1,
        client: "an older window".into(),
    });
    conn.send(hello).await.unwrap();
    let _ = conn.send(Frame::Control(Control::Shutdown)).await;
    let mut answers = Vec::new();
    timeout(WAIT, async {
        while let Some(Ok(frame)) = conn.next().await {
            answers.push(frame);
        }
    })
    .await
    .expect("the core did not close the connection");
    assert!(
        matches!(&answers[..], [Frame::Control(Control::Error { message })] if message.contains("protocol")),
        "{answers:?}"
    );
}

/// Sends `Shutdown` and returns what the core says ran (`ShuttingDown`).
async fn shut_down(conn: &mut Conn) -> Programs {
    conn.send(Frame::Control(Control::Shutdown)).await.unwrap();
    timeout(WAIT, async {
        loop {
            match conn.next().await {
                Some(Ok(Frame::Control(Control::ShuttingDown(programs)))) => return programs,
                Some(Ok(_)) => {}
                other => panic!("expected an answer to Shutdown, got {other:?}"),
            }
        }
    })
    .await
    .expect("no answer to Shutdown")
}

/// After `shut_down`: reads until the core says the end is over (`Finished`), and returns
/// whether it read the terminal's output to its end (round 11, finding 138).
async fn finished(conn: &mut Conn) -> bool {
    timeout(WAIT, async {
        loop {
            match conn.next().await {
                Some(Ok(Frame::Control(Control::Finished { output_read_to_end }))) => {
                    return output_read_to_end;
                }
                Some(Ok(_)) => {}
                other => panic!("expected the end to be over, got {other:?}"),
            }
        }
    })
    .await
    .expect("the core did not say that the end is over")
}

async fn query_programs(endpoint: &Endpoint) -> timo_ipc::Programs {
    let mut conn = open(endpoint).await;
    conn.send(Frame::Control(Control::QueryPrograms))
        .await
        .unwrap();
    loop {
        match conn.next().await {
            Some(Ok(Frame::Control(Control::Programs(programs)))) => return programs,
            Some(Ok(_)) => {}
            other => panic!("expected Programs, got {other:?}"),
        }
    }
}

/// Runs a test on a runtime of its own, for at most two minutes. Whatever it left running is
/// given five seconds and then left behind, so a test that fails or hangs fails, and does not
/// hang the run while the runtime waits for it.
fn within_two_minutes(test: impl Future<Output = ()>) {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        // The timer is made inside the runtime, which it needs.
        runtime.block_on(async { timeout(Duration::from_secs(120), test).await })
    }));
    runtime.shutdown_timeout(Duration::from_secs(5));
    match outcome {
        Ok(finished) => finished.expect("the test did not finish within two minutes"),
        Err(panic) => resume_unwind(panic),
    }
}

fn is_running(pid: u32) -> bool {
    let Ok(mut system) = sysinfo::System::new() else {
        return true;
    };
    let pid = sysinfo::Pid::from_u32(pid);
    system.refresh_processes(sysinfo::ProcessesToUpdate::Some(&[pid]), true);
    system.process(pid).is_some()
}

#[test]
fn the_terminal_survives_detach_and_ends_on_shutdown() {
    within_two_minutes(survives_detach_and_ends_on_shutdown());
}

async fn survives_detach_and_ends_on_shutdown() {
    let endpoint = Endpoint::for_test(&format!("e2e-{}", std::process::id())).unwrap();
    let core = {
        let endpoint = endpoint.clone();
        tokio::spawn(async move { serve(&endpoint, default_shell()).await })
    };

    // 1. Attach and run a command. The size this client asked for comes back as `Resized`,
    //    at its place in the output, for every client.
    let mut first = open(&endpoint).await;
    let mut screen = attach(&mut first).await;
    let resized = timeout(WAIT, async {
        loop {
            match first.next().await {
                Some(Ok(Frame::Output(bytes))) => screen.parser.process(&bytes),
                Some(Ok(Frame::Control(Control::Resized { rows, cols }))) => return (rows, cols),
                Some(Ok(_)) => {}
                other => panic!("connection ended: {other:?}"),
            }
        }
    })
    .await
    .expect("no Resized");
    assert_eq!(resized, (ROWS, COLS));
    screen.parser.set_size(size(ROWS), size(COLS));
    first
        .send(Frame::Input("echo timo-marker-1\r".into()))
        .await
        .unwrap();
    read_until(&mut first, &mut screen, |text| {
        text.matches("timo-marker-1").count() >= 2
    })
    .await;

    // Each step is noted, so a run that fails says where (shown only on failure).
    eprintln!("step 2: query while idle");
    // 2. Nothing but the shell is running.
    let idle = query_programs(&endpoint).await;
    assert!(idle.known, "the core should know: {idle:?}");
    assert!(
        !idle
            .programs
            .iter()
            .any(|p| p.name.to_lowercase().contains(LONG_PROGRAM)),
        "{idle:?}"
    );

    eprintln!("step 3: start {LONG_PROGRAM}");
    // 3. Start a long command and close the window's connection.
    first.send(Frame::Input(LONG_COMMAND.into())).await.unwrap();
    let deadline = Instant::now() + WAIT;
    let running = loop {
        let programs = query_programs(&endpoint).await;
        if let Some(program) = programs
            .programs
            .iter()
            .find(|p| p.name.to_lowercase().contains(LONG_PROGRAM))
        {
            break program.clone();
        }
        assert!(
            Instant::now() < deadline,
            "{LONG_PROGRAM} never showed up: {programs:?}"
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    };
    drop(first);

    eprintln!("step 4: attach again");
    // 4. Attach again: the record alone puts the earlier output on the screen, and the
    //    shell still runs.
    let mut second = open(&endpoint).await;
    let screen = attach(&mut second).await;
    assert!(
        screen.text().contains("timo-marker-1"),
        "the record should show the earlier output:\n{}",
        screen.text()
    );
    assert!(
        is_running(running.pid),
        "{LONG_PROGRAM} should still run after the client left"
    );

    eprintln!("step 5: shut down");
    // 5. The window asked and the person agreed: the core reports the program, ends it with
    //    everything else in the terminal, and stops serving.
    let reported = shut_down(&mut second).await;
    assert!(reported.known, "{reported:?}");
    assert!(
        reported.programs.iter().any(|p| p.pid == running.pid),
        "{reported:?}"
    );
    assert!(
        finished(&mut second).await,
        "the core read the terminal's output to its end"
    );
    timeout(WAIT, core)
        .await
        .expect("the core did not stop")
        .unwrap()
        .unwrap();
    eprintln!("step 6: the core stopped; wait for {LONG_PROGRAM} to end");
    let deadline = Instant::now() + Duration::from_secs(10);
    while is_running(running.pid) {
        assert!(
            Instant::now() < deadline,
            "{LONG_PROGRAM} is still running after shutdown"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[test]
fn the_exit_code_follows_the_last_output_and_a_failed_restart_keeps_the_record() {
    within_two_minutes(exit_code_follows_the_last_output());
}

async fn exit_code_follows_the_last_output() {
    let endpoint = Endpoint::for_test(&format!("e2e-exit-{}", std::process::id())).unwrap();
    // The first shell is the real one; no later one can be started.
    let starts = Arc::new(AtomicUsize::new(0));
    let command: timo_core::ShellCommand = Arc::new(move || {
        if starts.fetch_add(1, Ordering::SeqCst) == 0 {
            (default_shell())()
        } else {
            Command::new("timo-test-no-such-shell")
        }
    });
    let core = {
        let endpoint = endpoint.clone();
        tokio::spawn(async move { serve(&endpoint, command).await })
    };

    // 0. A window of another protocol version asks to shut down: it is refused, and the
    //    shell still runs and answers below.
    let mut first = open(&endpoint).await;
    another_version_is_refused(&endpoint).await;

    // 1. The shell prints a line and ends with code 7. The quotes keep the typed line from
    //    showing the marker: only the output does.
    let mut screen = attach(&mut first).await;
    first
        .send(Frame::Input("echo timo-\"last\"; exit 7\r".into()))
        .await
        .unwrap();
    let code = timeout(WAIT, async {
        loop {
            match first.next().await {
                Some(Ok(Frame::Output(bytes))) => screen.parser.process(&bytes),
                Some(Ok(Frame::Control(Control::Resized { rows, cols }))) => {
                    screen.parser.set_size(size(rows), size(cols));
                }
                Some(Ok(Frame::Control(Control::ShellExited { code }))) => return code,
                Some(Ok(_)) => {}
                other => panic!("connection ended: {other:?}"),
            }
        }
    })
    .await
    .expect("the shell did not end");
    assert_eq!(code, Some(7));
    assert!(
        screen.text().contains("timo-last"),
        "the last output should come before the end:\n{}",
        screen.text()
    );

    // 2. A smaller window asks for its size: no window is told, and the record keeps the last
    //    screen at its size (round 20 of the PR #64 review, finding 224). No new shell can be
    //    started: the client is told, and nothing is reset. The core answers in turn, so a
    //    size it sent would come before the answer.
    first
        .send(Frame::Control(Control::Resize { cols: 59, rows: 10 }))
        .await
        .unwrap();
    first.send(Frame::Control(Control::Restart)).await.unwrap();
    let answer = timeout(WAIT, async {
        loop {
            match first.next().await {
                Some(Ok(Frame::Control(
                    control @ (Control::Error { .. }
                    | Control::RestartFailed { .. }
                    | Control::ShellStarted),
                ))) => {
                    return control;
                }
                Some(Ok(Frame::Output(bytes))) => {
                    panic!("output after a failed restart: {bytes:?}")
                }
                Some(Ok(Frame::Control(Control::Resized { rows, cols }))) => {
                    panic!("a size once the shell ended: {rows}x{cols}")
                }
                Some(Ok(_)) => {}
                other => panic!("connection ended: {other:?}"),
            }
        }
    })
    .await
    .expect("no answer to Restart");
    assert!(
        matches!(answer, Control::RestartFailed { .. }),
        "{answer:?}"
    );

    // 3. A client that attaches now reads the same output and the same exit code.
    let mut second = open(&endpoint).await;
    let (later, ended) = attach_and_end(&mut second).await;
    assert!(later.text().contains("timo-last"), "{}", later.text());
    assert_eq!(later.parser.screen().size(), (size(ROWS), size(COLS)));
    assert_eq!(ended, Some(Some(7)));

    // 4. Nothing runs: the core says so and ends. The window still attached is told that it
    // had all of the output, and the core exits only once it closed its connection (round 17
    // of the PR #64 review, finding 197).
    let reported = shut_down(&mut second).await;
    assert!(
        reported.known && reported.programs.is_empty(),
        "{reported:?}"
    );
    timeout(WAIT, async {
        loop {
            match first.next().await {
                Some(Ok(Frame::Control(Control::Ended))) => return,
                Some(Ok(_)) => {}
                other => panic!("expected Ended, got {other:?}"),
            }
        }
    })
    .await
    .expect("the window attached was not told that the output ended");
    drop(first);
    timeout(WAIT, core)
        .await
        .expect("the core did not stop")
        .unwrap()
        .unwrap();
}

#[test]
fn a_program_the_shell_left_on_its_console_keeps_the_terminal_until_it_ends() {
    within_two_minutes(a_program_left_keeps_the_terminal());
}

/// Marks the directory the test of a program left runs its helpers in. Run anywhere else
/// (`cargo test -- --ignored`), they do nothing.
const LEFT_MARK: &str = "timo-e2e-left";

/// The parent's pid, which the shell of the test of a program left gives the program it leaves.
const LEFT_PARENT: &str = "TIMO_E2E_LEFT_PARENT";

/// The shell starts a program on its console and ends. That program waits until Windows says
/// the shell's process ended, writes its last line on row 24, puts the cursor back on row 1 and
/// says so there, and holds the console until the test lets it go (a file `go` in the shell's
/// directory). Both are this test binary again (`left_on_the_console_shell`,
/// `left_on_the_console_program`). No wait of theirs is a fixed delay: the program left waits
/// for the shell's end as Windows signals it, then for the file `go`, so it runs until the test
/// is done with it. Each wait ends at `WAIT` (30 s) all the same: then the program ends with
/// code 9 (round 22 of the PR #64 review, finding 247: a program that ended before the size
/// was asked for passed a core that sent it; round 23, finding 252: a program alone on the
/// console is not yet a shell Windows says ended; round 24, finding 265).
async fn a_program_left_keeps_the_terminal() {
    let endpoint = Endpoint::for_test(&format!("e2e-left-{}", std::process::id())).unwrap();
    let mut own = Own::new("timo-e2e-left");
    let dir = own.dir.clone();
    own.make(LEFT_MARK, b"");
    let command: timo_core::ShellCommand = {
        let dir = dir.clone();
        Arc::new(move || {
            let mut command = Command::new(std::env::current_exe().unwrap());
            command.args([
                "--ignored",
                "--exact",
                "left_on_the_console_shell",
                "--nocapture",
            ]);
            command.cwd(&dir);
            command
        })
    };
    let core = {
        let endpoint = endpoint.clone();
        tokio::spawn(async move { serve(&endpoint, command).await })
    };
    let mut conn = open(&endpoint).await;
    let mut screen = attach(&mut conn).await;
    read_until(&mut conn, &mut screen, |text| {
        text.contains("timo-left-alone")
    })
    .await;

    // Windows said the shell ended, and the program it left holds the console. A smaller window
    // asks for its size: the console keeps its size for that program, no window is told, and
    // the size waits for the next shell (round 21 of the PR #64 review, finding 232; round 22,
    // finding 240). The core answers in turn, so the size was dealt with before the list came.
    conn.send(Frame::Control(Control::Resize { cols: 59, rows: 10 }))
        .await
        .unwrap();
    conn.send(Frame::Control(Control::QueryPrograms))
        .await
        .unwrap();
    timeout(WAIT, async {
        loop {
            match conn.next().await {
                Some(Ok(Frame::Control(Control::Programs(_)))) => return,
                Some(Ok(Frame::Control(Control::Resized { rows: 10, cols: 59 }))) => {
                    panic!("a size while a program the shell left holds the terminal")
                }
                Some(Ok(Frame::Control(Control::ShellExited { .. }))) => {
                    panic!("the end was told while a program the shell left holds the terminal")
                }
                Some(Ok(_)) => {}
                other => panic!("connection ended: {other:?}"),
            }
        }
    })
    .await
    .expect("no list");

    // Then the program leaves, Windows closes the console, and the end is told.
    own.make("go", b"");
    let code = timeout(WAIT, async {
        loop {
            match conn.next().await {
                Some(Ok(Frame::Control(Control::ShellExited { code }))) => return code,
                Some(Ok(Frame::Control(Control::Resized { rows: 10, cols: 59 }))) => {
                    panic!("a size while a program the shell left holds the terminal")
                }
                Some(Ok(_)) => {}
                other => panic!("connection ended: {other:?}"),
            }
        }
    })
    .await
    .expect("the end was never told");
    assert_eq!(code, Some(3));

    // A larger window that attaches now reads the last line where it was written.
    let mut later = open(&endpoint).await;
    let (last, ended) = attach_and_end(&mut later).await;
    let row_24 = last.parser.screen().rows(0, 80).nth(23).unwrap_or_default();
    assert!(row_24.starts_with("timo-final-row"), "{}", last.text());
    assert_eq!(ended, Some(Some(3)));
    drop(later);

    // Then a new shell may start, at the size asked for: the window is told before
    // `ShellStarted`.
    conn.send(Frame::Control(Control::Restart)).await.unwrap();
    let mut resized = false;
    let answer = timeout(WAIT, async {
        loop {
            match conn.next().await {
                Some(Ok(Frame::Control(
                    control @ (Control::Error { .. }
                    | Control::RestartFailed { .. }
                    | Control::ShellStarted),
                ))) => return control,
                Some(Ok(Frame::Control(Control::Resized { rows: 10, cols: 59 }))) => {
                    resized = true;
                }
                Some(Ok(_)) => {}
                other => panic!("connection ended: {other:?}"),
            }
        }
    })
    .await
    .expect("no answer to Restart");
    assert!(matches!(answer, Control::ShellStarted), "{answer:?}");
    assert!(resized, "the new shell is not at the size asked for");
    shut_down(&mut conn).await;
    timeout(WAIT, core)
        .await
        .expect("the core did not stop")
        .unwrap()
        .unwrap();
    drop(own);
}

/// Run as the shell by the test of a program left: starts `left_on_the_console_program` on its
/// console, and ends with code 3.
#[test]
#[ignore = "a helper: the test of a program left runs it as its shell"]
fn left_on_the_console_shell() {
    if !std::path::Path::new(LEFT_MARK).exists() {
        return;
    }
    std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            "left_on_the_console_program",
            "--nocapture",
        ])
        .env(LEFT_PARENT, std::process::id().to_string())
        .spawn()
        .unwrap();
    std::process::exit(3);
}

/// The program the shell leaves on its console, in the test of a program left.
#[test]
#[ignore = "a helper: the shell of the test of a program left starts it"]
fn left_on_the_console_program() {
    use std::io::Write;
    use windows_sys::Win32::Foundation::WAIT_OBJECT_0;
    use windows_sys::Win32::System::Console::{
        ENABLE_VIRTUAL_TERMINAL_PROCESSING, GetConsoleMode, GetStdHandle, STD_OUTPUT_HANDLE,
        SetConsoleMode,
    };
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
    };

    if !std::path::Path::new(LEFT_MARK).exists() {
        return;
    }
    let Some(parent) = std::env::var(LEFT_PARENT)
        .ok()
        .and_then(|pid| pid.parse().ok())
    else {
        std::process::exit(8);
    };
    // Out of the test's folder, so that a test that failed removes it while this still waits.
    let go = std::env::current_dir().unwrap().join("go");
    let _ = std::env::set_current_dir(std::env::temp_dir());
    let deadline = Instant::now() + WAIT;
    let until = |done: &dyn Fn() -> bool| {
        while !done() {
            if Instant::now() > deadline {
                std::process::exit(9);
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    // Until Windows says the shell's process ended. The core keeps a handle on it, so its pid
    // names no other process meanwhile, also once it ended.
    // SAFETY: a pid, and the access asked for; the handle is closed when this process ends.
    let shell = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, parent) };
    if shell.is_null() {
        std::process::exit(7);
    }
    // SAFETY: a valid process handle.
    if unsafe { WaitForSingleObject(shell, WAIT.as_millis() as u32) } != WAIT_OBJECT_0 {
        std::process::exit(9);
    }
    // SAFETY: this process's own output handle, and the mode read from it.
    unsafe {
        let out = GetStdHandle(STD_OUTPUT_HANDLE);
        let mut mode = 0;
        GetConsoleMode(out, &mut mode);
        SetConsoleMode(out, mode | ENABLE_VIRTUAL_TERMINAL_PROCESSING);
    }
    let mut out = std::io::stdout();
    out.write_all(b"\x1b[24;1Htimo-final-row\x1b[1;1Htimo-left-alone")
        .unwrap();
    out.flush().unwrap();
    until(&|| go.exists());
    std::process::exit(0);
}

#[test]
fn a_program_the_shell_started_outside_its_console_is_listed_and_ended_with_the_terminal() {
    within_two_minutes(started_outside_the_console());
}

async fn started_outside_the_console() {
    let endpoint = Endpoint::for_test(&format!("e2e-outside-{}", std::process::id())).unwrap();
    // The shell starts a program in a console of its own, which starts a program in another
    // console and ends at once; that program outlives both, and the shell ends. Its parent no
    // longer runs.
    let command: timo_core::ShellCommand = Arc::new(|| {
        let mut command = Command::new("cmd");
        command.args([
            "/d",
            "/c",
            "start /min cmd /d /c start /min ping -n 120 127.0.0.1 & exit 3",
        ]);
        command
    });
    let core = {
        let endpoint = endpoint.clone();
        tokio::spawn(async move { serve(&endpoint, command).await })
    };
    let mut first = open(&endpoint).await;
    // Nothing is attached to the terminal's console, so it closes and the end is told: in the
    // record if the shell ended before this client attached, else live.
    let (_, ended) = attach_and_end(&mut first).await;
    let code = match ended {
        Some(code) => code,
        None => timeout(WAIT, async {
            loop {
                match first.next().await {
                    Some(Ok(Frame::Control(Control::ShellExited { code }))) => return code,
                    Some(Ok(_)) => {}
                    other => panic!("connection ended: {other:?}"),
                }
            }
        })
        .await
        .expect("the end was never told"),
    };
    assert_eq!(code, Some(3));
    // The program runs, once the program between started it, and is listed.
    let deadline = Instant::now() + WAIT;
    let ping = loop {
        let listed = query_programs(&endpoint).await;
        assert!(listed.known, "{listed:?}");
        let found = listed
            .programs
            .iter()
            .find(|p| p.name.to_lowercase().contains(LONG_PROGRAM))
            .cloned();
        match found {
            Some(ping) => break ping,
            None if Instant::now() < deadline => {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            None => panic!("{LONG_PROGRAM} is not listed: {listed:?}"),
        }
    };
    assert!(is_running(ping.pid));
    // Two windows ask to quit at once: both are told what ran, and it ends with the terminal.
    let mut second = open(&endpoint).await;
    let (one, other) = tokio::join!(shut_down(&mut first), shut_down(&mut second));
    assert_eq!(one, other);
    assert!(one.programs.iter().any(|p| p.pid == ping.pid), "{one:?}");
    let (one, other) = tokio::join!(finished(&mut first), finished(&mut second));
    assert!(
        one && other,
        "both requests are told the output was read to its end: {one}, {other}"
    );
    timeout(WAIT, core)
        .await
        .expect("the core did not stop")
        .unwrap()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while is_running(ping.pid) {
        assert!(
            Instant::now() < deadline,
            "{LONG_PROGRAM} is still running after shutdown"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// A window attached when the core takes the end gets all of the last output, however slowly
/// it reads, also when it is not the window that asked to end: the core tells it that it had
/// all of the output (`Ended`) and exits only once it closed its connection (round 17 of the
/// PR #64 review, finding 197: such a window got 73,728 of 1,048,589 bytes in the half second
/// the core gave its connections). Both windows are live before the output starts, so from
/// the start marker on they get the same output: the slow window's bytes are compared with the
/// fast window's, through the end, with what the shell wrote until its console closed. The
/// fast window is let go of first, so the core waits for the slow one alone (round 18, finding
/// 214). Whether a piece of that output was written after the core took the end, this test
/// does not tell: the test of the terminal `a_window_attached_as_the_end_comes_is_waited_for`
/// writes output only once the end was taken (round 19, finding 221).
#[test]
fn a_window_attached_at_the_end_gets_all_of_the_last_output_however_slowly_it_reads() {
    within_two_minutes(a_slow_window_gets_the_last_output());
}

async fn a_slow_window_gets_the_last_output() {
    let endpoint = Endpoint::for_test(&format!("e2e-slow-{}", std::process::id())).unwrap();
    let core = {
        let endpoint = endpoint.clone();
        tokio::spawn(async move { serve(&endpoint, default_shell()).await })
    };
    let mut fast = open(&endpoint).await;
    attach(&mut fast).await;
    // Live, then it reads nothing until well after the core took the end.
    let mut slow = open(&endpoint).await;
    slow.send(Frame::Control(Control::Attach {})).await.unwrap();
    timeout(WAIT, async {
        while let Some(Ok(frame)) = slow.next().await {
            if frame == Frame::Control(Control::Live) {
                return;
            }
        }
        panic!("the slow window was not attached");
    })
    .await
    .expect("no Live for the slow window");
    // About a megabyte of numbered lines between two markers the typed line does not show,
    // then a line every 10 ms until the terminal ends.
    fast.send(Frame::Input(
        "'timo-' + 'start-214'; 1..16000 | % { '{0:d5} {1}' -f $_, ('x' * 54) }; \
         'timo-' + 'mid-214'; while ($true) { 'after'; Start-Sleep -Milliseconds 10 }\r"
            .into(),
    ))
    .await
    .unwrap();
    let mut fast_bytes = Vec::new();
    timeout(WAIT, async {
        loop {
            match fast.next().await {
                Some(Ok(Frame::Output(output))) => {
                    fast_bytes.extend_from_slice(&output);
                    let tail = fast_bytes.len().saturating_sub(output.len() + 16);
                    if find(&fast_bytes[tail..], b"timo-mid-214").is_some() {
                        return;
                    }
                }
                Some(Ok(_)) => {}
                other => panic!("the fast window ended: {other:?}"),
            }
        }
    })
    .await
    .expect("the output did not come");

    let mut asking = open(&endpoint).await;
    shut_down(&mut asking).await;
    assert!(
        finished(&mut asking).await,
        "the output was read to its end"
    );
    let fast_bytes = until_ended(&mut fast, fast_bytes).await;
    drop(fast);
    // Twice the half second the core gave its connections before.
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(
        !core.is_finished(),
        "the core waits for the slow window alone"
    );
    let slow_bytes = until_ended(&mut slow, Vec::new()).await;
    let from = |bytes: &[u8]| {
        let at = find(bytes, b"timo-start-214").expect("no start marker");
        bytes[at..].to_vec()
    };
    let (fast_part, slow_part) = (from(&fast_bytes), from(&slow_bytes));
    assert!(fast_part.len() > 900_000, "{} bytes", fast_part.len());
    assert!(find(&fast_part, b"timo-mid-214").is_some());
    assert!(
        find(&fast_part, b"after").is_some(),
        "no output after the marker"
    );
    assert!(
        slow_part == fast_part,
        "the slow window got {} bytes from the start marker, the fast one {}; they differ from \
         byte {}",
        slow_part.len(),
        fast_part.len(),
        slow_part
            .iter()
            .zip(&fast_part)
            .position(|(a, b)| a != b)
            .unwrap_or(slow_part.len().min(fast_part.len()))
    );
    drop(slow);
    timeout(WAIT, core)
        .await
        .expect("the core did not stop once the windows closed")
        .unwrap()
        .unwrap();
}

/// Where `needle` first is in `bytes`.
fn find(bytes: &[u8], needle: &[u8]) -> Option<usize> {
    bytes
        .windows(needle.len())
        .position(|piece| piece == needle)
}

/// Reads `conn` until the core says the output ended, and returns `bytes` with the output.
async fn until_ended(conn: &mut Conn, mut bytes: Vec<u8>) -> Vec<u8> {
    timeout(WAIT, async {
        loop {
            match conn.next().await {
                Some(Ok(Frame::Output(output))) => bytes.extend_from_slice(&output),
                Some(Ok(Frame::Control(Control::Ended))) => return,
                Some(Ok(_)) => {}
                other => panic!("ended after {} bytes: {other:?}", bytes.len()),
            }
        }
    })
    .await
    .expect("not told that the output ended");
    bytes
}
