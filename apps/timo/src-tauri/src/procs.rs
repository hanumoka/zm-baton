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

/// How long the window looks for programs still running once the core ended: ending the core
/// closes the terminal, and the programs in it usually end within a moment.
const LOOK: Duration = Duration::from_secs(2);
/// The pause between two passes.
const PAUSE: Duration = Duration::from_millis(200);

/// Looks at `programs` until none runs or two seconds passed, and returns those still running
/// or not described (round 14 of the PR #64 review, finding 175; round 15, finding 186;
/// round 16, finding 193). A pass looks at each program in turn:
/// 1. The first pass starts at once, and the next ones 0.2 seconds after the one before ends.
///    A program seen ended is not looked at again.
/// 2. No pause runs past the two seconds: if a pause reaches them, a pass starts right then.
/// 3. Once a pass ends after the two seconds, the programs it saw running or not described by
///    a look that started before them are looked at again at once. A pass whose looks all
///    started at the two seconds or later is the last, and its answer is what is said.
///
/// So each program named was seen running, or not described, by a look that started when the
/// two seconds were up or later. A look that started is not stopped: the answer can come later
/// than two seconds by the time those looks take.
pub async fn still_running_after(programs: &[ProgramInfo]) -> Left {
    left_by(programs, Instant::now() + LOOK, core_procs::liveness).await
}

async fn left_by(
    programs: &[ProgramInfo],
    deadline: Instant,
    liveness: impl Fn(&ProgramInfo) -> Liveness,
) -> Left {
    let mut pending: Vec<ProgramInfo> = Vec::new();
    for program in programs {
        if !pending.contains(program) {
            pending.push(program.clone());
        }
    }
    loop {
        let mut left = Left::default();
        let mut early = false;
        for program in &pending {
            let started = Instant::now();
            match liveness(program) {
                Liveness::Ended => continue,
                Liveness::Running => left.running.push(program.clone()),
                Liveness::Unknown => left.unknown.push(program.clone()),
            }
            early |= started < deadline;
        }
        let now = Instant::now();
        if left.is_empty() || (now >= deadline && !early) {
            return left;
        }
        if now < deadline {
            tokio::time::sleep(PAUSE.min(deadline - now)).await;
        }
        pending.retain(|program| left.running.contains(program) || left.unknown.contains(program));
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

    /// Each program once; one the OS does not describe is named apart, never as ended.
    #[tokio::test]
    async fn a_program_that_cannot_be_read_is_kept_apart_not_dropped() {
        let programs = [program(1), program(2), program(3), program(1)];
        let liveness = |p: &ProgramInfo| match p.pid {
            1 => Liveness::Running,
            2 => Liveness::Unknown,
            _ => Liveness::Ended,
        };
        let left = left_by(&programs, Instant::now(), liveness).await;
        assert_eq!(left.running, vec![program(1)]);
        assert_eq!(left.unknown, vec![program(2)]);
        let ended = left_by(&[program(3)], Instant::now(), |_| Liveness::Ended).await;
        assert!(ended.is_empty());
    }

    /// Which program each look was of, and when it started.
    type Looks = std::sync::Arc<std::sync::Mutex<Vec<(u32, Instant)>>>;

    /// A look that takes `takes(pid)` and finds the program running until `ends(pid)`, and
    /// the looks it made.
    fn timed(
        ends: impl Fn(u32) -> Instant,
        takes: impl Fn(u32) -> Duration,
    ) -> (impl Fn(&ProgramInfo) -> Liveness, Looks) {
        let looks = Looks::default();
        let seen = std::sync::Arc::clone(&looks);
        let look = move |program: &ProgramInfo| {
            let started = Instant::now();
            seen.lock().unwrap().push((program.pid, started));
            std::thread::sleep(takes(program.pid));
            if started < ends(program.pid) {
                Liveness::Running
            } else {
                Liveness::Ended
            }
        };
        (look, looks)
    }

    /// Each program named was seen running by a look that started at the time or later; no
    /// look starts after the last pass, and no pause runs past the time (round 14 of the
    /// PR #64 review, finding 175; round 15, finding 186; round 16, finding 193).
    #[tokio::test]
    async fn each_program_named_was_seen_running_once_the_time_was_up() {
        let programs = [program(1)];
        let never = Instant::now() + Duration::from_secs(60);

        // Looks of no time: the last one starts when the time is up, not a pause later.
        let start = Instant::now();
        let deadline = start + Duration::from_millis(500);
        let (look, looks) = timed(|_| never, |_| Duration::ZERO);
        let left = left_by(&programs, deadline, look).await;
        assert_eq!(left.running, vec![program(1)]);
        let looks = looks.lock().unwrap().clone();
        let at = looks.iter().filter(|(_, started)| *started >= deadline);
        assert_eq!(at.count(), 1, "one look at the time, the last: {looks:?}");
        assert!(looks.last().unwrap().1 >= deadline);
        assert!(
            start.elapsed() < Duration::from_millis(500) + PAUSE / 2,
            "{:?}",
            start.elapsed()
        );

        // A program that ends during the last pause is not named.
        let deadline = Instant::now() + Duration::from_millis(500);
        let ends = deadline - Duration::from_millis(50);
        let (look, _) = timed(move |_| ends, |_| Duration::ZERO);
        assert!(left_by(&programs, deadline, look).await.is_empty());

        // A look that started before the time and ends past it is not the answer: one more
        // look, started after the time, is.
        let deadline = Instant::now() + Duration::from_millis(100);
        let (look, looks) = timed(|_| never, |_| Duration::from_millis(300));
        assert_eq!(
            left_by(&programs, deadline, look).await.running,
            vec![program(1)]
        );
        let looks = looks.lock().unwrap().clone();
        assert_eq!(looks.len(), 2, "{looks:?}");
        assert!(looks[1].1 >= deadline);

        // Called once the time passed: one look, which is the answer.
        let deadline = Instant::now();
        tokio::time::sleep(Duration::from_millis(10)).await;
        let (look, looks) = timed(|_| never, |_| Duration::ZERO);
        assert_eq!(
            left_by(&programs, deadline, look).await.running,
            vec![program(1)]
        );
        assert_eq!(looks.lock().unwrap().len(), 1);
    }

    /// The pass of round 16's finding 193: the first program ends at 40 ms and is seen
    /// running at 0; the look at the second takes 150 ms; the time is 80 ms. The first is not
    /// named, the second is, and the second pass looks only at programs not seen ended.
    #[tokio::test]
    async fn a_program_that_ended_before_the_time_is_not_named_from_an_early_look() {
        let start = Instant::now();
        let deadline = start + Duration::from_millis(80);
        let first_ends = start + Duration::from_millis(40);
        let never = start + Duration::from_secs(60);
        let (look, looks) = timed(
            move |pid| if pid == 1 { first_ends } else { never },
            |pid| Duration::from_millis(if pid == 2 { 150 } else { 0 }),
        );
        let left = left_by(&[program(1), program(2)], deadline, look).await;
        assert!(
            left.running == vec![program(2)] && left.unknown.is_empty(),
            "{left:?}"
        );
        let looks = looks.lock().unwrap().clone();
        let after: Vec<u32> = looks
            .iter()
            .filter(|(_, started)| *started >= deadline)
            .map(|(pid, _)| *pid)
            .collect();
        assert_eq!(after, vec![1, 2], "{looks:?}");
        assert_eq!(looks.len(), 4, "{looks:?}");
    }
}
