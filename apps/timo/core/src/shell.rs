//! The shell the terminal starts (zm-docs DEC-0289 2-2).
//! Windows: PowerShell 7 (`pwsh.exe`) if installed, else Windows PowerShell.
//! macOS: the user's login shell (zsh by default), started as a login shell.

use std::path::PathBuf;

use portable_pty::CommandBuilder;

pub fn default_command() -> CommandBuilder {
    let mut cmd = platform_command();
    if let Some(home) = home_dir() {
        cmd.cwd(home);
    }
    cmd
}

#[cfg(windows)]
fn platform_command() -> CommandBuilder {
    let program = find_pwsh().unwrap_or_else(|| PathBuf::from("powershell.exe"));
    let mut cmd = CommandBuilder::new(program);
    cmd.arg("-NoLogo");
    cmd
}

#[cfg(windows)]
fn find_pwsh() -> Option<PathBuf> {
    let on_path = std::env::var_os("PATH")
        .into_iter()
        .flat_map(|path| std::env::split_paths(&path).collect::<Vec<_>>())
        .map(|dir| dir.join("pwsh.exe"));
    let installed = std::env::var_os("ProgramFiles")
        .map(|dir| PathBuf::from(dir).join(r"PowerShell\7\pwsh.exe"));
    on_path
        .chain(installed)
        .find(|candidate| candidate.is_absolute() && candidate.is_file())
}

#[cfg(unix)]
fn platform_command() -> CommandBuilder {
    // portable-pty starts $SHELL (or the passwd shell) as a login shell.
    let mut cmd = CommandBuilder::new_default_prog();
    // A window started from Finder has no TERM; programs need one to draw.
    cmd.env("TERM", "xterm-256color");
    cmd.env("COLORTERM", "truecolor");
    cmd
}

fn home_dir() -> Option<PathBuf> {
    let var = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var_os(var)
        .map(PathBuf::from)
        .filter(|path| path.is_dir())
}
