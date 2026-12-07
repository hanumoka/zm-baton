//! Counting the processes attached to a terminal's console, as Windows itself lists them.
//!
//! Once the shell ended, the terminal's console may close only when nothing is attached to it:
//! closing it tells each program still attached to close (`ClosePseudoConsole`). The core
//! finds what is attached by asking each process which console it is on (`procs::Console`),
//! which misses a process the core cannot open, and answers nothing once Windows no longer
//! says which console the shell had. Only a process attached to the console can ask Windows
//! for its own list of the console's processes (`GetConsoleProcessList`), and the core has no
//! console.
//!
//! So the core starts `timo-core` again in the console, with `COUNT_ARGUMENT` alone:
//! 1. That process ignores Ctrl+C, so a key typed meanwhile does not end it. If it cannot, it
//!    ends with 1 at once.
//! 2. It asks Windows for the console's processes, itself included.
//! 3. It ends with `COUNTED` plus the count without itself. It writes nothing, also when
//!    something fails, so the terminal shows nothing of it.
//!
//! The core waits up to two seconds for it. Any other end, or none, counts as not known.
//!
//! While that process runs, another program could attach to the console through it
//! (`AttachConsole` with its pid) after it counted. So when Windows counts none, the core
//! looks once more itself, after that process ended (`attached`). What it cannot open and
//! attached in those few milliseconds is not seen (hardening backlog H-144).

use std::io;
use std::path::Path;
use std::time::Duration;

use portable_pty::CommandBuilder;

use crate::procs::Hold;

/// The only argument of a `timo-core` started to count (`count_and_exit`).
pub const COUNT_ARGUMENT: &str = "--count-console-clients";

/// The high bits of the exit code of a count; the low 16 bits are the count.
const COUNTED: u32 = 0x7140_0000;
const COUNT_BITS: u32 = 0xFFFF;

/// How long the core waits for a count.
const COUNT_WAIT: Duration = Duration::from_secs(2);

/// Run in a `timo-core` started with `COUNT_ARGUMENT` inside a terminal's console: never
/// returns. Ends with `COUNTED` plus how many other processes are attached to the console, or
/// with 1 if it cannot ignore Ctrl+C or Windows did not say.
pub fn count_and_exit() -> ! {
    use windows_sys::Win32::System::Console::{GetConsoleProcessList, SetConsoleCtrlHandler};

    // SAFETY: plain call; no handler and TRUE: this process ignores Ctrl+C.
    if unsafe { SetConsoleCtrlHandler(None, 1) } == 0 {
        std::process::exit(1);
    }
    let mut pids = [0u32; 64];
    // SAFETY: the buffer holds `pids.len()` ids. A list longer than that is not stored, but
    // its length is still returned, and only the length is used.
    let attached = unsafe { GetConsoleProcessList(pids.as_mut_ptr(), pids.len() as u32) };
    let code = match attached.checked_sub(1) {
        Some(others) => COUNTED | others.min(COUNT_BITS),
        None => 1,
    };
    std::process::exit(code as i32)
}

/// What an exit code of the counting process says: the count, or None if it is not a count.
pub fn decode(code: Option<u32>) -> Option<usize> {
    let code = code?;
    (code & !COUNT_BITS == COUNTED).then_some((code & COUNT_BITS) as usize)
}

/// Starts `counter` (a `timo-core`) with `COUNT_ARGUMENT` through `spawn`, which starts a
/// process in the terminal's console, and waits for its count. None if it could not start,
/// did not end within two seconds (it is then ended), or did not end with a count.
pub fn count(
    counter: &Path,
    spawn: impl FnOnce(CommandBuilder) -> io::Result<Box<dyn portable_pty::Child + Send + Sync>>,
) -> Option<usize> {
    let mut command = CommandBuilder::new(counter);
    command.arg(COUNT_ARGUMENT);
    if let Some(folder) = counter.parent() {
        command.cwd(folder);
    }
    let child = spawn(command).ok()?;
    let hold = Hold::of(child.as_raw_handle()?).ok()?;
    if hold.wait_for(COUNT_WAIT).ok()? {
        return decode(hold.wait().ok()?);
    }
    hold.terminate();
    let _ = hold.wait_for(COUNT_WAIT);
    None
}

/// How many programs are attached to the console, from what the core finds itself (`found`,
/// None if it cannot find out) and Windows' own count (`counted`, asked only when needed).
/// 1. A program the core found is attached, so a count of one or more stands.
/// 2. None or zero may have missed a program the core cannot open, so then Windows counts.
/// 3. If Windows counts none, the core looks once more: a program may have attached through
///    the counting process after it counted. One the core finds then stands.
pub fn attached(
    mut found: impl FnMut() -> Option<usize>,
    counted: impl FnOnce() -> Option<usize>,
) -> Option<usize> {
    if let Some(n) = found().filter(|n| *n > 0) {
        return Some(n);
    }
    match counted()? {
        0 => Some(found().unwrap_or(0)),
        n => Some(n),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_exit_code_that_is_a_count_counts() {
        assert_eq!(decode(Some(COUNTED)), Some(0));
        assert_eq!(decode(Some(COUNTED | 3)), Some(3));
        // Ended another way: by Ctrl+C, by force, or Windows did not say.
        assert_eq!(decode(Some(1)), None);
        assert_eq!(decode(Some(0xC000_013A)), None);
        assert_eq!(decode(Some(259)), None);
        assert_eq!(decode(None), None);
    }

    /// What the core finds, one answer per look.
    fn looks(answers: &[Option<usize>]) -> impl FnMut() -> Option<usize> {
        let mut answers = answers.iter().copied();
        move || answers.next().expect("looked once too often")
    }

    #[test]
    fn windows_is_asked_unless_the_core_found_a_program_itself() {
        let never = || panic!("not asked");
        assert_eq!(attached(looks(&[Some(2)]), never), Some(2));
        // The core found none, or could not find out: a program it cannot open may be there.
        assert_eq!(attached(looks(&[Some(0)]), || Some(1)), Some(1));
        assert_eq!(attached(looks(&[Some(0)]), || None), None);
    }

    #[test]
    fn a_program_that_attached_after_windows_counted_none_is_found() {
        // It attached through the counting process after that process counted.
        assert_eq!(attached(looks(&[Some(0), Some(1)]), || Some(0)), Some(1));
        assert_eq!(attached(looks(&[None, Some(1)]), || Some(0)), Some(1));
        // Nothing attached: the console may close.
        assert_eq!(attached(looks(&[Some(0), Some(0)]), || Some(0)), Some(0));
        assert_eq!(attached(looks(&[None, None]), || Some(0)), Some(0));
    }
}
