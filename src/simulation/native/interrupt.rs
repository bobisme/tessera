//! Runs of a scenario that are disturbed once or twice: time passes at one event, or
//! one effect fails. Cancellation then follows from the program's deadlines
//! and failures, so every outcome is one that a real run can have.
use super::{At, Case, Programs, Trial, Verdict};
use crate::simulation::Interruption;
use serde::Serialize;

#[derive(Serialize)]
pub struct InterruptionReport {
    /// Whether the scenario has a check. Without one it is not interrupted.
    pub checked: bool,
    pub limit: usize,
    /// Whether runs that cancelled a task were interrupted once more.
    pub pairs: bool,
    /// Interruptions found, in undisturbed runs and for pairs.
    pub found: usize,
    pub delays: usize,
    pub failures: usize,
    /// Runs in which at least one task was cancelled.
    pub cancelling: usize,
    /// Runs that did not pass.
    pub trials: Vec<Trial>,
}

impl InterruptionReport {
    pub(super) fn new(limit: usize, pairs: bool, checked: bool) -> Self {
        Self {
            checked,
            limit,
            pairs,
            found: 0,
            delays: 0,
            failures: 0,
            cancelling: 0,
            trials: Vec::new(),
        }
    }

    pub fn tried(&self) -> usize {
        self.delays + self.failures
    }

    pub fn complete(&self) -> bool {
        self.tried() == self.found
    }

    /// Repeat the passing run `at` with each of its interruptions.
    pub(super) fn explore(
        &mut self,
        case: &Case,
        programs: &Programs<'_>,
        at: At,
        interruptions: &[Interruption],
    ) {
        if !self.checked {
            return;
        }
        self.found += interruptions.len();
        for &interruption in interruptions {
            if self.tried() == self.limit {
                return;
            }
            match interruption {
                Interruption::Delay { .. } => self.delays += 1,
                Interruption::Fail { .. } => self.failures += 1,
            }
            let [first, _] = at.interruptions;
            let at = At {
                interruptions: match first {
                    None => [Some(interruption), None],
                    Some(_) => [first, Some(interruption)],
                },
                ..at
            };
            let (trial, mut later) = case.run_trial(programs, at, None);
            self.cancelling += usize::from(!trial.cancelled.is_empty());
            if trial.outcome != Verdict::Passed {
                self.trials.push(trial);
            } else if self.pairs && first.is_none() && !trial.cancelled.is_empty() {
                later.retain(|next| next.event() > interruption.event());
                self.explore(case, programs, at, &later);
            }
        }
    }
}
