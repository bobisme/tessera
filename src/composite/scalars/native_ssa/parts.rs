//! Sequences that are only concatenated, and whose parts are known before the
//! program runs: a literal, or an ordered map over a literal whose callback
//! chooses an existing value for each item. `seq.append` is the second form.
use super::{
    super::{Kind, Plan, Scalar, ScalarOp, Step, TextOp, flow},
    Binary, comparison,
};
use crate::native_ssa::Compare;

pub(super) struct Parts<'a> {
    /// The kind of the concatenation.
    pub(super) kind: &'a Kind,
    pub(super) slots: Vec<usize>,
}

impl<'a> Parts<'a> {
    /// The parts of the nested sequence that a step defines. An ascription of
    /// one is not followed: it may check a shape.
    pub(super) fn of(plan: &'a Plan, index: usize) -> Option<Self> {
        let kind = match &plan.slots[index + 1] {
            Kind::Seq(item) => item,
            Kind::Dense(item, shape) if shape.len() == 1 => item,
            _ => return None,
        };
        if !matches!(**kind, Kind::Seq(_)) || !concatenated(plan, index + 1) {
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
                if items.len() > 8 || !steps.iter().all(chooses) {
                    return None;
                }
                items
                    .iter()
                    .map(|&value| {
                        let chosen = Choice {
                            plan,
                            item: *item,
                            value: constant(plan, value)?,
                        };
                        let slot = chosen.slot(body.result)?;
                        // Only values from outside the callback exist here.
                        (slot <= body.steps.start).then_some(slot)
                    })
                    .collect::<Option<_>>()?
            }
            _ => return None,
        };
        let same = |&slot: &usize| plan.slots[slot] == **kind;
        slots.iter().all(same).then_some(Self { kind, slots })
    }

    /// Whether `slot` holds the parts that a `concatSeq` step joins.
    pub(super) fn feeds(plan: &Plan, slot: usize) -> bool {
        slot.checked_sub(1)
            .is_some_and(|index| Parts::of(plan, index).is_some())
    }
}

/// Steps that cannot fail and only choose among existing values.
fn chooses(step: &Step) -> bool {
    match &step.op {
        ScalarOp::MapItem
        | ScalarOp::LoopInput { .. }
        | ScalarOp::Constant(..)
        | ScalarOp::Select { .. } => true,
        ScalarOp::Binary(op, _) => comparison(*op).is_some(),
        _ => false,
    }
}

fn constant(plan: &Plan, slot: usize) -> Option<i64> {
    match plan.steps[slot.checked_sub(1)?].op {
        ScalarOp::Constant(Scalar::Int(value), _) => Some(value),
        _ => None,
    }
}

/// The callback evaluated for one item.
struct Choice<'a> {
    plan: &'a Plan,
    item: usize,
    value: i64,
}

impl Choice<'_> {
    fn slot(&self, slot: usize) -> Option<usize> {
        let step = &self.plan.steps[..slot].last();
        let Some(Step {
            op: ScalarOp::Select { arms, .. },
            src,
            ..
        }) = step
        else {
            return Some(slot);
        };
        // A selection outside the callback is an ordinary value; its
        // condition is then rarely constant, and it is chosen as it is.
        let Some(holds) = self.condition(*src) else {
            return Some(slot);
        };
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
fn concatenated(plan: &Plan, slot: usize) -> bool {
    !super::sequence::published(plan, slot)
        && plan.steps.iter().all(|step| {
            matches!(step.op, ScalarOp::Text(TextOp::ConcatSeq, _))
                || !flow::operands(step)
                    .chain(step.op.nested().iter().map(|block| block.result))
                    .any(|used| used == slot)
        })
        && plan
            .steps
            .iter()
            .any(|step| step.src == slot && matches!(step.op, ScalarOp::Text(TextOp::ConcatSeq, _)))
}
