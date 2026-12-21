//! Read-only evidence from typed scalar slots. This pass does not change
//! type checking or remove runtime checks.
use super::{Binary, Block, Kind, Plan, Scalar, ScalarOp, Step, TextOp, Unary};
use crate::{
    SourceSpan,
    modules::{RefinementObligation, RefinementStatus as Status},
};
use std::collections::BTreeMap;

type Bounds = (i128, i128);
type Regions = BTreeMap<usize, Vec<(usize, Guard)>>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Subject {
    Integer(usize),
    Length(usize),
}

struct Guard {
    subject: Subject,
    bounds: Bounds,
    comparison: usize,
}

impl Plan {
    pub(crate) fn refinement_obligations(
        &self,
        mut locate: impl FnMut(&SourceSpan) -> Option<SourceSpan>,
    ) -> Vec<RefinementObligation> {
        let mut regions = Regions::new();
        for step in &self.steps {
            match &step.op {
                ScalarOp::Select { arms, lazy: true } => {
                    self.guard_region(&mut regions, &arms[0], step.src, true);
                    self.guard_region(&mut regions, &arms[1], step.src, false);
                }
                ScalarOp::Logical { rhs, and } => {
                    self.guard_region(&mut regions, rhs, step.src, *and);
                }
                _ => {}
            }
        }

        let mut active = Vec::new();
        let mut report = Vec::new();
        for (i, step) in self.steps.iter().enumerate() {
            active.retain(|&(end, _)| i < end);
            active.extend(regions.remove(&i).into_iter().flatten());
            let src = step.src;
            let mut record = |predicate, status, reason, guards: Vec<usize>| {
                report.push(RefinementObligation {
                    predicate,
                    status,
                    operation: step.op.name(),
                    reason,
                    site: step.origin.as_ref().and_then(&mut locate),
                    call: step.call.as_ref().and_then(&mut locate),
                    guards: guards
                        .iter()
                        .filter_map(|&id| self.definition(id)?.origin.as_ref())
                        .filter_map(&mut locate)
                        .collect(),
                });
            };
            match step.op {
                ScalarOp::Unary(Unary::ToRange(lo, hi)) => {
                    let subject = self.integer_subject(src);
                    let proof = self.proof(subject, (lo.into(), hi.into()), &active);
                    let (status, reason, guards) = evidence(
                        proof,
                        "integer bounds imply the requested range",
                        "checked integer conversion",
                    );
                    record(format!("value ∈ Int[{lo}..{hi}]"), status, reason, guards);
                }
                ScalarOp::Text(TextOp::Index, [Some(index), _])
                    if matches!(self.slots[src], Kind::Seq(_))
                        && self.integer_literal(index) == Some(0) =>
                {
                    let proof = self.proof(self.length_subject(src), (1, i128::MAX), &active);
                    let (status, reason, guards) = evidence(
                        proof,
                        "length bounds imply at least one item",
                        "checked access at index zero",
                    );
                    record("sequence is nonempty".into(), status, reason, guards);
                }
                ScalarOp::Text(TextOp::Slice | TextOp::Filter, _)
                    if matches!(self.slots[src], Kind::Seq(_)) =>
                {
                    if let Some(guards) =
                        self.proof(self.length_subject(src), (1, i128::MAX), &active)
                    {
                        record(
                            "result sequence is nonempty".into(),
                            Status::Unresolved,
                            "input nonemptiness does not establish result nonemptiness; narrow the result",
                            guards,
                        );
                    }
                }
                ScalarOp::Binary(Binary::Add | Binary::Sub | Binary::Mul | Binary::Quotient, _)
                | ScalarOp::Unary(Unary::Neg)
                    if let Kind::Int(Some((lo, hi))) = self.slots[src]
                        && self.slots[i + 1] == Kind::INT =>
                {
                    record(
                        format!("result ∈ Int[{lo}..{hi}]"),
                        Status::Unresolved,
                        "checked arithmetic produces Int; narrow the result before reusing the range",
                        vec![],
                    );
                }
                _ => {}
            }
        }
        report
    }

    fn definition(&self, slot: usize) -> Option<&Step> {
        self.steps.get(slot.checked_sub(1)?)
    }

    // An ascription can fail, but on success it preserves the original value.
    fn unascribed(&self, mut slot: usize) -> usize {
        while let Some(step) = self.definition(slot) {
            match step.op {
                ScalarOp::Ascribe(..) => slot = step.src,
                _ => break,
            }
        }
        slot
    }

