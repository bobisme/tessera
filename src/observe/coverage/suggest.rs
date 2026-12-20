//! Bounded proposals verified by fresh executions of the observed reference graph.
use super::{Coverage, Report};
use crate::{
    FailureClass, Graph, Op,
    observe::{CapturePolicy, Classification},
};
use serde::Serialize;
use std::collections::BTreeSet;

const MAX_ELEMENTS: usize = 4_096;
const MAX_EXECUTIONS: usize = 256;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TakeLength {
    Below,
    Equal,
    Above,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
pub struct TakeTarget {
    pub slot: usize,
    pub take: usize,
    pub length: TakeLength,
}

#[derive(Debug, Serialize)]
pub struct InputSuggestion {
    pub input: Vec<i64>,
    pub adds: BTreeSet<TakeTarget>,
    pub failure_class: Option<FailureClass>,
}

#[derive(Debug, Serialize)]
pub struct InputSuggestions {
    pub format_version: u16,
    pub target: &'static str,
    pub review_required: bool,
    pub baseline_cases: usize,
    pub search_executions: usize,
    pub search_execution_limit: usize,
    pub generated_input_element_limit: usize,
    pub suggestions: Vec<InputSuggestion>,
    pub remaining: BTreeSet<TakeTarget>,
}

fn hits(report: Report<'_>) -> impl Iterator<Item = (TakeLength, usize, u64)> {
    report.operations.iter().flat_map(|op| {
        op.take_length.iter().flat_map(|counts| {
            [
                (TakeLength::Below, op.slot, counts.below.value),
                (TakeLength::Equal, op.slot, counts.equal.value),
                (TakeLength::Above, op.slot, counts.above.value),
            ]
        })
    })
}

struct Search<'a> {
    coverage: Coverage<'a>,
    executions: usize,
}

impl Search<'_> {
    fn probe(
        &mut self,
        input: &[i64],
        gaps: &BTreeSet<TakeTarget>,
    ) -> Option<(BTreeSet<TakeTarget>, Option<FailureClass>)> {
        if self.executions == MAX_EXECUTIONS {
            return None;
        }
        self.executions += 1;
        let before = hits(self.coverage.report()).collect::<Vec<_>>();
        let failure = self
            .coverage
            .run_with(input.to_vec(), |_| ())
            .err()
            .map(|error| error.class);
        let after = hits(self.coverage.report())
            .zip(before)
            .filter(|(after, before)| after.2 > before.2)
            .map(|((length, slot, _), _)| (slot, length))
            .collect::<BTreeSet<_>>();
        Some((
            gaps.iter()
                .filter(|gap| after.contains(&(gap.slot, gap.length)))
                .copied()
                .collect(),
            failure,
        ))
    }

    fn minimize(&mut self, suggestion: &mut InputSuggestion, gaps: &BTreeSet<TakeTarget>) {
        // Delete contiguous groups, preserving every claimed hit and the
        // observed outcome class. Each accepted edit is a fresh witness.
        let mut width = suggestion.input.len().div_ceil(2);
        while width > 0 {
            let mut start = 0;
            while start + width <= suggestion.input.len() {
                let mut candidate = suggestion.input.clone();
                candidate.drain(start..start + width);
                let Some((adds, failure)) = self.probe(&candidate, gaps) else {
                    return;
                };
                if failure == suggestion.failure_class && adds.is_superset(&suggestion.adds) {
                    suggestion.input = candidate;
                    suggestion.adds = adds;
                } else {
                    start += width;
                }
            }
            width /= 2;
        }
    }
}

/// Suggest public integer inputs for currently unobserved `take` boundaries.
/// This bounded search keeps no fixtures and makes no reachability or proof claims.
pub fn suggest_inputs(
    graph: &Graph,
    baseline: &[Vec<i64>],
    policy: CapturePolicy,
    class: Classification,
) -> Result<InputSuggestions, String> {
    let mut baseline_coverage = Coverage::new(graph, policy, class)?;
    for input in baseline {
        let _ = baseline_coverage.run_with(input.clone(), |_| ());
    }
    let mut gaps = hits(baseline_coverage.report())
        .filter(|&(_, _, count)| count == 0)
        .map(|(length, slot, _)| {
            let Op::Take(take) = graph.nodes[slot - 1].op else {
                unreachable!("take inventory only")
            };
            TakeTarget { slot, length, take }
        })
        .collect::<BTreeSet<_>>();
    let mut lengths = BTreeSet::from([0, 1]);
    for gap in &gaps {
        let target = match gap.length {
            TakeLength::Below => gap.take.checked_sub(1),
            TakeLength::Equal => Some(gap.take),
            TakeLength::Above => gap.take.checked_add(1),
        };
        if let Some(target) = target.filter(|&n| n <= MAX_ELEMENTS) {
            lengths.insert(target);
            if target < MAX_ELEMENTS {
                lengths.insert(target + 1);
            }
        }
    }
    let mut search = Search {
        coverage: Coverage::new(graph, policy, class)?,
        executions: 0,
    };
    let mut suggestions = Vec::new();
    'candidate: for n in lengths {
        for input in [(1..=n as i64).collect(), vec![1; n], vec![0; n]] {
            if gaps.is_empty() {
                break 'candidate;
            }
            let Some((adds, failure_class)) = search.probe(&input, &gaps) else {
                break 'candidate;
            };
            if adds.is_empty() {
                continue;
            }
            let mut suggestion = InputSuggestion {
                input,
                adds,
                failure_class,
            };
            search.minimize(&mut suggestion, &gaps);
            gaps.retain(|gap| !suggestion.adds.contains(gap));
            suggestions.push(suggestion);
        }
    }
    Ok(InputSuggestions {
        format_version: 1,
        target: "reference_integer_graph",
        review_required: true,
        baseline_cases: baseline.len(),
        search_executions: search.executions,
        search_execution_limit: MAX_EXECUTIONS,
        generated_input_element_limit: MAX_ELEMENTS,
        suggestions,
        remaining: gaps,
    })
}
