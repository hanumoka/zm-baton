//! Process checks for the quit flow. Which core may be ended by force is decided in
//! `core_client` (zm-baton AGENTS.md 6-3); this module only reads processes.
//!
//! Processes are compared by pid and start time, the core's rule (timo-core `procs`), so a
//! later process that reuses a pid is never taken for an earlier one. A process the OS does
//! not describe is never taken for one that has ended.

use std::sync::Mutex;
use std::time::Duration;

use timo_core::procs::{self as core_procs, Liveness};
use timo_ipc::ProgramInfo;
use tokio::time::Instant;

/// The running `timo-core` process with this pid, with its start time.
pub fn core_process(pid: u32) -> Option<ProgramInfo> {
    core_procs::lookup(pid).filter(|process| process.name.eq_ignore_ascii_case("timo-core.exe"))
}

/// Every process under the core: its terminal host, the shell and what runs in it.
/// None if that cannot be known (see `timo_core::procs::descendants`).
pub fn under_core(core: &ProgramInfo) -> Option<Vec<ProgramInfo>> {
    core_procs::descendants(core)
}

/// Of some programs, those still running and those the OS did not describe, each once.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Left {
    pub running: Vec<ProgramInfo>,
    pub unknown: Vec<ProgramInfo>,
}

impl Left {
    pub fn is_empty(&self) -> bool {
        self.running.is_empty() && self.unknown.is_empty()
    }
}

/// Sorts `programs` by `liveness`; ended ones are left out.
pub fn left_of(programs: &[ProgramInfo], liveness: impl Fn(&ProgramInfo) -> Liveness) -> Left {
    let mut left = Left::default();
    for program in programs {
        if left.running.contains(program) || left.unknown.contains(program) {
            continue;
        }
        match liveness(program) {
            Liveness::Running => left.running.push(program.clone()),
            Liveness::Unknown => left.unknown.push(program.clone()),
            Liveness::Ended => {}
        }
    }
    left
}

pub fn still_running(programs: &[ProgramInfo]) -> Left {
    left_of(programs, core_procs::liveness)
}

/// How long the window looks for programs still running once the core ended: ending the core
/// closes the terminal, and the programs in it usually end within a moment.
const LOOK: Duration = Duration::from_secs(2);
/// The pause between two looks.
const PAUSE: Duration = Duration::from_millis(200);

/// Looks at `programs` until none runs or two seconds passed, and returns those still running
/// or not described (round 14 of the PR #64 review, finding 175):
/// 1. The first look starts at once.
/// 2. A pause never runs past the two seconds, and no look starts once they passed: the last
///    look is the answer.
///
/// A look that started is not stopped, so the answer can come later than two seconds by the
/// time one look over every program takes.
pub async fn still_running_after(programs: &[ProgramInfo]) -> Left {
    left_by(programs, Instant::now() + LOOK, still_running).await
}

async fn left_by(
    programs: &[ProgramInfo],
    deadline: Instant,
    look: impl Fn(&[ProgramInfo]) -> Left,
) -> Left {
    let mut left = look(programs);
    loop {
        let now = Instant::now();
        if left.is_empty() || now >= deadline {
            return left;
        }
        tokio::time::sleep(PAUSE.min(deadline - now)).await;
        if Instant::now() >= deadline {
            return left;
        }
        left = look(programs);
    }
}

/// Programs a request to quit could not check, because it went back: the person did not end
/// the core by force, the core was not this window's, or it could not be ended. The next
/// request in this window process checks them too, also when the core has gone by then
/// (round 14 of the PR #64 review, finding 174).
static KEPT: Mutex<Vec<ProgramInfo>> = Mutex::new(Vec::new());

/// Keeps `programs` for the next request to quit, each once.
pub fn keep_for_later(programs: &[ProgramInfo]) {
    let mut kept = KEPT.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    for program in programs {
        if !kept.contains(program) {
            kept.push(program.clone());
        }
    }
}

/// `programs` and those kept for this request, each once. What was kept is given once.
pub fn with_kept(mut programs: Vec<ProgramInfo>) -> Vec<ProgramInfo> {
    let kept = std::mem::take(&mut *KEPT.lock().unwrap_or_else(|poisoned| poisoned.into_inner()));
    for program in kept {
        if !programs.contains(&program) {
            programs.push(program);
        }
    }
    programs
}

#[cfg(test)]
mod tests {
    use super::*;

    fn program(pid: u32) -> ProgramInfo {
        ProgramInfo {
            pid,
            name: format!("p{pid}"),
            start_time: 1,
        }
    }

    #[test]
    fn a_program_that_cannot_be_read_is_kept_apart_not_dropped() {
        let programs = [program(1), program(2), program(3), program(1)];
        let left = left_of(&programs, |p| match p.pid {
            1 => Liveness::Running,
            2 => Liveness::Unknown,
            _ => Liveness::Ended,
        });
        assert_eq!(left.running, vec![program(1)]);
        assert_eq!(left.unknown, vec![program(2)]);
        assert!(left_of(&[program(3)], |_| Liveness::Ended).is_empty());
    }

    /// How many looks started before the deadline, and how many after it.
    type Counts = std::sync::Arc<Mutex<(u32, u32)>>;

    /// A look that takes `each` and finds a program running every time, and its counts.
    fn counted(deadline: Instant, each: Duration) -> (impl Fn(&[ProgramInfo]) -> Left, Counts) {
        let counts = Counts::default();
        let seen = std::sync::Arc::clone(&counts);
        let look = move |programs: &[ProgramInfo]| {
            let mut counts = seen.lock().unwrap();
            if Instant::now() < deadline {
                counts.0 += 1;
            } else {
                counts.1 += 1;
            }
            std::thread::sleep(each);
            left_of(programs, |_| Liveness::Running)
        };
        (look, counts)
    }

    /// No look starts once the time passed, and no pause runs past it: looks of no time at all
    /// end within a pause of the deadline, and a look that takes longer than the time is the
    /// only one (round 14 of the PR #64 review, finding 175).
    #[tokio::test]
    async fn no_look_starts_after_the_time_and_no_pause_runs_past_it() {
        let programs = [program(1)];
        let start = Instant::now();
        let deadline = start + Duration::from_millis(500);
        let (look, counts) = counted(deadline, Duration::ZERO);
        let left = left_by(&programs, deadline, look).await;
        assert_eq!(left.running, vec![program(1)]);
        let (before, after) = *counts.lock().unwrap();
        assert_eq!(after, 0, "a look started after the time");
        assert!((2..=4).contains(&before), "{before} looks");
        assert!(
            start.elapsed() < Duration::from_millis(500) + PAUSE / 2,
            "{:?}",
            start.elapsed()
        );

        let deadline = Instant::now() + Duration::from_millis(100);
        let (look, counts) = counted(deadline, Duration::from_millis(300));
        left_by(&programs, deadline, look).await;
        assert_eq!(*counts.lock().unwrap(), (1, 0), "only the first look");
    }

    /// Programs kept by a request that went back are given to the next request once, besides
    /// its own, each once (round 14 of the PR #64 review, finding 174).
    #[test]
    fn programs_kept_by_a_request_that_went_back_are_checked_by_the_next() {
        keep_for_later(&[program(7), program(8), program(7)]);
        let next = with_kept(vec![program(8), program(9)]);
        assert_eq!(next, vec![program(8), program(9), program(7)]);
        assert!(with_kept(Vec::new()).is_empty(), "given once");
    }
}
