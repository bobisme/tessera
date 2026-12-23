use super::{At, Case, Programs, ScriptedFault, Trial, Verdict};
use crate::simulation::{
    FaultRule, IoError, Operation, OperationOutcome, ReplacementFault, TaskId, Transition,
    supports_fault,
};
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    num::NonZeroUsize,
};

const SEARCH_LIMIT: usize = 256;

#[derive(Serialize)]
pub struct FaultCoverage {
    pub rule: FaultRule,
    pub optional_bit: Option<u32>,
    pub armed_trials: usize,
    pub fired_trials: usize,
    pub retry_succeeded_trials: usize,
    pub restarted_after_fault_trials: usize,
}

#[derive(Serialize)]
pub struct FaultObservation {
    pub rule: FaultRule,
    pub witness: Option<FaultWitness>,
}

#[derive(Serialize)]
pub struct FaultWitness {
    pub event: usize,
    pub retry: Option<RecoveryEvidence>,
    pub restart: Option<RecoveryEvidence>,
}

#[derive(Serialize)]
pub struct RecoveryEvidence {
    pub event: usize,
    pub task: TaskId,
}

#[derive(Serialize)]
pub struct ReplacementCoverage {
    pub rule: ReplacementFault,
    pub optional_bit: Option<u32>,
    pub armed_trials: usize,
    pub reached_trials: usize,
    pub crashed_trials: usize,
    pub recovered_trials: usize,
    pub retry_succeeded_trials: usize,
}

#[derive(Serialize)]
pub struct ReplacementObservation {
    pub rule: ReplacementFault,
    pub event: Option<usize>,
    pub outcome: Option<OperationOutcome>,
    pub recovery: Option<RecoveryEvidence>,
    pub retry: Option<RecoveryEvidence>,
}

pub(super) fn observe_replacements<'a>(
    rules: impl Iterator<Item = &'a ReplacementFault>,
    transitions: &[Transition],
) -> Vec<ReplacementObservation> {
    rules
        .map(|rule| {
            let operation = Operation::ReplaceFileAtomic(rule.destination.clone());
            let mut observation = ReplacementObservation {
                rule: rule.clone(),
                event: None,
                outcome: None,
                recovery: None,
                retry: None,
            };
            if let Some((index, event)) = transitions.iter().enumerate().find(|(_, event)| {
                event.task == rule.task
                    && event.operation == operation
                    && event.fault == Some(rule.occurrence)
            }) {
                observation.event = Some(event.event);
                observation.outcome = Some(event.outcome);
                if event.outcome == OperationOutcome::Ok {
                    return observation;
                }
                let subsequent = &transitions[index + 1..];
                observation.recovery = subsequent
                    .iter()
                    .find(|event| {
                        matches!(event.operation, Operation::Restart | Operation::PowerLoss)
                            && event.outcome == OperationOutcome::Ok
                            && event.task > rule.task
                    })
                    .map(Into::into);
                observation.retry = subsequent
                    .iter()
                    .find(|event| {
                        event.operation == operation && event.outcome == OperationOutcome::Ok
                    })
                    .map(Into::into);
            }
            observation
        })
        .collect()
}

pub(super) fn summarize_replacements(
    faults: &[super::ScriptedReplacement],
    trials: &[Trial],
) -> Vec<ReplacementCoverage> {
    let key = |rule: &ReplacementFault| (rule.task, rule.destination.clone(), rule.occurrence);
    let mut totals = faults
        .iter()
        .map(|fault| ReplacementCoverage {
            rule: fault.rule.clone(),
            optional_bit: fault.optional_bit,
            armed_trials: 0,
            reached_trials: 0,
            crashed_trials: 0,
            recovered_trials: 0,
            retry_succeeded_trials: 0,
        })
        .collect::<Vec<_>>();
    let indices = totals
        .iter()
        .enumerate()
        .map(|(index, row)| (key(&row.rule), index))
        .collect::<BTreeMap<_, _>>();
    for observation in trials.iter().flat_map(|trial| &trial.armed_replacements) {
        let row = &mut totals[indices[&key(&observation.rule)]];
        row.armed_trials += 1;
        row.reached_trials += usize::from(observation.event.is_some());
        row.crashed_trials += usize::from(matches!(
            observation.outcome,
            Some(OperationOutcome::Crashed(_))
        ));
        row.recovered_trials += usize::from(observation.recovery.is_some());
        row.retry_succeeded_trials += usize::from(observation.retry.is_some());
    }
    totals
}

