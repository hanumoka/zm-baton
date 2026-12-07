//! What PowerShell keeps of the last command when Timo ends the terminal (zm-docs DEC-0300),
//! compared with the shell ending itself with `exit`, for each installed shell and three ways
//! to keep it: PSReadLine saving each command as it runs (`SaveIncrementally`, the default),
//! PSReadLine saving at the shell's end (`SaveAtExit`), and a handler of the shell's own end
//! (`PowerShell.Exiting`) writing `Get-History`. Not run by default: it needs Windows
//! PowerShell and, if installed, PowerShell 7, and takes about two minutes.
//!
//! `cargo test -p timo-core --test powershell_history -- --ignored --nocapture`
//!
//! Each run checks that its setup took (the history style, and the history file or the end
//! handler, read back from the shell) and that the command ran (a file it wrote). Each
//! combination prints the PSReadLine version each of its two runs loaded and whether the
//! command was kept. What it showed is in the README ("What PowerShell keeps when Timo ends
//! it"): Timo's end closes the console first, as closing a tab of Windows Terminal does, and
//! PowerShell then ends without running its end handlers.
//!
//! A run makes each file it uses new before the shell starts, under a name of its own in the
//! temp folder, and removes only the files it made (round 10 of the PR #64 review, finding
//! 132). One call makes each file and opens the handle the run keeps, so the run knows from
//! the start which file it made (round 13, finding 157). While the run holds it, the shells
//! write it by its name, and nobody can rename or remove it, so what they write goes to the
//! file the run made (round 13, finding 158). The shells get the temp folder by the path
//! Windows gives for it, which has no link in it; before a shell starts, the run checks that
//! the path of each file leads to the file it holds through folders none of which is a link,
//! and stops if not. While it holds the files, Windows renames none of the folders above them
//! and makes none of them a junction (round 14, finding 168). A second handle to each file,
//! opened from the first and not by a name, is that file to the end: the run removes the file
//! through it, under whatever name it has then, and nothing else (round 11, finding 140;
//! round 14, finding 169). The run makes no folder; the test of the path makes its own stand-in
//! folders, each made and opened by one call. The shells write their files as UTF-8, so a temp
//! folder with a name outside ASCII works too (round 11, finding 143).

#[path = "powershell_history/files.rs"]
mod files;

use std::cell::RefCell;
use std::fs::OpenOptions;
use std::io::{self, Read};
use std::panic::AssertUnwindSafe;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use files::{
    Files, Folder, Hold, Made, clean, fixed, keep, make, make_folder, make_with, move_new,
    no_link_above, point, real_folder, remove, remove_folder, remove_kept,
};
use timo_core::Terminal;
use timo_core::conpty::Command;
use timo_core::terminal::Event;
use tokio::sync::mpsc::UnboundedReceiver;

const WAIT: Duration = Duration::from_secs(20);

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

