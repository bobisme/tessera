//! Runs of a scenario that are disturbed once: time passes at one event, or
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
    /// Interruptions found in the undisturbed runs.
    pub found: usize,
    pub delays: usize,
    pub failures: usize,
    /// Runs in which at least one task was cancelled.
    pub cancelling: usize,
    /// Runs that did not pass.
    pub trials: Vec<Trial>,
}

impl InterruptionReport {
    pub(super) fn new(limit: usize, checked: bool) -> Self {
        Self {
            checked,
            limit,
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
            let at = At {
                interruption: Some(interruption),
                ..at
            };
            let (trial, _) = case.run_trial(programs, at, None);
            self.cancelling += usize::from(!trial.cancelled.is_empty());
            if trial.outcome != Verdict::Passed {
                self.trials.push(trial);
            }
        }
    }
}
