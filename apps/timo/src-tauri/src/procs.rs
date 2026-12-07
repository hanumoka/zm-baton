//! Process checks for the quit flow. Which core may be ended by force is decided in
//! `core_client` (zm-baton AGENTS.md 6-3); this module only reads processes.
//!
//! Processes are compared by pid and start time, the core's rule (timo-core `procs`), so a
//! later process that reuses a pid is never taken for an earlier one. A process the OS does
//! not describe is never taken for one that has ended.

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

/// Looks at `programs` until none runs or two seconds passed, and returns what the last look
/// found still running or not described (round 14 of the PR #64 review, finding 175; round 15,
/// finding 186):
/// 1. The first look starts at once, and the next ones 0.2 seconds after the one before ends.
/// 2. No pause runs past the two seconds. The last look is the first one that ends once they
///    passed: if a pause reaches them, a look starts right then. Its answer is what is said.
/// 3. No look starts after the last one.
///
/// So what is named as still running was running when the two seconds were up, or later. A
/// look that started is not stopped: the answer can come later than two seconds by the time
/// one look over every program takes.
pub async fn still_running_after(programs: &[ProgramInfo]) -> Left {
    left_by(programs, Instant::now() + LOOK, still_running).await
}

async fn left_by(
    programs: &[ProgramInfo],
    deadline: Instant,
    look: impl Fn(&[ProgramInfo]) -> Left,
) -> Left {
    loop {
        let left = look(programs);
        let now = Instant::now();
        if left.is_empty() || now >= deadline {
            return left;
        }
        tokio::time::sleep(PAUSE.min(deadline - now)).await;
    }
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

    /// When each look started, and whether it found the program running.
    type Looks = std::sync::Arc<std::sync::Mutex<Vec<Instant>>>;

    /// A look that takes `each` and finds the program running until `ends`, and when each look
    /// started.
    fn timed(ends: Instant, each: Duration) -> (impl Fn(&[ProgramInfo]) -> Left, Looks) {
        let looks = Looks::default();
        let seen = std::sync::Arc::clone(&looks);
        let look = move |programs: &[ProgramInfo]| {
            let started = Instant::now();
            seen.lock().unwrap().push(started);
            std::thread::sleep(each);
            left_of(programs, |_| {
                if started < ends {
                    Liveness::Running
                } else {
                    Liveness::Ended
                }
            })
        };
        (look, looks)
    }

    /// The last look is the first one that ends once the time passed, and its answer is said;
    /// no look starts after it, and no pause runs past the time (round 14 of the PR #64
    /// review, finding 175; round 15, finding 186).
    #[tokio::test]
    async fn the_last_look_is_at_the_time_and_none_starts_after_it() {
        let programs = [program(1)];
        let never = Instant::now() + Duration::from_secs(60);

        // Looks of no time: the last one starts when the time is up, not a pause later.
        let start = Instant::now();
        let deadline = start + Duration::from_millis(500);
        let (look, looks) = timed(never, Duration::ZERO);
        let left = left_by(&programs, deadline, look).await;
        assert_eq!(left.running, vec![program(1)]);
        let looks = looks.lock().unwrap().clone();
        let at = looks.iter().filter(|started| **started >= deadline).count();
        assert_eq!(at, 1, "one look at the time, the last: {looks:?}");
        assert!(*looks.last().unwrap() >= deadline);
        assert!(
            start.elapsed() < Duration::from_millis(500) + PAUSE / 2,
            "{:?}",
            start.elapsed()
        );

        // A program that ends during the last pause is not named: the look at the time saw it
        // ended.
        let deadline = Instant::now() + Duration::from_millis(500);
        let (look, _) = timed(deadline - Duration::from_millis(50), Duration::ZERO);
        assert!(left_by(&programs, deadline, look).await.is_empty());

        // A look that ends past the time is the only one.
        let deadline = Instant::now() + Duration::from_millis(100);
        let (look, looks) = timed(never, Duration::from_millis(300));
        left_by(&programs, deadline, look).await;
        assert_eq!(looks.lock().unwrap().len(), 1, "only the first look");

        // Called once the time passed: one look, which is the answer.
        let deadline = Instant::now();
        tokio::time::sleep(Duration::from_millis(10)).await;
        let (look, looks) = timed(never, Duration::ZERO);
        assert_eq!(
            left_by(&programs, deadline, look).await.running,
            vec![program(1)]
        );
        assert_eq!(looks.lock().unwrap().len(), 1);
    }
}
