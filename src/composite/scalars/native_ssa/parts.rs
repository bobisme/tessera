//! Sequences that are only concatenated, and whose parts are known before the
//! program runs: a literal, or an ordered map over a literal whose callback
//! chooses an existing value for each item. `seq.append` is the second form.
use super::{
    super::{Kind, Plan, Scalar, ScalarOp, Step, TextOp},
    Binary, comparison,
    readers::Readers,
};
use crate::native_ssa::Compare;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

#[derive(Clone)]
pub(in super::super) struct Parts<'a> {
    /// The kind of the concatenation.
    pub(super) kind: &'a Kind,
    pub(in super::super) slots: Vec<usize>,
    /// The items of each part that is a literal nothing else reads. They are
    /// written straight into the concatenation, and the literal is not built.
    pub(super) items: Vec<Option<&'a [usize]>>,
}

/// The concatenations of a plan, and the literals that they make unnecessary.
#[derive(Default)]
pub(super) struct Joined<'a> {
    pub(super) parts: BTreeMap<usize, Parts<'a>>,
    /// The text and the separator of each split that only a join reads. The
    /// step of the join makes its text from them, and the pieces are not built.
    pub(super) replaced: BTreeMap<usize, [usize; 2]>,
    pub(super) unused: BTreeSet<usize>,
}

impl<'a> Joined<'a> {
    /// `rows` tells whether a kind of sequence is stored as rows.
    pub(super) fn new(plan: &'a Plan, readers: &Readers, rows: impl Fn(&Kind) -> bool) -> Self {
        let mut joined = Self::default();
        for index in 0..plan.steps.len() {
            if let Some((split, unused)) = split_for(plan, readers, index) {
                joined.unused.extend(unused);
                joined.replaced.insert(index, split);
            }
            let Some(mut parts) = Parts::of(plan, readers, index) else {
                continue;
            };
            if rows(parts.kind) {
                joined.unused.extend(parts.literals(plan, readers, index));
            }
            joined.parts.insert(index, parts);
        }
        joined
    }

    /// The slots that each concatenation or join reads besides its operands.
    pub(super) fn items(&self) -> BTreeMap<usize, Vec<usize>> {
        let items = |parts: &Parts<'_>| {
            let items = parts.items.iter().flatten();
            items.flat_map(|items| items.iter().copied()).collect()
        };
        self.parts
            .iter()
            .map(|(&at, parts)| (at, items(parts)))
            .chain(
                self.replaced
                    .iter()
                    .map(|(&at, split)| (at, split.to_vec())),
            )
            .collect()
    }
}

impl<'a> Parts<'a> {
    /// The parts of the nested sequence that a step defines. An ascription of
    /// one is not followed: it may check a shape.
    pub(in super::super) fn of(plan: &'a Plan, readers: &Readers, index: usize) -> Option<Self> {
        let kind = match &plan.slots[index + 1] {
            Kind::Seq(item) => item,
            Kind::Dense(item, shape) if shape.len() == 1 => item,
            _ => return None,
        };
        if !matches!(**kind, Kind::Seq(_)) || !concatenated(plan, readers, index + 1) {
            return None;
        }
        let step = &plan.steps[index];
        let slots = match &step.op {
            ScalarOp::Collection(items) => items.to_vec(),
            ScalarOp::Map {
                item,
                body,
                parallel: false,
            } => {
                let literal = &plan.steps[step.src.checked_sub(1)?].op;
                let ScalarOp::Collection(items) = literal else {
                    return None;
                };
                let steps = &plan.steps[body.steps.clone()];
                if items.len() > 8 || !steps.iter().all(|step| chooses(plan, step)) {
                    return None;
                }
                items
                    .iter()
                    .map(|&value| {
                        let chosen = Choice {
                            plan,
                            body: &body.steps,
                            item: *item,
                            value: constant(plan, value)?,
                        };
                        chosen.slot(body.result)
                    })
                    .collect::<Option<_>>()?
            }
            _ => return None,
        };
        let same = |&slot: &usize| plan.slots[slot] == **kind;
        slots.iter().all(same).then(|| Self {
            kind,
            items: vec![None; slots.len()],
            slots,
        })
    }

    /// Find the literals among the parts of the step at `index`, and return
    /// the steps that need no storage then.
    fn literals(&mut self, plan: &'a Plan, all: &Readers, index: usize) -> Vec<usize> {
        let mut unused = Vec::new();
        // The list that a callback chooses from is known already.
        let body = match &plan.steps[index].op {
            ScalarOp::Map { body, .. } => {
                let list = plan.steps[index].src;
                let here = |reader| reader == index || body.steps.contains(&reader);
                if all.only(list, here) {
                    unused.push(list - 1);
                }
                body.steps.clone()
            }
            _ => index..index,
        };
        for (at, &part) in self.slots.iter().enumerate().skip(1) {
            if self.slots.iter().filter(|&&other| other == part).count() != 1 {
                continue;
            }
            // Follow the literal through ascriptions that check nothing.
            let mut chain = Vec::new();
            let (mut slot, mut readers) = (part, body.start..index + 1);
            while let Some(step) = slot.checked_sub(1)
                && all.only(slot, |reader| readers.contains(&reader))
            {
                chain.push(step);
                match &plan.steps[step].op {
                    ScalarOp::Ascribe(_, None) if !plan.slots[slot].has_shape() => {
                        (slot, readers) = (plan.steps[step].src, step..step + 1);
                    }
                    ScalarOp::Collection(items) if (1..=8).contains(&items.len()) => {
                        self.items[at] = Some(items);
                        unused.append(&mut chain);
                        break;
                    }
                    _ => break,
                }
            }
        }
        unused
    }

