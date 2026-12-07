//! What PowerShell keeps of the last command when Timo ends the terminal (zm-docs DEC-0300),
//! compared with the shell ending itself with `exit`, for each installed shell and three ways
//! to keep it: PSReadLine saving each command as it runs (`SaveIncrementally`, the default),
//! PSReadLine saving at the shell's end (`SaveAtExit`), and a handler of the shell's own end
//! (`PowerShell.Exiting`) writing `Get-History`. Not run by default: it needs Windows
//! PowerShell and, if installed, PowerShell 7, and takes about two minutes.
//!
//! `cargo test -p timo-core --test powershell_history -- --ignored --nocapture`
//!
//! Each combination prints the PSReadLine version the shell loaded, whether the command ran
//! (a file it wrote) and whether it was kept. What it showed is in the README ("What PowerShell
//! keeps when Timo ends it"): Timo's end closes the console first, as closing a tab of
//! Windows Terminal does, and PowerShell then ends without running its end handlers.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use timo_core::Terminal;
use timo_core::conpty::Command;
use timo_core::terminal::Event;
use tokio::sync::mpsc::UnboundedReceiver;

const WAIT: Duration = Duration::from_secs(20);

/// The files a run writes in its folder; nothing else is removed.
const FILES: [&str; 4] = ["history.txt", "exiting.txt", "ran.txt", "version.txt"];

#[derive(Clone, Copy, Debug, PartialEq)]
enum End {
    /// Timo ends the terminal, as 「완전히 종료」 does.
    ByTimo,
    /// The shell ends itself, and then Timo ends the terminal.
    ByExit,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Keep {
    SaveIncrementally,
    SaveAtExit,
    /// A `PowerShell.Exiting` handler writes `Get-History` to `exiting.txt`.
    ExitingHandler,
}

/// What one run showed.
struct Seen {
    version: String,
    kept: bool,
}

/// The installed `shell`: in a folder of PATH, or for PowerShell 7 where it installs itself.
fn installed(shell: &str) -> Option<PathBuf> {
    let on_path: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|path| {
            std::env::split_paths(&path)
                .map(|dir| dir.join(shell))
                .collect()
        })
        .unwrap_or_default();
    let own = std::env::var_os("ProgramFiles")
        .map(|dir| PathBuf::from(dir).join(r"PowerShell\7").join(shell));
    on_path
        .into_iter()
        .chain(own)
        .find(|candidate| candidate.is_absolute() && candidate.is_file())
}

/// A new, empty folder of this run's own: never one that was there before.
fn new_folder(shell: &str, keep: Keep, end: End) -> PathBuf {
    for n in 0..100 {
        let folder = std::env::temp_dir().join(format!(
            "timo-history-{}-{shell}-{keep:?}-{end:?}-{n}",
            std::process::id()
        ));
        match std::fs::create_dir(&folder) {
            Ok(()) => return folder,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => panic!("cannot make {}: {e}", folder.display()),
        }
    }
    panic!("no new folder for {shell} {keep:?} {end:?}");
}

/// Removes the files a run writes, then the folder if nothing else is in it.
fn clean(folder: &Path) {
    for name in FILES {
        let _ = std::fs::remove_file(folder.join(name));
    }
    if let Err(e) = std::fs::remove_dir(folder) {
        println!("left {} ({e})", folder.display());
    }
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

/// What the file holds; empty if there is none. A read that fails otherwise fails the test.
fn read(path: &Path) -> String {
    match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
        Err(e) => panic!("cannot read {}: {e}", path.display()),
    }
}