impl From<&Transition> for RecoveryEvidence {
    fn from(transition: &Transition) -> Self {
        Self {
            event: transition.event,
            task: transition.task,
        }
    }
}

#[derive(Serialize)]
pub struct FaultSuggestions {
    pub review_required: bool,
    pub search_executions: usize,
    pub search_execution_limit: usize,
    pub proposals: Vec<FaultProposal>,
}

#[derive(Serialize)]
pub struct FaultProposal {
    pub seed: u64,
    pub schedule: usize,
    pub fault_mask: u64,
    /// Absent when the witness enables an existing optional rule.
    pub added_rule: Option<FaultRule>,
    pub observed: FaultObservation,
    pub adds: BTreeSet<FaultHit>,
    pub outcome: Verdict,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FaultHit {
    Fired,
    RetrySucceeded,
    RestartedAfterFault,
}

impl FaultWitness {
    fn hits(&self) -> impl Iterator<Item = FaultHit> {
        Some(FaultHit::Fired)
            .into_iter()
            .chain(self.retry.as_ref().map(|_| FaultHit::RetrySucceeded))
            .chain(self.restart.as_ref().map(|_| FaultHit::RestartedAfterFault))
    }
}

pub(super) fn observe<'a>(
    rules: impl Iterator<Item = &'a FaultRule>,
    transitions: &[Transition],
) -> Vec<FaultObservation> {
    rules
        .map(|rule| {
            let witness = transitions
                .iter()
                .enumerate()
                .find(|(_, event)| {
                    event.task == rule.task
                        && event.operation == rule.operation
                        && event.fault == Some(rule.occurrence)
                        && event.outcome == OperationOutcome::IoError(rule.error)
                })
                .map(|(index, event)| {
                    let successful = || {
                        transitions[index + 1..]
                            .iter()
                            .filter(|event| event.outcome == OperationOutcome::Ok)
                    };
                    FaultWitness {
                        event: event.event,
                        retry: successful()
                            .find(|event| event.operation == rule.operation)
                            .map(Into::into),
                        restart: successful()
                            .find(|event| event.operation == Operation::Restart)
                            .map(Into::into),
                    }
                });
            FaultObservation {
                rule: rule.clone(),
                witness,
            }
        })
        .collect()
}

