//! Whether PowerShell's history keeps the last command when Timo ends the terminal (zm-docs
//! DEC-0300), for each shell and each way its line editor, PSReadLine, saves it: compared with
//! the shell ending itself with `exit`. Not run by default: it needs Windows PowerShell and,
//! if installed, PowerShell 7, and takes about a minute.
//!
//! `cargo test -p timo-core --test powershell_history -- --ignored --nocapture`
//!
//! On Windows 11 with PSReadLine 2.4.5 in Windows PowerShell 5.1 and PowerShell 7.6, it showed:
//! with `SaveIncrementally`, the default, the command was in the history file before the end,
//! however the shell ended; with `SaveAtExit`, it was not, neither when Timo ended the shell
//! nor when the shell ended itself with `exit`.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use portable_pty::CommandBuilder;
use timo_core::Terminal;
use timo_core::terminal::Event;
use tokio::sync::mpsc::UnboundedReceiver;

const WAIT: Duration = Duration::from_secs(20);

#[derive(Clone, Copy, Debug)]
enum End {
    /// Timo ends the terminal, as 「완전히 종료」 does.
    ByTimo,
    /// The shell ends itself, and then Timo ends the terminal.
    ByExit,
}

/// Reads the terminal's events into `seen` until `done` says so or `WAIT` passed. Whether it
/// did.
fn read_until(
    events: &mut UnboundedReceiver<Event>,
    seen: &mut Vec<u8>,
    done: impl Fn(&[u8], bool) -> bool,
) -> bool {
    let deadline = Instant::now() + WAIT;
    let mut exited = false;
    while Instant::now() < deadline {
        while let Ok(event) = events.try_recv() {
            match event {
                Event::Output(bytes) => seen.extend_from_slice(&bytes),
                Event::ShellExited(_) => exited = true,
                _ => {}
            }
        }
        if done(seen, exited) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    false
}

fn count(haystack: &[u8], needle: &[u8]) -> usize {
    haystack
        .windows(needle.len())
        .filter(|w| *w == needle)
        .count()
}

/// Whether the command run last is in the history file once the shell ended. None if the
/// shell could not be started.
fn kept(shell: &str, style: &str, end: End) -> Option<bool> {
    let folder = std::env::temp_dir().join(format!(
        "timo-history-{}-{shell}-{style}-{end:?}",
        std::process::id()
    ));
    std::fs::create_dir_all(&folder).ok()?;
    let kept = run(shell, style, end, &folder);
    let _ = std::fs::remove_dir_all(&folder);
    kept
}

fn run(shell: &str, style: &str, end: End, folder: &Path) -> Option<bool> {
    let history = folder.join("history.txt");
    let mut command = CommandBuilder::new(shell);
    command.args([
        "-NoLogo",
        "-NoProfile",
        "-NoExit",
        "-Command",
        &format!(
            "Set-PSReadLineOption -HistorySaveStyle {style} -HistorySavePath '{}'",
            history.display()
        ),
    ]);
    command.cwd(folder);
    let counter = Some(PathBuf::from(env!("CARGO_BIN_EXE_timo-core")));
    let terminal = Terminal::start(30, 120, Arc::new(move || command.clone()), counter).ok()?;
    let mut events = terminal.attach().events;
    let mut seen = Vec::new();
    assert!(
        read_until(&mut events, &mut seen, |seen, _| count(seen, b"PS ") > 0),
        "{shell}: no prompt"
    );
    std::thread::sleep(Duration::from_millis(500));
    let marker = format!("timo-history-marker-{}", std::process::id());
    terminal.input(format!("echo {marker}\r").as_bytes());
    // Typed, then written by the command.
    assert!(
        read_until(&mut events, &mut seen, |seen, _| count(
            seen,
            marker.as_bytes()
        ) >= 2),
        "{shell}: the command did not run"
    );
    std::thread::sleep(Duration::from_millis(500));
    if let End::ByExit = end {
        terminal.input(b"exit\r");
        assert!(
            read_until(&mut events, &mut seen, |_, exited| exited),
            "{shell}: the shell did not end"
        );
    }
    terminal.begin_end().finish();
    // A shell that saves at its end has had two seconds for it.
    std::thread::sleep(Duration::from_secs(2));
    let saved = std::fs::read_to_string(&history).unwrap_or_default();
    Some(saved.contains(&marker))
}

#[test]
#[ignore = "needs PowerShell and takes about a minute"]
fn the_last_command_is_kept_as_well_as_the_shell_itself_keeps_it() {
    let mut ran = 0;
    for shell in ["powershell.exe", "pwsh.exe"] {
        for style in ["SaveIncrementally", "SaveAtExit"] {
            let by_timo = kept(shell, style, End::ByTimo);
            let by_exit = kept(shell, style, End::ByExit);
            let (Some(by_timo), Some(by_exit)) = (by_timo, by_exit) else {
                println!("{shell}: not started");
                continue;
            };
            println!("{shell} {style}: kept when Timo ended it {by_timo}, after exit {by_exit}");
            ran += 1;
            // Timo's end keeps whatever the shell's own end keeps.
            assert!(by_timo || !by_exit, "{shell} {style}");
            if style == "SaveIncrementally" {
                assert!(by_timo, "{shell} {style}");
            }
        }
    }
    assert!(ran > 0, "no PowerShell started");
}
