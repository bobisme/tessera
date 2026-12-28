//! Read-only evidence from typed scalar slots. This pass does not change
//! type checking or remove runtime checks.
use super::{Binary, Block, Kind, Plan, Repeat, Repetition, Scalar, ScalarOp, Step, TextOp, Unary};
use crate::{
    SourceSpan,
    modules::{RefinementObligation, RefinementStatus as Status},
};
use std::collections::BTreeMap;

const SUBTRACTED: &str =
    "a smaller U8 stops the program; subtracting from toInt(b) gives a negative Int";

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
    /// For `check`: subtractions of a literal from a U8 that can stop.
    pub(crate) fn subtractions(&self) -> Vec<String> {
        let found = self.refinement_obligations(|span| Some(span.clone()));
        let mut notes: Vec<_> = (found.iter())
            .filter(|found| found.reason == SUBTRACTED && found.status != Status::Proved)
            .filter_map(|found| {
                let line = found.call.as_ref().or(found.site.as_ref())?.line;
                let n = found.predicate.strip_prefix("value ≥ ")?;
                Some(format!(
                    "line {line}: this stops the program if the U8 is below {n}; write toInt(b) - {n} for an Int that can be negative"
                ))
            })
            .collect();
        notes.dedup();
        notes
    }

    pub(crate) fn refinement_obligations(
        &self,
        mut locate: impl FnMut(&SourceSpan) -> Option<SourceSpan>,
    ) -> Vec<RefinementObligation> {
        let mut regions = Regions::new();
        for step in &self.steps {
            match &step.op {
                ScalarOp::Select { arms } => {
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
                ScalarOp::Repeat(ref repeat) if repeat.kind == Repetition::LoopDecreasing => {
                    // The size that the first round takes, of the state that
                    // the loop starts from.
                    let first = self.loop_size(repeat).map(|size| {
                        let own = repeat.state == Some(self.countdown_value(size));
                        repeat.seed.filter(|_| own).unwrap_or(size)
                    });
                    let nonnegative = first.and_then(|size| {
                        let made = self.definition(self.unascribed(size));
                        if made.is_some_and(|step| {
                            matches!(step.op, ScalarOp::Text(TextOp::Length, _))
                        }) {
                            return Some(vec![]);
                        }
                        self.proof(self.integer_subject(size), (0, i128::MAX), &active)
                    });
                    let (status, reason, guards) = evidence(
                        nonnegative.clone(),
                        "initial integer bounds imply nonnegativity",
                        "the loop checks the initial measure before calling the step",
                    );
                    record(
                        "initial loop measure is nonnegative".into(),
                        status,
                        reason,
                        guards,
                    );
                    let countdown = self.countdown_proof(repeat);
                    if let (Some(mut initial_guards), Some(guard)) = (nonnegative, countdown) {
                        initial_guards.push(guard);
                        record(
                            "loop terminates successfully".into(),
                            Status::Proved,
                            "the initial measure is nonnegative and the guarded countdown reaches zero and stops",
                            initial_guards,
                        );
                    } else {
                        record(
                            "loop measure strictly decreases and stays nonnegative".into(),
                            Status::RuntimeChecked,
                            "the loop checks the size of each Continue before it calls the step again",
                            vec![],
                        );
                        record(
                            "loop terminates successfully".into(),
                            Status::Unresolved,
                            if countdown.is_some() {
                                "the countdown reaches Stop on nonnegative input; initial nonnegativity is only runtime checked"
                            } else {
                                "checking backedges does not prove that the step returns or reaches Stop"
                            },
                            vec![],
                        );
                    }
                }
                ScalarOp::Repeat(ref repeat) if repeat.kind == Repetition::LoopFuel => {
                    record(
                        "loop reaches Stop before fuel runs out".into(),
                        Status::Unresolved,
                        "fuel limits step calls; exhaustion does not establish progress or termination",
                        vec![],
                    );
                }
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
                ScalarOp::Binary(Binary::Add | Binary::Sub | Binary::Mul, _)
                | ScalarOp::Elementwise(Binary::Add | Binary::Sub | Binary::Mul, _)
                | ScalarOp::Text(TextOp::Reduce(_), _)
                | ScalarOp::ParSum
                    if *self.slots[i + 1].cell() == Kind::U8 =>
                {
                    // `byte - 48` is the likely mistake: it stops on a byte
                    // below 48, where an Int would be negative.
                    let subtracted = match step.op {
                        ScalarOp::Binary(Binary::Sub, rhs) => self.integer_literal(rhs),
                        _ => None,
                    };
                    if let Some(n) = subtracted {
                        let proof = self.proof(self.integer_subject(src), (n, 255), &active);
                        let (status, _, guards) = evidence(proof, "", "");
                        let reason = match status {
                            Status::Proved => "bounds imply that the result is a U8",
                            _ => SUBTRACTED,
                        };
                        record(format!("value ≥ {n}"), status, reason, guards);
                    } else {
                        record(
                            "result ∈ 0..255".into(),
                            Status::RuntimeChecked,
                            "arithmetic on U8 stops outside 0..255; toInt(b) gives an Int",
                            vec![],
                        );
                    }
                }
                _ => {}
            }
        }
        report
    }

    /// What the size function of `loopDecreasing` returns.
    fn loop_size(&self, repeat: &Repeat) -> Option<usize> {
        let (_, checked) = repeat.size?;
        Some(self.definition(checked)?.src)
    }

    // A proof is earned only for the whole pure countdown, including its
    // stopping arm. Refuse other work within the callback, even work whose
    // result is discarded: it could fail or suspend before the backedge.
    fn countdown_proof(&self, repeat: &Repeat) -> Option<usize> {
        let state = repeat.state?;
        // The state is its own size.
        if self.countdown_value(self.loop_size(repeat)?) != state {
            return None;
        }
        let result_slot = self.countdown_value(repeat.body.result);
        let result = self.definition(result_slot)?;
        let ScalarOp::Select { arms } = &result.op else {
            return None;
        };
        let guard_slot = self.countdown_value(result.src);
        let guard = self.definition(guard_slot)?;
        let ScalarOp::Binary(Binary::Greater, zero) = guard.op else {
            return None;
        };
        let yes = self.definition(self.countdown_value(arms[0].result))?;
        let no = self.definition(self.countdown_value(arms[1].result))?;
        let decrement_slot = self.countdown_value(yes.src);
        let decrement = self.definition(decrement_slot)?;
        let ScalarOp::Binary(Binary::Sub, one) = decrement.op else {
            return None;
        };
        (self.countdown_value(guard.src) == state
            && self.integer_literal(zero) == Some(0)
            && matches!(yes.op, ScalarOp::Transition { stop: false })
            && matches!(no.op, ScalarOp::Transition { stop: true })
            && self.countdown_value(no.src) == state
            && self.countdown_value(decrement.src) == state
            && self.integer_literal(one) == Some(1)
            && repeat.body.steps.clone().all(|i| match self.steps[i].op {
                ScalarOp::Constant(Scalar::Int(_), _)
                | ScalarOp::LoopInput { item: false }
                | ScalarOp::Shrinks(_)
                | ScalarOp::Transition { .. }
                | ScalarOp::Boundary(_) => true,
                ScalarOp::Ascribe(..) => self.slots[i + 1] == self.slots[self.steps[i].src],
                _ => [result_slot, guard_slot, decrement_slot].contains(&(i + 1)),
            }))
        .then_some(guard_slot)
    }

    fn countdown_value(&self, mut slot: usize) -> usize {
        while let Some(step) = self.definition(slot) {
            match &step.op {
                ScalarOp::Ascribe(..) if self.slots[slot] == self.slots[step.src] => {
                    slot = step.src;
                }
                ScalarOp::Boundary(block) => slot = block.result,
                _ => break,
            }
        }
        slot
    }

    pub(super) fn definition(&self, slot: usize) -> Option<&Step> {
        self.steps.get(slot.checked_sub(1)?)
    }

    // An ascription can fail, but on success it preserves the original value.
    // An array read as a sequence keeps its length and items.
    fn unascribed(&self, mut slot: usize) -> usize {
        while let Some(step) = self.definition(slot) {
            match step.op {
                ScalarOp::Ascribe(..) | ScalarOp::ToSeq => slot = step.src,
                ScalarOp::Unary(Unary::ToInt | Unary::ToI64)
                    if self.slots[step.src] == Kind::U8 =>
                {
                    slot = step.src;
                }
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
        match &self.definition(self.unascribed(slot))?.op {
            ScalarOp::Constant(Scalar::Int(value), _) => value.word_or_error().ok().map(Into::into),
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
        if !self.slots[value].whole() {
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
                Kind::U8 => (0, 255),
                Kind::Int(None) => self
                    .integer_literal(slot)
                    .map_or((i128::MIN, i128::MAX), |n| (n, n)),
                Kind::I64 => self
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