    fn integer_subject(&self, slot: usize) -> Subject {
        Subject::Integer(self.unascribed(slot))
    }

    fn length_subject(&self, slot: usize) -> Subject {
        Subject::Length(self.unascribed(slot))
    }

    fn integer_literal(&self, slot: usize) -> Option<i128> {
        match self.definition(self.unascribed(slot))?.op {
            ScalarOp::Constant(Scalar::Int(value), _) => Some(value.into()),
            _ => None,
        }
    }

    fn guard_region(&self, regions: &mut Regions, block: &Block, condition: usize, truth: bool) {
        if block.steps.is_empty() {
            return;
        }
        let mut work = vec![condition];
        // Bounded analysis can miss a proof; runtime checking is unchanged.
        for _ in 0..64 {
            let Some(slot) = work.pop() else { break };
            let Some(step) = self.definition(slot) else {
                continue;
            };
            match &step.op {
                ScalarOp::Logical { rhs, and } if *and == truth => {
                    work.extend([step.src, rhs.result]);
                }
                ScalarOp::Chain(links) if truth => {
                    work.push(step.src);
                    work.extend(links.iter().take(63).map(|link| link.result));
                }
                ScalarOp::Binary(op, rhs) if op.is_comparison() => {
                    if let Some(guard) = self.comparison(slot, *op, step.src, *rhs, truth) {
                        regions
                            .entry(block.steps.start)
                            .or_default()
                            .push((block.steps.end, guard));
                    }
                }
                _ => {}
            }
        }
    }

    fn comparison(
        &self,
        comparison: usize,
        mut op: Binary,
        mut value: usize,
        mut constant: usize,
        truth: bool,
    ) -> Option<Guard> {
        use Binary::*;
        if self.integer_literal(constant).is_none() {
            std::mem::swap(&mut value, &mut constant);
            op = match op {
                Less => Greater,
                LessEqual => GreaterEqual,
                Greater => Less,
                GreaterEqual => LessEqual,
                op => op,
            };
        }
        let n = self.integer_literal(constant)?;
        let value = self.unascribed(value);
        if !self.slots[value].integer() {
            return None;
        }
        let subject = match self.definition(value) {
            Some(step)
                if matches!(step.op, ScalarOp::Text(TextOp::Length, _))
                    && matches!(self.slots[step.src], Kind::Seq(_)) =>
            {
                self.length_subject(step.src)
            }
            _ => self.integer_subject(value),
        };
        let bounds = match (op, truth) {
            (Less, true) | (GreaterEqual, false) => (i128::MIN, n - 1),
            (LessEqual, true) | (Greater, false) => (i128::MIN, n),
            (Greater, true) | (LessEqual, false) => (n + 1, i128::MAX),
            (GreaterEqual, true) | (Less, false) => (n, i128::MAX),
            (Equal, true) | (Unequal, false) => (n, n),
            _ => return None,
        };
        Some(Guard {
            subject,
            bounds,
            comparison,
        })
    }

    fn proof(
        &self,
        subject: Subject,
        (min, max): Bounds,
        active: &[(usize, Guard)],
    ) -> Option<Vec<usize>> {
        let max_int = i128::from(i64::MAX);
        let (mut lo, mut hi) = match subject {
            Subject::Integer(slot) => match self.slots[slot] {
                Kind::Int(Some((lo, hi))) => (lo.into(), hi.into()),
                Kind::Int(None) => self
                    .integer_literal(slot)
                    .map_or((i128::from(i64::MIN), max_int), |n| (n, n)),
                _ => return None,
            },
            Subject::Length(slot) => match self.definition(slot) {
                Some(step) if let ScalarOp::Collection(items) = &step.op => {
                    let count = items.len() as i128;
                    (count, count)
                }
                _ => (0, max_int),
            },
        };
        let mut guards = Vec::new();
        for (_, guard) in active.iter().filter(|(_, guard)| guard.subject == subject) {
            let narrowed = (lo.max(guard.bounds.0), hi.min(guard.bounds.1));
            if narrowed != (lo, hi) {
                guards.push(guard.comparison);
                (lo, hi) = narrowed;
            }
        }
        // Inconsistent guards do not count as evidence.
        (min <= lo && lo <= hi && hi <= max).then_some(guards)
    }
}

fn evidence(
    proof: Option<Vec<usize>>,
    proved: &'static str,
    checked: &'static str,
) -> (Status, &'static str, Vec<usize>) {
    match proof {
        Some(guards) => (Status::Proved, proved, guards),
        None => (Status::RuntimeChecked, checked, vec![]),
    }
}
