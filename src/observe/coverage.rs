//! Cumulative counters bound to one immutable reference program.
use super::{
    CapturePolicy, Classification, Dictionary, Mode, Progress,
    events::{Count, MetadataRecorder, Recording},
};
use crate::{ExecutionFailure, FailureClass, Graph, Op, RunOutput, Value};
use serde::Serialize;
use std::{cmp::Ordering, collections::BTreeMap};

mod array;
pub(crate) use array::ArrayInventory;
pub use array::{
    ArrayCoverage, ArrayCoverageReport, ArrayCoverageSite, ArrayVariant, BoundaryCase,
};
mod scalar;
mod suggest;
pub use scalar::{
    Arm, Branch, BranchKind, Condition, Expression, OrderedScalarCoverage, ResultVariants,
    ScalarCoverage, ScalarReport,
};
pub(crate) use scalar::{ScalarEvent, StepShape};
pub use suggest::{InputSuggestion, InputSuggestions, TakeLength, TakeTarget, suggest_inputs};

#[derive(Default, Debug, Serialize)]
pub struct Counts {
    pub attempts: Count,
    pub successes: Count,
    pub failures: Count,
    pub unfinished: Count,
    pub failure_classes: BTreeMap<FailureClass, Count>,
}

impl Counts {
    fn update(&mut self, progress: Progress) {
        match progress {
            Progress::Enter(_) => {
                self.attempts.add(1);
                self.unfinished.add(1);
            }
            Progress::Finished(failure) => {
                if !self.unfinished.overflow {
                    self.unfinished.value -= 1;
                }
                if let Some(class) = failure {
                    self.failures.add(1);
                    self.failure_classes.entry(class).or_default().add(1);
                } else {
                    self.successes.add(1)
                }
            }
            Progress::BodyEnter | Progress::BodyFinished(_) => unreachable!("count a single site"),
        }
    }
    fn saturated(&self) -> bool {
        self.attempts.overflow
            || self.successes.overflow
            || self.failures.overflow
            || self.unfinished.overflow
    }
}

/// Static denominator and the number of its distinct targets reached.
#[derive(Debug, Serialize)]
pub struct Inventory {
    pub raw: usize,
    pub eligible: usize,
    pub reached: usize,
}

impl Inventory {
    fn new(raw: usize, counts: impl IntoIterator<Item = bool>) -> Self {
        let mut eligible = 0;
        let mut reached = 0;
        for hit in counts {
            eligible += 1;
            reached += usize::from(hit);
        }
        Self {
            raw,
            eligible,
            reached,
        }
    }
}

#[derive(Default, Debug, Serialize)]
pub struct Skips {
    pub admission_rejected: Count,
    pub body_failed: Count,
    pub earlier_clause_failed: Count,
}

impl Skips {
    fn saturated(&self) -> bool {
        self.admission_rejected.overflow
            || self.body_failed.overflow
            || self.earlier_clause_failed.overflow
    }
}

#[derive(Debug, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ContractCase {
    Runtime {
        skipped: Skips,
    },
    ProofBacked {
        reason: &'static str,
        assumptions: &'static str,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PostconditionEvidence {
    NotApplicable,
    NoRuns,
    NoAdmittedInputs,
    NoBodyReturns,
    NoVerdict,
    Unknown,
    Evaluated,
}

#[derive(Default, Debug, Serialize)]
pub struct Boundary {
    pub below: Count,
    pub equal: Count,
    pub above: Count,
}

#[derive(Debug, Serialize)]
pub struct Operation {
    pub slot: usize,
    pub counts: Counts,
    pub take_length: Option<Boundary>,
}