type RuleKey = (TaskId, Operation, NonZeroUsize, &'static str);

fn key(rule: &FaultRule) -> RuleKey {
    (
        rule.task,
        rule.operation.clone(),
        rule.occurrence,
        rule.error.code(),
    )
}

pub(super) fn summarize(faults: &[ScriptedFault], trials: &[Trial]) -> Vec<FaultCoverage> {
    let mut totals = faults
        .iter()
        .map(|fault| FaultCoverage {
            rule: fault.rule.clone(),
            optional_bit: fault.optional_bit,
            armed_trials: 0,
            fired_trials: 0,
            retry_succeeded_trials: 0,
            restarted_after_fault_trials: 0,
        })
        .collect::<Vec<_>>();
    let indices = faults
        .iter()
        .enumerate()
        .map(|(index, fault)| (key(&fault.rule), index))
        .collect::<BTreeMap<_, _>>();
    for observation in trials.iter().flat_map(|trial| &trial.armed_faults) {
        let row = &mut totals[indices[&key(&observation.rule)]];
        row.armed_trials += 1;
        if let Some(witness) = &observation.witness {
            row.fired_trials += 1;
            row.retry_succeeded_trials += usize::from(witness.retry.is_some());
            row.restarted_after_fault_trials += usize::from(witness.restart.is_some());
        }
    }
    totals
}

pub(super) fn suggest(
    case: &Case,
    programs: &Programs<'_>,
    baseline: &[Trial],
) -> FaultSuggestions {
    let mut seen = BTreeMap::<RuleKey, BTreeSet<FaultHit>>::new();
    for observation in baseline.iter().flat_map(|trial| &trial.armed_faults) {
        if let Some(witness) = &observation.witness {
            seen.entry(key(&observation.rule))
                .or_default()
                .extend(witness.hits());
        }
    }
    let declared = case
        .faults
        .iter()
        .map(|fault| {
            (
                fault.rule.task,
                &fault.rule.operation,
                fault.rule.occurrence,
            )
        })
        .collect::<BTreeSet<_>>();
    let mut search = Search {
        case,
        programs,
        executions: 0,
    };
    let mut proposals = Vec::new();
    let mut tried = BTreeSet::new();
    for trial in baseline {
        let optional = case.faults.iter().filter_map(|fault| {
            let bit = 1 << fault.optional_bit?;
            (trial.fault_mask & bit == 0).then_some((
                fault.rule.clone(),
                trial.fault_mask | bit,
                false,
            ))
        });
        let mut occurrences = BTreeMap::new();
        let generated = trial
            .transitions
            .iter()
            .flat_map(|event| {
                let ordinal = occurrences
                    .entry((event.task, &event.operation))
                    .or_insert(0);
                *ordinal += 1;
                let occurrence = NonZeroUsize::new(*ordinal).expect("positive occurrence");
                [
                    IoError::NotFound,
                    IoError::Unavailable,
                    IoError::DiskFull,
                    IoError::BrokenPipe,
                ]
                .into_iter()
                .filter(move |&error| supports_fault(&event.operation, error))
                .map(move |error| FaultRule {
                    task: event.task,
                    operation: event.operation.clone(),
                    occurrence,
                    error,
                })
            })
            .filter(|rule| !declared.contains(&(rule.task, &rule.operation, rule.occurrence)))
            .map(|rule| (rule, trial.fault_mask, true));
        for (rule, mask, added) in optional.chain(generated) {
            if search.executions == SEARCH_LIMIT {
                break;
            }
            let key = key(&rule);
            let covered = seen.entry(key.clone()).or_default();
            if covered.len() == 3 || !tried.insert((trial.seed, trial.schedule, mask, key)) {
                continue;
            }
            if let Some(proposal) = search.propose(trial, mask, &rule, added, covered) {
                covered.extend(proposal.adds.iter().copied());
                proposals.push(proposal);
            }
        }
        if search.executions == SEARCH_LIMIT {
            break;
        }
    }
    FaultSuggestions {
        review_required: true,
        search_executions: search.executions,
        search_execution_limit: SEARCH_LIMIT,
        proposals,
    }
}

struct Search<'a, 'p> {
    case: &'a Case,
    programs: &'a Programs<'p>,
    executions: usize,
}

impl Search<'_, '_> {
    fn probe(
        &mut self,
        baseline: &Trial,
        mask: u64,
        rule: &FaultRule,
        added: bool,
    ) -> Option<(FaultObservation, Verdict)> {
        if self.executions == SEARCH_LIMIT {
            return None;
        }
        self.executions += 1;
        let at = At {
            seed: baseline.seed,
            fault_mask: mask,
            schedule: baseline.schedule,
            interruptions: [baseline.interruption, baseline.second_interruption],
        };
        let (trial, _) = self
            .case
            .run_trial(self.programs, at, added.then_some(rule));
        if matches!(trial.outcome, Verdict::Inconclusive { .. }) {
            return None;
        }
        let fired = trial
            .armed_faults
            .into_iter()
            .find(|observation| observation.rule == *rule && observation.witness.is_some())?;
        Some((fired, trial.outcome))
    }

    fn propose(
        &mut self,
        baseline: &Trial,
        mut mask: u64,
        rule: &FaultRule,
        added: bool,
        covered: &BTreeSet<FaultHit>,
    ) -> Option<FaultProposal> {
        let (mut observed, outcome) = self.probe(baseline, mask, rule, added)?;
        let new_hits = |observed: &FaultObservation| {
            observed
                .witness
                .as_ref()
                .expect("confirmed fault")
                .hits()
                .filter(|hit| !covered.contains(hit))
                .collect::<BTreeSet<_>>()
        };
        let mut adds = new_hits(&observed);
        if adds.is_empty() {
            return None;
        }
        // Retain the seed and schedule. Remove optional bits only after a
        // fresh run confirms the same scenario verdict and every claimed hit.
        loop {
            let before = mask;
            let mut remaining = mask;
            while remaining != 0 && self.executions < SEARCH_LIMIT {
                let bit = 1 << remaining.trailing_zeros();
                remaining &= !bit;
                let reduced = mask & !bit;
                if let Some((candidate, verdict)) = self.probe(baseline, reduced, rule, added) {
                    let hits = new_hits(&candidate);
                    if verdict == outcome && hits.is_superset(&adds) {
                        mask = reduced;
                        observed = candidate;
                        adds = hits;
                    }
                }
            }
            if before == mask {
                break;
            }
        }
        Some(FaultProposal {
            seed: baseline.seed,
            schedule: baseline.schedule,
            fault_mask: mask,
            added_rule: added.then(|| rule.clone()),
            observed,
            adds,
            outcome,
        })
    }
}
