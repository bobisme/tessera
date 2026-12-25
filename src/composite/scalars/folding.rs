//! An optional overlay on the typed scalar program. Failed speculation never
//! changes a step, its source provenance, or the surrounding control flow.
use super::{Block, Kind, Scalar, ScalarOp, Step};
use std::fmt::Write;

#[derive(Clone, Copy, Debug)]
pub struct FoldBudget {
    /// Typed slots visited plus steps inspected to prove a selected block safe.
    pub steps: usize,
    /// Logical bytes retained for fold decisions (64 per slot).
    pub memory_bytes: usize,
    /// Maximum already-inlined helper depth eligible for folding (entry = 0).
    pub expansion_depth: usize,
    /// Maximum nonliteral typed slots replaced with precomputed values.
    pub specializations: usize,
}

impl Default for FoldBudget {
    fn default() -> Self {
        Self {
            steps: 16_384,
            memory_bytes: 65_536,
            expansion_depth: 32,
            specializations: 512,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) enum Value {
    Int(i64),
    Bool(bool),
    Unit,
}

impl Value {
    fn from_scalar(value: &Scalar) -> Option<Self> {
        Some(match *value {
            Scalar::Int(ref x) => Self::Int(x.word_or_error().ok()?),
            Scalar::Bool(x) => Self::Bool(x),
            Scalar::Unit => Self::Unit,
            _ => return None,
        })
    }
}

impl From<Value> for Scalar {
    fn from(value: Value) -> Self {
        match value {
            Value::Int(x) => Self::int(x),
            Value::Bool(x) => Self::Bool(x),
            Value::Unit => Self::Unit,
        }
    }
}

type Limit = &'static str;

#[derive(Clone, Copy)]
enum Decision {
    Fold(Value),
    Retain(&'static str),
}

pub(super) struct Folds {
    budget: FoldBudget,
    decisions: Vec<(usize, Decision)>,
    stopped: Option<(usize, Limit)>,
}

impl Folds {
    pub(super) fn plan(steps: &[Step], slots: &[Kind], budget: FoldBudget) -> Self {
        let mut folds = Self {
            budget,
            decisions: vec![],
            stopped: None,
        };
        let mut fuel = budget.steps;
        let mut specializations = budget.specializations;
        let mut memory = budget.memory_bytes;
        for (i, step) in steps.iter().enumerate() {
            let id = i + 1;
            let result = (|| {
                spend_step(&mut fuel)?;
                let Some(decision) = folds.attempt(id, step, steps, slots, &mut fuel)? else {
                    return Ok(());
                };
                if matches!(decision, Decision::Fold(_)) {
                    specializations = specializations.checked_sub(1).ok_or("specialization")?;
                }
                // Charge a fixed amount, independent of host pointer width and
                // allocator layout. Decisions contain only fixed-size values.
                memory = memory.checked_sub(64).ok_or("memory")?;
                folds.decisions.push((id, decision));
                Ok(())
            })();
            if let Err(limit) = result {
                folds.stopped = Some((id, limit));
                break;
            }
        }
        folds
    }

    pub(super) fn value(&self, id: usize) -> Option<Value> {
        let index = self
            .decisions
            .binary_search_by_key(&id, |(slot, _)| *slot)
            .ok()?;
        match self.decisions[index].1 {
            Decision::Fold(value) => Some(value),
            Decision::Retain(_) => None,
        }
    }

    fn known(&self, id: usize, steps: &[Step]) -> Option<Value> {
        let step = steps.get(id.checked_sub(1)?)?;
        if let ScalarOp::Constant(value, _) = &step.op {
            if step.helper_depth <= self.budget.expansion_depth {
                return Value::from_scalar(value);
            }
            return None;
        }
        self.value(id)
    }

    fn attempt(
        &self,
        id: usize,
        step: &Step,
        steps: &[Step],
        slots: &[Kind],
        fuel: &mut usize,
    ) -> Result<Option<Decision>, Limit> {
        // F64 and F32 operations may depend on target behavior or emit runtime
        // warnings. Text, products, collections and host actions are also out
        // of scope. Only Int, Bool and Unit values can enter this evaluator.
        if !matches!(slots[id], Kind::Int(_) | Kind::I64 | Kind::U8 | Kind::Bool | Kind::Unit)
            || !matches!(
                step.op,
                ScalarOp::Unary(_)
                    | ScalarOp::Binary(..)
                    | ScalarOp::Select { .. }
                    | ScalarOp::Logical { .. }
                    | ScalarOp::Chain(_)
            )
        {
            return Ok(None);
        }
        if step.helper_depth > self.budget.expansion_depth {
            return Ok(Some(Decision::Retain("expansion depth budget")));
        }
        let known = |slot| self.known(slot, steps);
        let Some(left) = known(step.src) else {
            return Ok(None);
        };
        let value = match &step.op {
            ScalarOp::Unary(op) => op.apply_as(left.into(), &slots[id]),
            ScalarOp::Binary(op, rhs) => {
                let Some(right) = known(*rhs) else {
                    return Ok(None);
                };
                op.apply(left.into(), right.into(), slots[id].clone(), |_| {
                    unreachable!("folding never implicitly converts to F64")
                })
            }
            ScalarOp::Select { arms, .. } => {
                let arm = &arms[usize::from(!Scalar::from(left).boolean())];
                return self
                    .fold_block(arm, steps, fuel)
                    .map(|v| v.map(Decision::Fold));
            }
            ScalarOp::Logical { rhs, and } => {
                if Scalar::from(left).boolean() != *and {
                    return Ok(Some(Decision::Fold(left)));
                }
                return self
                    .fold_block(rhs, steps, fuel)
                    .map(|v| v.map(Decision::Fold));
            }
            ScalarOp::Chain(links) => {
                let mut value = left;
                for link in links {
                    if !Scalar::from(value).boolean() {
                        break;
                    }
                    let Some(next) = self.fold_block(link, steps, fuel)? else {
                        return Ok(None);
                    };
                    value = next;
                }
                return Ok(Some(Decision::Fold(value)));
            }
            _ => unreachable!("eligible operations checked above"),
        };
        Ok(match value {
            Ok(value) => Value::from_scalar(&value).map(Decision::Fold),
            Err(_) => Some(Decision::Retain("checked evaluation failed")),
        })
    }

    // Prove that dropping the selected block cannot drop an effect, warning or
    // failure, including from statements whose values the result does not use.
    // A folded nested control already proved this for its own selected region.
    fn fold_block(
        &self,
        block: &Block,
        steps: &[Step],
        fuel: &mut usize,
    ) -> Result<Option<Value>, Limit> {
        spend_step(fuel)?;
        let result = self.known(block.result, steps);
        if result.is_none() {
            return Ok(None);
        }
        let mut end = block.steps.end;
        while end > block.steps.start {
            spend_step(fuel)?;
            if self.known(end, steps).is_none() {
                return Ok(None);
            }
            let i = end - 1;
            end = steps[i].op.first_nested_step().unwrap_or(i);
        }
        Ok(result)
    }

    pub(super) fn explain(&self, steps: &[Step], text: &mut String) {
        let budget = self.budget;
        write!(
            text,
            "\nOptional scalar folding: {} steps, {} memory bytes, expansion depth {}, {} specializations",
            budget.steps, budget.memory_bytes, budget.expansion_depth, budget.specializations
        )
        .unwrap();
        for &(id, decision) in &self.decisions {
            let op = steps[id - 1].op.name();
            match decision {
                Decision::Fold(value) => {
                    write!(text, "\n  %{id}: folded {op} to {}", Scalar::from(value)).unwrap();
                }
                Decision::Retain(reason) => {
                    write!(text, "\n  %{id}: kept {op} at runtime ({reason})").unwrap();
                }
            }
        }
        if let Some((id, limit)) = self.stopped {
            write!(
                text,
                "\n  %{id} onward: kept at runtime ({limit} budget exhausted)"
            )
            .unwrap();
        }
    }
}

fn spend_step(fuel: &mut usize) -> Result<(), Limit> {
    *fuel = fuel.checked_sub(1).ok_or("step")?;
    Ok(())
}