#[derive(Debug, Serialize)]
pub struct Report<'a> {
    pub dictionary: &'a Dictionary,
    pub functions: Inventory,
    pub entry_body: &'a Counts,
    pub expressions: Inventory,
    pub branch_arms: Inventory,
    pub eligible: usize,
    pub reached: usize,
    pub succeeded: usize,
    pub lower_bound: bool,
    pub admission: &'a Counts,
    pub operations: &'a [Operation],
    /// Indexed by dictionary contract ID. Helper clauses have no runtime check.
    pub contracts: &'a [Option<Counts>],
    pub contract_inventory: Inventory,
    /// Same IDs as `contracts`. Proof-backed clauses have no runtime counters.
    pub contract_cases: &'a [ContractCase],
    /// When the entry declares `requires`, admission is their conjunction:
    /// attempts reached the antecedent, successes made it true, failures false.
    pub implication_antecedent: Option<&'a Counts>,
    pub postcondition_evidence: PostconditionEvidence,
    pub unavailable: &'static [&'static str],
    pub exclusions: &'static [&'static str],
}

pub struct Coverage<'g> {
    graph: &'g Graph,
    dictionary: Dictionary,
    admission: Counts,
    entry_body: Counts,
    operations: Vec<Operation>,
    contracts: Vec<Option<Counts>>,
    contract_cases: Vec<ContractCase>,
    last_requires: Option<usize>,
    last_ensures: Option<usize>,
    body_entered: bool,
    lost: bool,
}

impl<'g> Coverage<'g> {
    /// The grant must cover the entire run set, including branch-dependent
    /// outcomes and relative take lengths. Construct a new inventory after edits.
    pub fn new(
        graph: &'g Graph,
        policy: CapturePolicy,
        class: Classification,
    ) -> Result<Self, String> {
        policy.check_metadata(class)?;
        let dictionary = graph.execution_dictionary(Mode::Reference)?;
        let operations = graph
            .nodes
            .iter()
            .enumerate()
            .map(|(i, node)| Operation {
                slot: i + 1,
                counts: Counts::default(),
                take_length: matches!(node.op, Op::Take(_)).then(Boundary::default),
            })
            .collect();
        let contracts = dictionary
            .contracts
            .iter()
            .map(|c| c.slot.map(|_| Counts::default()))
            .collect();
        let contract_cases = dictionary
            .contracts
            .iter()
            .map(|c| {
                if c.slot.is_some() {
                    ContractCase::Runtime { skipped: Skips::default() }
                } else {
                    ContractCase::ProofBacked {
                        reason: "Static helper contract validation; no runtime check emitted.",
                        assumptions: "Declared helper requirements and facts established at each call site.",
                    }
                }
            })
            .collect();
        Ok(Self {
            graph,
            dictionary,
            operations,
            contracts,
            contract_cases,
            admission: Counts::default(),
            entry_body: Counts::default(),
            last_requires: None,
            last_ensures: None,
            body_entered: false,
            lost: false,
        })
    }

    fn count(&mut self, work: usize, progress: Progress) {
        if work == 0 {
            match progress {
                Progress::Enter(_) => {
                    self.last_requires = None;
                    self.last_ensures = None;
                    self.body_entered = false;
                    self.admission.update(progress);
                }
                Progress::BodyEnter => {
                    self.body_entered = true;
                    self.entry_body.update(Progress::Enter(None));
                }
                Progress::BodyFinished(failure) => {
                    self.entry_body.update(Progress::Finished(failure))
                }
                Progress::Finished(_) => self.admission.update(progress),
            }
        } else if work <= self.operations.len() * 2 {
            debug_assert!(work % 2 == 1, "reference work only");
            let row = &mut self.operations[work / 2];
            row.counts.update(progress);
            if let (Some(b), Progress::Enter(Some(order))) = (&mut row.take_length, progress) {
                match order {
                    Ordering::Less => b.below.add(1),
                    Ordering::Equal => b.equal.add(1),
                    Ordering::Greater => b.above.add(1),
                }
            }
        } else {
            let id = work - self.operations.len() * 2 - 1;
            self.contracts[id]
                .as_mut()
                .expect("runtime clause")
                .update(progress);
            match self.dictionary.contracts[id].kind {
                super::ContractKind::Requires => self.last_requires = Some(id),
                super::ContractKind::Ensures => self.last_ensures = Some(id),
                _ => unreachable!("helper clause has no runtime check"),
            }
        }
    }