/// Waits up to `WAIT` until the file holds `text`. Whether it did.
fn written(path: &Path, text: &str) -> bool {
    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline {
        if read(path).contains(text) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    false
}

/// `path` as a PowerShell string in single quotes.
fn quoted(path: &Path) -> String {
    format!("'{}'", path.display().to_string().replace('\'', "''"))
}

/// The command the shell runs at its start: how it keeps the history, and the PSReadLine
/// version it loaded.
fn setup(keep: Keep, folder: &Path) -> String {
    let history = quoted(&folder.join("history.txt"));
    let keeping = match keep {
        Keep::SaveIncrementally | Keep::SaveAtExit => {
            format!("Set-PSReadLineOption -HistorySaveStyle {keep:?} -HistorySavePath {history}")
        }
        Keep::ExitingHandler => format!(
            "Set-PSReadLineOption -HistorySaveStyle SaveNothing; \
             Register-EngineEvent -SourceIdentifier PowerShell.Exiting -Action {{ \
             Get-History | Out-String | Set-Content -LiteralPath {} }} | Out-Null",
            quoted(&folder.join("exiting.txt"))
        ),
    };
    format!(
        "{keeping}; Set-Content -LiteralPath {} -Value (Get-Module PSReadLine).Version",
        quoted(&folder.join("version.txt"))
    )
}

/// Runs one combination in a new folder of its own and removes what it wrote.
fn kept(shell: &Path, keep: Keep, end: End) -> Seen {
    let name = shell.file_name().unwrap().to_string_lossy().into_owned();
    let folder = new_folder(&name, keep, end);
    let seen = std::panic::catch_unwind(|| run(shell, keep, end, &folder));
    clean(&folder);
    seen.unwrap_or_else(|panic| std::panic::resume_unwind(panic))
}

fn run(shell: &Path, keep: Keep, end: End, folder: &Path) -> Seen {
    let name = shell.display();
    let mut command = Command::new(shell);
    command.args([
        "-NoLogo",
        "-NoProfile",
        "-NoExit",
        "-Command",
        &setup(keep, folder),
    ]);
    command.cwd(folder);
    let terminal = Terminal::start(30, 120, Arc::new(move || command.clone()))
        .unwrap_or_else(|e| panic!("{name}: cannot start: {e}"));
    let mut events = terminal.attach().events;
    let mut seen = Vec::new();
    assert!(
        read_until(&mut events, &mut seen, |seen, _| seen
            .windows(3)
            .any(|w| w == b"PS ")),
        "{name}: no prompt"
    );
    assert!(
        written(&folder.join("version.txt"), "."),
        "{name}: the setup did not run"
    );
    std::thread::sleep(Duration::from_millis(500));
    // The command writes the marker to a file of its own: that it ran is read from there, not
    // from the screen.
    let marker = format!("timo-history-marker-{}", std::process::id());
    terminal.input(format!("Set-Content ran.txt {marker}\r").as_bytes());
    assert!(
        written(&folder.join("ran.txt"), &marker),
        "{name}: the command did not run"
    );
    std::thread::sleep(Duration::from_millis(500));
    if end == End::ByExit {
        terminal.input(b"exit\r");
        assert!(
            read_until(&mut events, &mut seen, |_, exited| exited),
            "{name}: the shell did not end"
        );
    }
    terminal.begin_end().finish();
    // A shell that keeps it at its end has had two seconds more for it.
    std::thread::sleep(Duration::from_secs(2));
    let evidence = match keep {
        Keep::SaveIncrementally | Keep::SaveAtExit => "history.txt",
        Keep::ExitingHandler => "exiting.txt",
    };
    Seen {
        version: read(&folder.join("version.txt")).trim().to_owned(),
        kept: read(&folder.join(evidence)).contains(&marker),
    }
}

#[test]
#[ignore = "needs PowerShell and takes about two minutes"]
fn what_powershell_keeps_when_timo_ends_it_and_when_it_ends_itself() {
    let shells: Vec<PathBuf> = ["powershell.exe", "pwsh.exe"]
        .into_iter()
        .filter_map(|shell| {
            let found = installed(shell);
            if found.is_none() {
                println!("{shell}: not installed, not run");
            }
            found
        })
        .collect();
    assert!(
        shells.iter().any(|shell| shell.ends_with("powershell.exe")),
        "Windows PowerShell is not installed"
    );
    for shell in &shells {
        let name = shell.file_name().unwrap().to_string_lossy();
        for keep in [
            Keep::SaveIncrementally,
            Keep::SaveAtExit,
            Keep::ExitingHandler,
        ] {
            let by_timo = kept(shell, keep, End::ByTimo);
            let by_exit = kept(shell, keep, End::ByExit);
            println!(
                "{name} PSReadLine {} {keep:?}: ran both times; kept when Timo ended it {}, \
                 after exit {}",
                by_timo.version, by_timo.kept, by_exit.kept
            );
            match keep {
                // Written as it runs: kept however the shell ends.
                Keep::SaveIncrementally => assert!(by_timo.kept && by_exit.kept, "{name}"),
                // Timo's end keeps whatever the shell's own end keeps.
                Keep::SaveAtExit => assert!(by_timo.kept || !by_exit.kept, "{name}"),
                // The handler runs when the shell ends itself. When its console closes,
                // PowerShell ends without running it: the loss the README states.
                Keep::ExitingHandler => {
                    assert!(by_exit.kept, "{name}: the handler did not run at exit");
                    assert!(
                        !by_timo.kept,
                        "{name}: the handler ran at the console's close; the README says it \
                         does not: correct it"
                    );
                }
            }
        }
    }
}
