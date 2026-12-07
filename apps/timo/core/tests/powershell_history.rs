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
//! A run makes each file it uses new, in a new folder of its own, before the shell starts, and
//! removes only the files it made (round 10 of the PR #64 review, finding 132): it keeps each
//! one open, and removes what is at that name only if Windows says it is the same file (round
//! 11, finding 140). The shells write their files as UTF-8, so a folder with a name outside
//! ASCII works too (finding 143).

use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::panic::AssertUnwindSafe;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use timo_core::Terminal;
use timo_core::conpty::Command;
use timo_core::terminal::Event;
use tokio::sync::mpsc::UnboundedReceiver;
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, DELETE, FILE_DISPOSITION_INFO, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_READ_ATTRIBUTES, FileDispositionInfo, GetFileInformationByHandle,
    SetFileInformationByHandle,
};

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
    /// The files a run of this kind uses in its folder. It makes each of them new before the
    /// shell starts and removes only those it made.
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

/// A file the run made, kept open until it is removed. The handle may only read the file's
/// attributes, so the shells open and write the file as if it were not held.
struct Made {
    path: PathBuf,
    held: File,
}

/// Which file a handle is: the volume and the file index Windows gives it.
fn identity(file: &File) -> io::Result<(u32, u32, u32)> {
    // SAFETY: a plain struct of integers, filled in by the call below.
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: an open file handle, and a struct of the size the call writes.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((
        info.dwVolumeSerialNumber,
        info.nFileIndexHigh,
        info.nFileIndexLow,
    ))
}