    fn finish_run(&mut self, failed: bool) {
        if failed {
            for (id, case) in self.contract_cases.iter_mut().enumerate() {
                let ContractCase::Runtime { skipped } = case else {
                    continue;
                };
                if self.graph.contracts[id].output.is_none() {
                    if self.last_requires.is_none_or(|last| id > last) {
                        skipped.earlier_clause_failed.add(1);
                    }
                } else if self.last_ensures.is_none_or(|last| id > last) {
                    if self.last_ensures.is_some() {
                        skipped.earlier_clause_failed.add(1);
                    } else if !self.body_entered {
                        skipped.admission_rejected.add(1);
                    } else {
                        skipped.body_failed.add(1);
                    }
                }
            }
        }
    }

    pub fn run_with<T>(
        &mut self,
        input: Vec<i64>,
        encode: impl Fn(&Value) -> T,
    ) -> Result<RunOutput<T>, ExecutionFailure> {
        let graph = self.graph;
        let values = graph.execute_recording(input, false, |id, p| self.count(id, p));
        self.finish_run(values.is_err());
        Ok(RunOutput {
            trace: vec![],
            fields: graph.encode_fields(&values?, encode),
        })
    }

    /// Trace capture needs its own authorization. Both channels see one run.
    pub fn with_trace<'a>(
        &'a mut self,
        policy: CapturePolicy,
        class: Classification,
        capacity: usize,
    ) -> Result<Traced<'a, 'g>, String> {
        let recorder = MetadataRecorder::new(self.graph, Mode::Reference, policy, class, capacity)?;
        Ok(Traced {
            coverage: self,
            recorder,
        })
    }

    /// Mark missing counter intervals, independently of diagnostic trace loss.
    pub fn mark_loss(&mut self) {
        self.lost = true;
    }

    pub fn report(&self) -> Report<'_> {
        let lower_bound = self.lost
            || self.admission.saturated()
            || self.entry_body.saturated()
            || self.operations.iter().any(|op| op.counts.saturated())
            || self.contracts.iter().flatten().any(Counts::saturated)
            || self.contract_cases.iter().any(
                |case| matches!(case, ContractCase::Runtime { skipped } if skipped.saturated()),
            );
        let mut postconditions = self
            .graph
            .contracts
            .iter()
            .zip(&self.contracts)
            .filter_map(|(clause, counts)| clause.output.as_ref().and(counts.as_ref()))
            .peekable();
        let postcondition_evidence = if postconditions.peek().is_none() {
            PostconditionEvidence::NotApplicable
        } else if postconditions.any(|counts| {
            counts.successes.value != 0
                || counts
                    .failure_classes
                    .contains_key(&FailureClass::Postcondition)
        }) {
            PostconditionEvidence::Evaluated
        } else if lower_bound {
            PostconditionEvidence::Unknown
        } else if self.admission.attempts.value == 0 {
            PostconditionEvidence::NoRuns
        } else if self.admission.successes.value == 0 {
            PostconditionEvidence::NoAdmittedInputs
        } else if self.entry_body.successes.value == 0 {
            PostconditionEvidence::NoBodyReturns
        } else {
            PostconditionEvidence::NoVerdict
        };
        Report {
            dictionary: &self.dictionary,
            functions: Inventory::new(1, [self.entry_body.attempts.value != 0]),
            entry_body: &self.entry_body,
            expressions: Inventory::new(
                self.operations.len(),
                self.operations
                    .iter()
                    .map(|op| op.counts.attempts.value != 0),
            ),
            branch_arms: Inventory::new(0, []),
            eligible: self.operations.len(),
            reached: self
                .operations
                .iter()
                .filter(|op| op.counts.attempts.value != 0)
                .count(),
            succeeded: self
                .operations
                .iter()
                .filter(|op| op.counts.successes.value != 0)
                .count(),
            lower_bound,
            admission: &self.admission,
            operations: &self.operations,
            contracts: &self.contracts,
            contract_inventory: Inventory::new(
                self.contracts.len(),
                self.contracts
                    .iter()
                    .flatten()
                    .map(|counts| counts.attempts.value != 0),
            ),
            contract_cases: &self.contract_cases,
            implication_antecedent: self
                .graph
                .contracts
                .iter()
                .any(|clause| clause.output.is_none())
                .then_some(&self.admission),
            postcondition_evidence,
            unavailable: &[
                "Independent invocation counts for inlined helpers.",
                "Optimized and native targets.",
                "Loop iterations.",
            ],
            exclusions: &[
                "Input is not an operation.",
                "Unselected optimized alternatives are outside reference coverage.",
                "Static helper contracts are excluded from runtime checks.",
            ],
        }
    }
}