    /// Whether `slot` holds the parts that a `concatSeq` step joins.
    pub(super) fn feeds(plan: &Plan, readers: &Readers, slot: usize) -> bool {
        slot.checked_sub(1)
            .is_some_and(|index| Parts::of(plan, readers, index).is_some())
    }
}

/// Steps that cannot fail and only choose among existing values.
fn chooses(plan: &Plan, step: &Step) -> bool {
    match &step.op {
        ScalarOp::MapItem
        | ScalarOp::LoopInput { .. }
        | ScalarOp::Constant(..)
        | ScalarOp::Select { .. } => true,
        // The shapes of two arrays may not fit.
        ScalarOp::Binary(op, rhs) => {
            let array = |slot: usize| matches!(plan.slots[slot], Kind::Dense(..));
            comparison(*op).is_some() && !array(step.src) && !array(*rhs)
        }
        _ => false,
    }
}

fn constant(plan: &Plan, slot: usize) -> Option<i64> {
    match &plan.steps[slot.checked_sub(1)?].op {
        ScalarOp::Constant(Scalar::Int(value), _) => value.word_or_error().ok(),
        _ => None,
    }
}

/// The callback evaluated for one item.
struct Choice<'a> {
    plan: &'a Plan,
    body: &'a Range<usize>,
    item: usize,
    value: i64,
}

impl Choice<'_> {
    /// The value from outside the callback that a slot of it holds.
    fn slot(&self, slot: usize) -> Option<usize> {
        // A selection outside is a value like any other. Its arms are not: they
        // exist only inside it, even if its condition is known.
        let step = slot.checked_sub(1).filter(|step| self.body.contains(step));
        let Some(step) = step else {
            return Some(slot);
        };
        let ScalarOp::Select { arms, .. } = &self.plan.steps[step].op else {
            return None;
        };
        let holds = self.condition(self.plan.steps[step].src)?;
        self.slot(arms[usize::from(!holds)].result)
    }

    fn int(&self, slot: usize) -> Option<i64> {
        if slot == self.item {
            Some(self.value)
        } else {
            constant(self.plan, slot)
        }
    }

    fn condition(&self, slot: usize) -> Option<bool> {
        let step = &self.plan.steps[slot.checked_sub(1)?];
        let ScalarOp::Binary(op, rhs) = step.op else {
            return None;
        };
        let [a, b] = [self.int(step.src)?, self.int(rhs)?];
        Some(match comparison(op as Binary)? {
            Compare::Eq => a == b,
            Compare::Ne => a != b,
            Compare::Lt => a < b,
            Compare::Le => a <= b,
            Compare::Gt => a > b,
            Compare::Ge => a >= b,
        })
    }
}

/// Whether every reader of a slot is `concatSeq`.
fn concatenated(plan: &Plan, readers: &Readers, slot: usize) -> bool {
    let is = |step: &Step| matches!(step.op, ScalarOp::Text(TextOp::ConcatSeq, _));
    readers.only(slot, |index| is(&plan.steps[index]))
}

/// The text and separator of the split whose pieces this step alone reads, to
/// join them, and the steps that need no storage then. The pieces may be
/// ascribed a type.
fn split_for(plan: &Plan, readers: &Readers, index: usize) -> Option<([usize; 2], Vec<usize>)> {
    let ScalarOp::Text(TextOp::JoinLiteral, _) = plan.steps[index].op else {
        return None;
    };
    let (mut reader, mut unused) = (index, Vec::new());
    loop {
        let slot = plan.steps[reader].src;
        let step = slot.checked_sub(1)?;
        if plan.slots[slot].has_shape() || !readers.only(slot, |other| other == reader) {
            return None;
        }
        unused.push(step);
        match plan.steps[step].op {
            ScalarOp::Ascribe(_, None) => reader = step,
            ScalarOp::Text(TextOp::SplitLiteral, [Some(separator), None]) => {
                let text = plan.steps[step].src;
                return (plan.slots[text] == Kind::String).then_some(([text, separator], unused));
            }
            _ => return None,
        }
    }
}

/// Whether a slot holds the pieces of a split, perhaps ascribed a type, that
/// are only counted, so that nothing needs the pieces themselves.
pub(super) fn counted(plan: &Plan, readers: &Readers, slot: usize) -> bool {
    let Some(step) = slot.checked_sub(1).map(|index| &plan.steps[index]) else {
        return false;
    };
    match step.op {
        ScalarOp::Text(TextOp::SplitLiteral, _) => only_counted(plan, readers, slot),
        ScalarOp::Ascribe(_, None) => counted(plan, readers, step.src),
        _ => false,
    }
}

fn only_counted(plan: &Plan, readers: &Readers, slot: usize) -> bool {
    readers.only(slot, |index| match plan.steps[index].op {
        ScalarOp::Text(TextOp::Length, _) => true,
        ScalarOp::Ascribe(_, None) => only_counted(plan, readers, index + 1),
        _ => false,
    })
}