/// Makes each of `names` new and empty in `folder`, adding each one made to `made`. A file
/// that is there already fails the run and is left as it is.
fn make(folder: &Path, names: &[&'static str], made: &mut Vec<Made>) {
    for name in names {
        let path = folder.join(name);
        let held = OpenOptions::new()
            .write(true)
            .create_new(true)
            .access_mode(FILE_READ_ATTRIBUTES)
            .open(&path)
            .unwrap_or_else(|e| panic!("cannot make {} new: {e}", path.display()));
        made.push(Made { path, held });
    }
}

/// Removes the file at `made.path` if it is the file the run made: opened without following a
/// link, compared by its file index, and removed through that same handle. Whether it was.
fn remove(made: Made) -> io::Result<bool> {
    let now = OpenOptions::new()
        .access_mode(DELETE | FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(&made.path)?;
    if identity(&now)? != identity(&made.held)? {
        return Ok(false);
    }
    let delete = FILE_DISPOSITION_INFO { DeleteFile: true };
    // SAFETY: an open handle with delete access, and the struct the class names.
    let set = unsafe {
        SetFileInformationByHandle(
            now.as_raw_handle(),
            FileDispositionInfo,
            (&delete as *const FILE_DISPOSITION_INFO).cast(),
            size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    };
    if set == 0 {
        return Err(io::Error::last_os_error());
    }
    // The file goes once both handles are closed.
    drop(now);
    drop(made.held);
    Ok(true)
}

/// Removes the files the run made, each only if it is still the file it made, then the folder
/// if nothing else is in it.
fn clean(folder: &Path, made: Vec<Made>) {
    for made in made {
        let path = made.path.clone();
        match remove(made) {
            Ok(true) => {}
            Ok(false) => println!("left {}: another file is at that name", path.display()),
            Err(e) => println!("left {} ({e})", path.display()),
        }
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
/// (round 11, finding 143).
fn setup(keep: Keep, folder: &Path) -> String {
    let history = quoted(&folder.join("history.txt"));
    let (keeping, detail) = match keep {
        Keep::SaveIncrementally | Keep::SaveAtExit => (
            format!("Set-PSReadLineOption -HistorySaveStyle {keep:?} -HistorySavePath {history}"),
            "$o.HistorySavePath",
        ),
        Keep::ExitingHandler => (
            format!(
                "Set-PSReadLineOption -HistorySaveStyle SaveNothing; \
                 Register-EngineEvent -SourceIdentifier PowerShell.Exiting -Action {{ \
                 Get-History | Out-String | Set-Content -Encoding utf8 -LiteralPath {} }} | Out-Null",
                quoted(&folder.join("exiting.txt"))
            ),
            "@(Get-EventSubscriber -SourceIdentifier PowerShell.Exiting).Count",
        ),
    };
    format!(
        "$ErrorActionPreference = 'Stop'; {keeping}; $o = Get-PSReadLineOption; \
         Set-Content -Encoding utf8 -LiteralPath {} -Value ('{{0}}|{{1}}|{{2}}' -f \
         (Get-Module PSReadLine).Version, $o.HistorySaveStyle, {detail})",
        quoted(&folder.join("state.txt"))
    )
}

/// Checks that the setup took, from what the shell wrote to `state.txt`. The version it loaded.
fn checked_setup(name: &str, keep: Keep, folder: &Path) -> String {
    let state = read(&folder.join("state.txt"));
    let fields: Vec<&str> = state.trim().split('|').collect();
    let [version, style, detail] = fields[..] else {
        panic!("{name}: the setup wrote {state:?}");
    };
    match keep {
        Keep::SaveIncrementally | Keep::SaveAtExit => {
            assert_eq!(style, format!("{keep:?}"), "{name}: history style");
            let history = folder.join("history.txt");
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

/// Runs one combination in a new folder of its own and removes the files it made.
fn kept(shell: &Path, keep: Keep, end: End) -> Seen {
    let name = shell.file_name().unwrap().to_string_lossy().into_owned();
    let folder = new_folder(&name, keep, end);
    let mut made = Vec::new();
    let seen = std::panic::catch_unwind(AssertUnwindSafe(|| {
        make(&folder, &keep.files(), &mut made);
        run(shell, keep, end, &folder)
    }));
    clean(&folder, made);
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
        written(&folder.join("state.txt"), "|"),
        "{name}: the setup did not run"
    );
    let version = checked_setup(&name.to_string(), keep, folder);
    std::thread::sleep(Duration::from_millis(500));
    // The command writes the marker to a file of its own: that it ran is read from there, not
    // from the screen.
    let marker = format!("timo-history-marker-{}", std::process::id());
    terminal.input(format!("Set-Content -Encoding utf8 ran.txt {marker}\r").as_bytes());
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
    let _ = terminal.begin_end().finish();
    // A shell that keeps it at its end has had two seconds more for it.
    std::thread::sleep(Duration::from_secs(2));
    let evidence = match keep {
        Keep::SaveIncrementally | Keep::SaveAtExit => "history.txt",
        Keep::ExitingHandler => "exiting.txt",
    };
    Seen {
        version,
        kept: read(&folder.join(evidence)).contains(&marker),
    }
}

/// The clean-up removes a file the run made, and leaves a file that took its name: it was
/// moved away, and another file was put there (round 11, finding 140).
#[test]
fn only_the_files_the_run_made_are_removed() {
    let folder = new_folder("clean", Keep::SaveIncrementally, End::ByTimo);
    let mut made = Vec::new();
    make(&folder, &["ours.txt", "taken.txt"], &mut made);
    let moved = folder.join("moved.txt");
    std::fs::rename(folder.join("taken.txt"), &moved).unwrap();
    std::fs::write(folder.join("taken.txt"), b"not the run's").unwrap();
    clean(&folder, made);
    assert!(
        !folder.join("ours.txt").exists(),
        "the run's own file is removed"
    );
    assert_eq!(
        std::fs::read(folder.join("taken.txt")).unwrap(),
        b"not the run's",
        "the file put at that name is left"
    );
    assert!(
        folder.exists(),
        "the folder is left, since files remain in it"
    );
    std::fs::remove_file(folder.join("taken.txt")).unwrap();
    std::fs::remove_file(&moved).unwrap();
    std::fs::remove_dir(&folder).unwrap();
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
