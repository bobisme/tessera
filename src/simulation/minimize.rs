//! Local reduction of an independently executable simulation plan.
use std::num::NonZeroUsize;

use serde::Serialize;

/// A trial only reproduces a failure if all four fields match. These are
/// stable semantic labels, not line numbers or full diagnostics.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct FailureIdentity {
    pub entry: String,
    pub obligation: String,
    pub class: String,
    pub boundary: String,
}

/// Evidence must have been produced by this invocation of the driver.
pub struct Reproduction<E> {
    pub failure: FailureIdentity,
    pub evidence: E,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Refusal {
    OriginalFailureNotReproduced,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Reduction<S, E> {
    pub minimized: S,
    pub evidence: E,
    pub failure: FailureIdentity,
    pub attempts: usize,
    pub accepted: usize,
    /// True only after a complete pass over the final plan's neighborhood.
    pub locally_minimal: bool,
}

/// A neighborhood enumerates the supported single-step reductions. Its
/// candidates must strictly decrease a well-founded measure. `execute` must
/// run the plan in a fresh world; passing, invalid, and inconclusive trials
/// return `None`. It must not splice observations from older trials.
pub fn reduce<S, E>(
    original: S,
    expected: &FailureIdentity,
    limit: NonZeroUsize,
    neighbors: impl Fn(&S) -> Box<dyn Iterator<Item = S> + '_>,
    mut execute: impl FnMut(&S) -> Option<Reproduction<E>>,
) -> Result<Reduction<S, E>, Refusal> {
    let first = execute(&original)
        .filter(|result| &result.failure == expected)
        .ok_or(Refusal::OriginalFailureNotReproduced)?;
    let mut result = Reduction {
        minimized: original,
        evidence: first.evidence,
        failure: first.failure,
        attempts: 1,
        accepted: 0,
        locally_minimal: false,
    };
    'passes: loop {
        let mut accepted = None;
        for candidate in neighbors(&result.minimized) {
            if result.attempts == limit.get() {
                break 'passes;
            }
            result.attempts += 1;
            if let Some(trial) = execute(&candidate).filter(|trial| &trial.failure == expected) {
                accepted = Some((candidate, trial.evidence));
                break;
            }
        }
        let Some((candidate, evidence)) = accepted else {
            result.locally_minimal = true;
            break;
        };
        result.minimized = candidate;
        result.evidence = evidence;
        result.accepted += 1;
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn failure() -> FailureIdentity {
        FailureIdentity {
            entry: "update".into(),
            obligation: "preserve".into(),
            class: "disk_full".into(),
            boundary: "after_restart".into(),
        }
    }

    #[test]
    fn refuses_a_different_original_failure_without_trying_candidates() {
        let result = reduce(
            3,
            &failure(),
            NonZeroUsize::MAX,
            |_| panic!("cannot reduce an unconfirmed failure"),
            |_| {
                Some(Reproduction {
                    failure: FailureIdentity {
                        boundary: "before_restart".into(),
                        ..failure()
                    },
                    evidence: (),
                })
            },
        );
        assert_eq!(result, Err(Refusal::OriginalFailureNotReproduced));
    }

    #[test]
    fn retries_neighbors_of_the_accepted_plan_and_retains_its_evidence() {
        let mut executed = Vec::new();
        let result = reduce(
            5_u32,
            &failure(),
            NonZeroUsize::MAX,
            |n| Box::new((0..*n).rev()),
            |&n| {
                executed.push(n);
                (n == 5 || n == 3).then(|| Reproduction {
                    failure: failure(),
                    evidence: executed.len(),
                })
            },
        )
        .unwrap();
        assert_eq!(executed, [5, 4, 3, 2, 1, 0]);
        assert_eq!(result.minimized, 3);
        assert_eq!(result.evidence, 3);
        assert!(result.locally_minimal);
    }

    #[test]
    fn budget_exhaustion_is_not_local_minimality() {
        let result = reduce(
            3_u32,
            &failure(),
            NonZeroUsize::MIN,
            |n| Box::new(0..*n),
            |&n| {
                Some(Reproduction {
                    failure: failure(),
                    evidence: n,
                })
            },
        )
        .unwrap();
        assert_eq!(result.attempts, 1);
        assert_eq!(result.minimized, 3);
        assert!(!result.locally_minimal);
    }
}