impl Keep {
    /// The files a run of this kind uses. It makes each of them new before the shell starts
    /// and removes only those it made.
    fn files(self) -> [&'static str; 3] {
        match self {
            Self::SaveIncrementally | Self::SaveAtExit => ["state.txt", "ran.txt", "history.txt"],
            Self::ExitingHandler => ["state.txt", "ran.txt", "exiting.txt"],
        }
    }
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

/// What the file holds, as UTF-8 without the byte order mark Windows PowerShell writes; empty
/// if there is none. A read that fails otherwise fails the test.
fn read(path: &Path) -> String {
    match std::fs::read(path) {
        Ok(bytes) => {
            let text = String::from_utf8_lossy(&bytes);
            text.strip_prefix('\u{feff}').unwrap_or(&text).to_owned()
        }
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

/// The command the shell runs at its start: how it keeps the history; then, read back from
/// the shell, the PSReadLine version it loaded, the history style it uses, and the history
/// file or the number of end handlers, written to `state.txt` as `version|style|detail`. Any
/// error stops it before it writes that. Each file is written as UTF-8: Windows PowerShell
/// would otherwise write the system's code page, and a path outside ASCII would not read back
/// (round 11, finding 143). The shells write with `[IO.File]::WriteAllText`, which writes UTF-8
/// and lets the run hold the file: `Set-Content` does not open a file another handle may read
/// (round 13, finding 158). The end handler writes each command line whole: `Get-History |
/// Out-String` makes a table cut at the console's width, which cuts the marker off the end of
/// the command that writes it to a full path.
fn setup(keep: Keep, files: &Files) -> String {
    let history = quoted(&files.path("history.txt"));
    let (keeping, detail) = match keep {
        Keep::SaveIncrementally | Keep::SaveAtExit => (
            format!("Set-PSReadLineOption -HistorySaveStyle {keep:?} -HistorySavePath {history}"),
            "$o.HistorySavePath",
        ),
        Keep::ExitingHandler => (
            format!(
                "Set-PSReadLineOption -HistorySaveStyle SaveNothing; \
                 Register-EngineEvent -SourceIdentifier PowerShell.Exiting -Action {{ \
                 [IO.File]::WriteAllText({}, \
                 ((Get-History | ForEach-Object CommandLine) -join [Environment]::NewLine)) \
                 }} | Out-Null",
                quoted(&files.path("exiting.txt"))
            ),
            "@(Get-EventSubscriber -SourceIdentifier PowerShell.Exiting).Count",
        ),
    };
    format!(
        "$ErrorActionPreference = 'Stop'; {keeping}; $o = Get-PSReadLineOption; \
         [IO.File]::WriteAllText({}, ('{{0}}|{{1}}|{{2}}' -f \
         (Get-Module PSReadLine).Version, $o.HistorySaveStyle, {detail}))",
        quoted(&files.path("state.txt"))
    )
}

/// Checks that the setup took, from what the shell wrote to `state.txt`. The version it loaded.
fn checked_setup(name: &str, keep: Keep, files: &Files) -> String {
    let state = read(&files.path("state.txt"));
    let fields: Vec<&str> = state.trim().split('|').collect();
    let [version, style, detail] = fields[..] else {
        panic!("{name}: the setup wrote {state:?}");
    };
    match keep {
        Keep::SaveIncrementally | Keep::SaveAtExit => {
            assert_eq!(style, format!("{keep:?}"), "{name}: history style");
            let history = files.path("history.txt");
            assert!(
                detail.eq_ignore_ascii_case(&history.display().to_string()),
                "{name}: history file {detail}, not {}",
                history.display()
            );
        }
        Keep::ExitingHandler => {
            assert_eq!(style, "SaveNothing", "{name}: history style");
            assert_eq!(detail, "1", "{name}: end handlers");
        }
    }
    version.to_owned()
}

/// The temp folder, by the path Windows gives for it (`files::real_folder`).
fn temp() -> PathBuf {
    let temp = std::env::temp_dir();
    real_folder(&temp).unwrap_or_else(|e| panic!("the temp folder {}: {e}", temp.display()))
}

/// Runs one combination with files of its own and removes the files it made. If the path of a
/// file may not lead to the file the run holds, it stops before the shell starts.
fn kept(shell: &Path, keep: Keep, end: End) -> Seen {
    let name = shell.file_name().unwrap().to_string_lossy().into_owned();
    let folder = temp();
    let (files, made) = make(
        &folder,
        &format!("{name}-{keep:?}-{end:?}"),
        &keep.files(),
        Hold::InPlace,
    )
    .unwrap_or_else(|not| panic!("{name}: {}", not.why));
    if let Err(e) = fixed(&made) {
        let left = clean(made);
        panic!(
            "{name}: a path the shell would write by may not lead to the file the run holds              ({e}); no shell started; left: {left:?}"
        );
    }
    let seen =
        std::panic::catch_unwind(AssertUnwindSafe(|| run(shell, keep, end, &folder, &files)));
    clean(made);
    seen.unwrap_or_else(|panic| std::panic::resume_unwind(panic))
}

fn run(shell: &Path, keep: Keep, end: End, folder: &Path, files: &Files) -> Seen {
    let name = shell.display();
    let mut command = Command::new(shell);
    command.args([
        "-NoLogo",
        "-NoProfile",
        "-NoExit",
        "-Command",
        &setup(keep, files),
    ]);
    command.cwd(folder);
    let terminal = Terminal::start(30, 120, Arc::new(move || command.clone()))
        .unwrap_or_else(|e| panic!("{name}: cannot start: {e}"));
    let mut events = terminal.attach().unwrap().events;
    let mut seen = Vec::new();
    assert!(
        read_until(&mut events, &mut seen, |seen, _| seen
            .windows(3)
            .any(|w| w == b"PS ")),
        "{name}: no prompt"
    );
    assert!(
        written(&files.path("state.txt"), "|"),
        "{name}: the setup did not run"
    );
    let version = checked_setup(&name.to_string(), keep, files);
    std::thread::sleep(Duration::from_millis(500));
    // The command writes the marker to a file of its own: that it ran is read from there, not
    // from the screen.
    let marker = format!("timo-history-marker-{}", std::process::id());
    let ran = files.path("ran.txt");
    terminal.input(format!("[IO.File]::WriteAllText({}, '{marker}')\r", quoted(&ran)).as_bytes());
    assert!(written(&ran, &marker), "{name}: the command did not run");
    std::thread::sleep(Duration::from_millis(500));
    if end == End::ByExit {
        terminal.input(b"exit\r");
        assert!(
            read_until(&mut events, &mut seen, |_, exited| exited),
            "{name}: the shell did not end"
        );
    }
    let _ = terminal.begin_end().finish();
    // A shell that keeps it at its end has had two seconds more for it.
    std::thread::sleep(Duration::from_secs(2));
    let evidence = match keep {
        Keep::SaveIncrementally | Keep::SaveAtExit => "history.txt",
        Keep::ExitingHandler => "exiting.txt",
    };
    Seen {
        version,
        kept: read(&files.path(evidence)).contains(&marker),
    }
}

/// The clean-up removes the files the run made, under whatever names they have then, and
/// leaves the files that took their names (round 11, finding 140). It removes each through a
/// handle opened from the one that made it, and compares no names and no identifiers: a file
/// that has a name or an identifier the run's file had is not the run's (round 14, finding
/// 169). One file of the run is moved away and another file is put at its name; another is
/// removed by someone else, and a file is put at its name. Its files may be moved, unlike those
/// of a run.
#[test]
fn only_the_files_the_run_made_are_removed() {
    let (files, made) = make(
        &temp(),
        "clean",
        &["ours.txt", "moved.txt", "gone.txt"],
        Hold::Movable,
    )
    .unwrap();
    let moved_to = files.path("elsewhere.txt");
    move_new(&files.path("moved.txt"), &moved_to).unwrap();
    std::fs::remove_file(files.path("gone.txt")).unwrap();
    let put: Vec<Made> = ["moved.txt", "gone.txt"]
        .into_iter()
        .map(|name| {
            let path = files.path(name);
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
                .unwrap();
            io::Write::write_all(&mut file, b"not the run's").unwrap();
            Made::new(path, file).unwrap()
        })
        .collect();

    let left = clean(made);
    assert!(left.is_empty(), "{left:?}");
    assert!(
        !files.path("ours.txt").exists(),
        "the run's own file is removed"
    );
    assert!(
        !moved_to.exists(),
        "the run's file is removed under its new name"
    );
    for put in put {
        assert_eq!(
            std::fs::read(&put.path).unwrap(),
            b"not the run's",
            "the file put at {} is left",
            put.path.display()
        );
        let path = put.path.clone();
        remove(put).unwrap();
        assert!(!path.exists());
    }
}

/// A file a run holds is written by its name, as the shells write it, and nobody can rename or
/// remove it meanwhile: what is written goes to the file the run made (round 13 of the PR #64
/// review, finding 158).
#[test]
fn a_file_the_run_holds_keeps_its_name_and_takes_what_is_written() {
    let (files, mut made) = make(&temp(), "held", &["held.txt"], Hold::InPlace).unwrap();
    let path = files.path("held.txt");
    assert!(
        move_new(&path, &files.path("elsewhere.txt")).is_err(),
        "the held file was renamed"
    );
    assert!(
        std::fs::remove_file(&path).is_err(),
        "the held file was removed"
    );
    std::fs::write(&path, b"written by name").unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"written by name");
    remove(made.pop().unwrap()).unwrap();
    assert!(!path.exists());
}

/// A file already at a name the run would use is left as it is: the call that makes a file
/// fails on a name that is taken, so the run never takes another file for its own, and it
/// uses names of another prefix (round 13 of the PR #64 review, finding 157).
#[test]
fn a_file_already_at_a_name_the_run_would_use_is_left_as_it_is() {
    let folder = temp();
    let first = Files {
        prefix: folder.join(format!("timo-history-{}-taken-0-", std::process::id())),
    };
    let mut there = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(first.path("b.txt"))
        .unwrap();
    io::Write::write_all(&mut there, b"not the run's").unwrap();
    let there = Made::new(first.path("b.txt"), there).unwrap();

    let (files, made) = make(&folder, "taken", &["a.txt", "b.txt"], Hold::InPlace).unwrap();
    assert_ne!(files.prefix, first.prefix, "another prefix");
    assert!(
        !first.path("a.txt").exists(),
        "what the run made under the taken prefix is removed"
    );
    assert_eq!(std::fs::read(&there.path).unwrap(), b"not the run's");
    assert!(clean(made).is_empty());
    assert!(!files.path("a.txt").exists() && !files.path("b.txt").exists());
    remove(there).unwrap();
}

/// If no second handle can be opened to a file it made, `make` removes the files it made
/// before, leaves that file and names it, makes no more, and returns: it does not panic, and
/// leaves nothing unsaid (round 14 of the PR #64 review, finding 173). The failure is made up
/// for the second of three files; the test keeps the handle it did open, to remove that file.
#[test]
fn a_file_with_no_handle_to_remove_it_by_is_left_and_named() {
    let opened = RefCell::new(None);
    let made = make_with(
        &temp(),
        "unkept",
        &["a.txt", "b.txt", "c.txt"],
        Hold::InPlace,
        |file, number| {
            let kept = keep(file)?;
            if number == 1 {
                opened.replace(Some(kept));
                return Err(io::Error::other("made up by the test"));
            }
            Ok(kept)
        },
    );
    let Err(not) = made else {
        panic!("every file was made")
    };
    let left = not.left.expect("the file left is named");
    let named = left.display().to_string();
    assert!(named.ends_with("b.txt"), "{named}");
    assert!(
        not.why.contains(&named) && not.why.contains("made up by the test"),
        "{}",
        not.why
    );
    let sibling = |name: &str| PathBuf::from(format!("{}{name}", &named[..named.len() - 5]));
    assert!(
        !sibling("a.txt").exists(),
        "the file made before it is removed"
    );
    assert!(left.exists(), "the file is left");
    assert!(!sibling("c.txt").exists(), "no more is made");
    remove_kept(opened.take().unwrap()).unwrap();
    assert!(!left.exists());
}

/// The path the shells get leads to the file the run holds for the whole run, even when the
/// temp folder is reached through a link that is then changed (round 14 of the PR #64 review,
/// finding 168). The test makes its own stand-ins in the temp folder: a folder `outer` with a
/// folder `inner` in it, and a junction `link` to `inner`, which it takes for the temp folder.
/// 1. The run's folder is `inner` by its own path, not by the path through `link`.
/// 2. The check passes for the file the run holds, and refuses the path through `link`.
/// 3. While the file is held, Windows renames neither `inner` nor `outer` (error 5), and does
///    not make `inner` a junction (error 145).
/// 4. `link` is made to lead to `outer`: what is written by the run's path still goes to the
///    file the run holds.
#[test]
fn the_path_the_shells_get_leads_to_the_held_file_while_a_link_to_it_changes() {
    let temp = temp();
    let named = |name: &str| {
        temp.join(format!(
            "timo-history-{}-stand-in-{name}",
            std::process::id()
        ))
    };
    let outer = make_folder(&named("outer")).unwrap();
    let inner = make_folder(&outer.path.join("inner"));
    let link = make_folder(&named("link"));
    let checked = std::panic::catch_unwind(AssertUnwindSafe(|| {
        through_a_link(&outer, inner.as_ref().unwrap(), link.as_ref().unwrap())
    }));
    // The junction first: removing it leaves the folder it leads to, which is removed next.
    let mut left = Vec::new();
    for folder in [link, inner].into_iter().flatten().chain([outer]) {
        let path = folder.path.clone();
        if let Err(e) = remove_folder(folder) {
            left.push(format!("{} ({e})", path.display()));
        }
    }
    checked.unwrap_or_else(|panic| std::panic::resume_unwind(panic));
    assert!(left.is_empty(), "left {left:?}");
}

fn through_a_link(outer: &Folder, inner: &Folder, link: &Folder) {
    point(link, &inner.path).unwrap();
    let folder = real_folder(&link.path).unwrap();
    assert_eq!(folder, inner.path, "the run's folder by its own path");
    let (files, made) = make(&folder, "stand-in", &["held.txt"], Hold::InPlace).unwrap();
    let checked = std::panic::catch_unwind(AssertUnwindSafe(|| {
        let held = files.path("held.txt");
        fixed(&made).unwrap();
        let through_link = link.path.join(held.file_name().unwrap());
        let refused = no_link_above(&through_link).unwrap_err();
        assert!(refused.to_string().contains("is a link"), "{refused}");

        for folder in [inner, outer] {
            let mut moved = folder.path.clone().into_os_string();
            moved.push("-moved");
            let renamed = move_new(&folder.path, Path::new(&moved)).unwrap_err();
            assert_eq!(
                renamed.raw_os_error(),
                Some(5),
                "{}: {renamed}",
                folder.path.display()
            );
        }
        let pointed = point(inner, &outer.path).unwrap_err();
        assert_eq!(pointed.raw_os_error(), Some(145), "{pointed}");

        point(link, &outer.path).unwrap();
        std::fs::write(&held, b"written by the run's path").unwrap();
        let mut got = Vec::new();
        (&made[0].held).read_to_end(&mut got).unwrap();
        assert_eq!(got, b"written by the run's path");
        assert!(!through_link.exists(), "the link leads elsewhere now");
    }));
    let left = clean(made);
    checked.unwrap_or_else(|panic| std::panic::resume_unwind(panic));
    assert!(left.is_empty(), "{left:?}");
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
                "{name} {keep:?}: set up and ran both times; PSReadLine {} when Timo ended it, \
                 {} with exit; kept when Timo ended it {}, after exit {}",
                by_timo.version, by_exit.version, by_timo.kept, by_exit.kept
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
