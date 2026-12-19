//! Bounded, shortest-first program search. Completeness admits the request;
//! only inferred postconditions and guard freedom admit a candidate.
use super::{Graph, Predicate, Specification, State, classify, interface};
use crate::{Op, Safety, parse};
use std::collections::VecDeque;

pub struct Synthesis {
    pub source: String,
    pub graph: Graph,
    pub reason: &'static str,
    pub candidates: usize,
}

const MAX_STAGES: usize = 4;

pub fn synthesize(header: &str) -> Result<Synthesis, String> {
    if header.contains('←') {
        return Err("synth expects a standalone contract header without an implementation".into());
    }
    let spec = interface(header)?;
    let reason = match classify(&spec)? {
        Specification::Complete(reason) => reason,
        Specification::Ambiguous {
            input,
            first,
            second,
        } => {
            return Err(format!(
                "Ambiguous: {input:?} permits both {first:?} and {second:?}. Review alternatives with spec --repair."
            ));
        }
        Specification::NoOutput { input, reason } => {
            return Err(format!("No valid output for input {input:?}. {reason}"));
        }
        Specification::Inconclusive { tested } => {
            return Err(format!(
                "Completeness inconclusive after {tested} admitted test cases."
            ));
        }
    };
    // The quota comes only from a declared exact output length. Input
    // requirements are never invented to make a partial candidate work.
    let quota = spec.contracts.iter().find_map(|c| match c.predicate {
        Predicate::Length(n) if c.output.is_some() => Some(n),
        _ => None,
    });
    let mut queue = VecDeque::from([Vec::<Op>::new()]);
    let mut candidates = 0;
    'search: while let Some(ops) = queue.pop_front() {
        candidates += 1;
        let mut graph = Graph::default();
        let mut state = State::new();
        state.assume(&spec)?;
        let mut slot = 0;
        for op in &ops {
            slot = graph.push(slot, op.clone(), 1)?;
            // A later stage cannot prevent an earlier strict take from failing.
            if state.step(&graph, slot - 1).is_err() || !state.guards.is_empty() {
                continue 'search;
            }
        }
        if spec
            .contracts
            .iter()
            .filter(|c| c.output.is_some())
            .all(|c| state.establishes(slot, c.predicate))
        {
            let mut source = format!("{}\n\nf(xs) ← xs", header.trim_end());
            for op in ops {
                match op {
                    Op::Sort => source.push_str(" → sort"),
                    Op::Reverse => source.push_str(" → reverse"),
                    Op::Take(k) => source.push_str(&format!(" → take {k}")),
                    _ => unreachable!("synthesis grammar"),
                }
            }
            // Check the actual emitted program through the normal parser
            // and analyzer before returning its graph to the planner.
            let graph = parse(&source)?;
            let unchanged = graph.contracts.len() == spec.contracts.len()
                && graph
                    .contracts
                    .iter()
                    .zip(&spec.contracts)
                    .all(|(a, b)| a.output == b.output && a.predicate == b.predicate);
            if !unchanged || graph.analyze().safety != Safety::Safe {
                return Err("Generated source failed contract rechecking".into());
            }
            return Ok(Synthesis {
                source,
                graph,
                reason,
                candidates,
            });
        }
        if ops.len() == MAX_STAGES {
            continue;
        }
        let mut extend = |op| {
            let mut next = ops.clone();
            next.push(op);
            queue.push_back(next);
        };
        if let Some(k) = quota
            && !ops.contains(&Op::Take(k))
        {
            extend(Op::Take(k));
        }
        if ops.last() != Some(&Op::Reverse) {
            extend(Op::Reverse);
        }
        if !ops.contains(&Op::Sort) {
            extend(Op::Sort);
        }
    }
    Err(format!(
        "No guard-free implementation found in {candidates} candidates (limit {MAX_STAGES} stages)."
    ))
}
