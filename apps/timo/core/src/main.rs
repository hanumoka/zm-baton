//! `timo-core`: started by the Timo window when no core is running for this user.

use std::process::ExitCode;

use timo_core::console_clients::{COUNT_ARGUMENT, count_and_exit};
use timo_core::{ServeError, default_shell, is_window_marker, serve};
use timo_ipc::{BindError, Endpoint};

fn main() -> ExitCode {
    let narrowed = load_dlls_only_from_trusted_folders();
    let arguments: Vec<_> = std::env::args_os().skip(1).collect();
    // Started by a core inside its terminal's console, to count what is attached to it. What
    // it writes would show in the terminal, so it writes nothing: a failure ends it with 1,
    // which is no count.
    if arguments == [COUNT_ARGUMENT] {
        if narrowed.is_err() {
            std::process::exit(1);
        }
        count_and_exit();
    }
    if let Err(e) = narrowed {
        eprintln!("timo-core: cannot narrow the DLL search: {e}");
    }
    // The window's marker is the only argument; it changes nothing in the core.
    if let Some(argument) = arguments
        .iter()
        .find(|argument| !is_window_marker(argument))
    {
        eprintln!("timo-core: unknown argument {argument:?}");
        return ExitCode::FAILURE;
    }
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(e) => {
            eprintln!("timo-core: cannot start: {e}");
            return ExitCode::FAILURE;
        }
    };
    let code = runtime.block_on(async {
        let endpoint = match Endpoint::for_current_user() {
            Ok(endpoint) => endpoint,
            Err(e) => {
                eprintln!("timo-core: cannot find this user's endpoint: {e}");
                return ExitCode::FAILURE;
            }
        };
        let counter = std::env::current_exe().ok();
        match serve(&endpoint, default_shell(), counter).await {
            Ok(()) => ExitCode::SUCCESS,
            // Two windows started a core at the same time; the other one won.
            Err(ServeError::Bind(BindError::AlreadyRunning)) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("timo-core: {e} ({})", endpoint.describe());
                ExitCode::FAILURE
            }
        }
    });
    // The PTY threads may still be blocked reading; ending the process ends them.
    std::process::exit(if code == ExitCode::SUCCESS { 0 } else { 1 })
}

/// portable-pty loads `conpty.dll` by name. Windows would also look in the current folder
/// and in PATH, so a `conpty.dll` planted there would run inside the core. From here on,
/// DLLs load only from this executable's folder and the system folders.
fn load_dlls_only_from_trusted_folders() -> std::io::Result<()> {
    use windows_sys::Win32::System::LibraryLoader::{
        LOAD_LIBRARY_SEARCH_DEFAULT_DIRS, SetDefaultDllDirectories,
    };
    // SAFETY: plain call with a documented flag.
    if unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_DEFAULT_DIRS) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}
