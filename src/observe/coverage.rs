//! Exact counters for one immutable reference graph across multiple inputs.
use super::{
    CapturePolicy, Classification, Dictionary, Mode, Progress,
    events::{Count, MetadataRecorder, Recording},
};
use crate::{ExecutionFailure, Graph, Op, RunOutput, Value};
use serde::Serialize;
use std::cmp::Ordering;

#[derive(Default, Debug, Serialize)]
pub struct Counts {
    pub attempts: Count,
    pub successes: Count,
    pub failures: Count,
    pub unfinished: Count,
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
                if failure.is_some() {
                    self.failures.add(1)
                } else {
                    self.successes.add(1)
                }
            }
        }
    }
    fn saturated(&self) -> bool {
        self.attempts.overflow
            || self.successes.overflow
            || self.failures.overflow
            || self.unfinished.overflow
    }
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
    pub eligible: usize,
    pub reached: usize,
    pub succeeded: usize,
    pub lower_bound: bool,
    pub admission: &'a Counts,
    pub operations: &'a [Operation],
    /// Indexed by dictionary contract ID. Helper clauses have no runtime check.
    pub contracts: &'a [Option<Counts>],
    pub exclusions: &'static [&'static str],
}

pub struct Coverage<'g> {
    graph: &'g Graph,
    dictionary: Dictionary,
    admission: Counts,
    operations: Vec<Operation>,
    contracts: Vec<Option<Counts>>,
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
        Ok(Self {
            graph,
            dictionary,
            operations,
            contracts,
            admission: Counts::default(),
            lost: false,
        })
    }

    fn count(&mut self, work: usize, progress: Progress) {
        if work == 0 {
            self.admission.update(progress);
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
        }
    }

    pub fn run_with<T>(
        &mut self,
        input: Vec<i64>,
        encode: impl Fn(&Value) -> T,
    ) -> Result<RunOutput<T>, ExecutionFailure> {
        let graph = self.graph;
        let values = graph.execute_recording(input, false, |id, p| self.count(id, p))?;
        Ok(RunOutput {
            trace: vec![],
            fields: graph.encode_fields(&values, encode),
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
        Report {
            dictionary: &self.dictionary,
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
            lower_bound: self.lost
                || self.admission.saturated()
                || self.operations.iter().any(|op| op.counts.saturated())
                || self.contracts.iter().flatten().any(Counts::saturated),
            admission: &self.admission,
            operations: &self.operations,
            contracts: &self.contracts,
            exclusions: &[
                "Input is not an operation.",
                "Unselected optimized alternatives are outside reference coverage.",
                "Helper promises have no runtime check.",
                "Source branches and loop iterations are not measured.",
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
        self.recorder
            .run_counting(input, encode, |id, p| self.coverage.count(id, p))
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