pub struct Traced<'a, 'g> {
    coverage: &'a mut Coverage<'g>,
    recorder: MetadataRecorder<'g>,
}

impl Traced<'_, '_> {
    pub fn run_with<T>(
        self,
        input: Vec<i64>,
        encode: impl Fn(&Value) -> T,
    ) -> (Result<RunOutput<T>, ExecutionFailure>, Recording) {
        let (output, recording) = self
            .recorder
            .run_counting(input, encode, |id, p| self.coverage.count(id, p));
        self.coverage.finish_run(output.is_err());
        (output, recording)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::observe::Grant::Metadata;
    fn grant() -> CapturePolicy {
        CapturePolicy::new(Metadata, Metadata, Metadata, Metadata)
    }

    #[test]
    fn exact_even_with_dropped_events() {
        let g = crate::parse(include_str!("../../examples/day1.tes")).unwrap();
        let mut coverage = Coverage::new(&g, grant(), Classification::Public).unwrap();
        assert!(
            coverage
                .with_trace(CapturePolicy::default(), Classification::Public, 16)
                .is_err()
        );
        let (output, trace) = coverage
            .with_trace(grant(), Classification::Public, 1)
            .unwrap()
            .run_with(vec![1, 1, 2], Clone::clone);
        assert_eq!(output.err().unwrap().class, crate::FailureClass::Bounds);
        assert!(!trace.trailer.collection_complete);
        let r = coverage.report();
        assert_eq!((r.reached, r.succeeded, r.eligible), (3, 2, 7));
        assert!(!r.lower_bound);
        assert_eq!(r.operations[2].counts.failures.value, 1);
        assert_eq!(r.operations[3].counts.attempts.value, 0);
        let out = coverage.run_with(vec![1, 2, 3], Clone::clone).unwrap();
        assert_eq!(out.fields[0].1, Value::Int(6));
        let r = coverage.report();
        assert_eq!((r.reached, r.succeeded, r.eligible), (7, 7, 7));
        coverage.run_with(vec![1, 2, 3, 4], Clone::clone).unwrap();
        let r = coverage.report();
        let b = r.operations[2].take_length.as_ref().unwrap();
        assert_eq!((b.below.value, b.equal.value, b.above.value), (1, 1, 1));
        for op in r.operations {
            let c = &op.counts;
            assert_eq!(
                c.attempts.value,
                c.successes.value + c.failures.value + c.unfinished.value
            );
        }
        coverage.mark_loss();
        assert!(coverage.report().lower_bound);
    }

    #[test]
    fn contracts_and_incomplete_work_are_separate() {
        let g = crate::parse(
            "requires input nonempty\nensures result nondecreasing\nf(xs) ← reverse xs",
        )
        .unwrap();
        assert!(Coverage::new(&g, grant(), Classification::Sensitive).is_err());
        let mut coverage = Coverage::new(&g, grant(), Classification::Public).unwrap();
        assert!(coverage.run_with(vec![], Clone::clone).is_err());
        let r = coverage.report();
        assert_eq!(r.reached, 0);
        assert_eq!(r.contracts[0].as_ref().unwrap().failures.value, 1);
        assert_eq!(r.contracts[1].as_ref().unwrap().attempts.value, 0);
        assert!(coverage.run_with(vec![1, 2], Clone::clone).is_err());
        assert_eq!(
            coverage.report().contracts[1]
                .as_ref()
                .unwrap()
                .failures
                .value,
            1
        );
        coverage.count(1, Progress::Enter(None));
        assert_eq!(coverage.report().operations[0].counts.unfinished.value, 1);
        coverage.operations[0].counts.attempts.value = u64::MAX;
        coverage.count(1, Progress::Enter(None));
        assert!(coverage.report().lower_bound);
        assert!(coverage.report().operations[0].counts.attempts.overflow);
    }
}
