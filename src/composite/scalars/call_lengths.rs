//! Whether each name of a length in a helper's signature stands for one length
//! in each call, although no type says how long the arrays are (bn-3hurw).
//!
//! Inference leaves such a length unknown. This check runs once on the finished
//! plan, and only if there is one: inference reads the body of a loop more than
//! once, and a loop state can lose its length on the way.
use super::{
    Plan, Refused, ScalarOp, Step,
    lengths::{Lengths, Witness},
    sized,
    symbolic::{Boundary, Calls},
};
use crate::{modules::variants::LinkedTypes, parser::call_note};
use std::{collections::BTreeMap, ops::Range};

#[cfg(test)]
#[path = "call_lengths_tests.rs"]
mod tests;

#[derive(Clone, PartialEq)]
enum Length {
    Fixed(usize),
    Of(Witness),
}

/// `checks` are the steps that compare a value with a signature, and `starts`
/// the first step of each call.
pub(super) fn check(
    plan: &mut Plan,
    checks: &[(usize, Boundary)],
    starts: &[usize],
    linked: &LinkedTypes,
) -> Result<(), Refused> {
    let table = Lengths::of(plan);
    let mut calls = Calls::default();
    let mut known = BTreeMap::new();
    let loops: Vec<_> = (plan.steps.iter())
        .filter(|step| !runs_once(&step.op))
        .flat_map(|step| step.op.nested().iter().map(|block| block.steps.clone()))
        .collect();
    #[cfg(debug_assertions)]
    let mut accepted = Vec::new();
    let line = |line: usize| linked.lines.get(line.checked_sub(1)?).copied();
    let describe = |length: &Length| match length {
        Length::Fixed(n) => n.to_string(),
        Length::Of(Witness::Named(name)) => format!("the entry's '{name}'"),
        Length::Of(witness) => table.describe(plan, witness, |span| line(span.line)),
    };
    for (index, boundary) in checks {
        let step = &plan.steps[*index];
        let at = |why| at_call(step, why);
        let actual = sized::seen(&plan.slots[step.src], &plan.slots[index + 1]);
        let found = calls.named_lengths(boundary, &actual);
        for named in found.map_err(at)? {
            let name = &named.name;
            let refuse = |why| Err(at(boundary.error(why)));
            let length = match (named.length, named.inside) {
                (Some(n), _) => Length::Fixed(n),
                (None, Some(head)) => {
                    return refuse(format!(
                        "'{name}' is inside {head}, where nothing compares lengths; write '_' instead"
                    ));
                }
                (None, None) => {
                    let length = table.at(step.src, &named.place);
                    // The place where the length first appeared can say it.
                    match length.fixed(plan) {
                        Some(n) => Length::Fixed(n),
                        None => Length::Of(length),
                    }
                }
            };
            if let Length::Of(Witness::Slot(slot, _)) = &length
                && changes(&loops, *index, starts[boundary.call()], *slot)
            {
                let length = describe(&length);
                return refuse(format!(
                    "'{name}' needs one length for the whole call, but {length} can change in each turn of a loop"
                ));
            }
            #[cfg(debug_assertions)]
            if let Length::Of(witness) = &length {
                accepted.push((*index, (named.place, witness.clone())));
            }
            let first = known.entry((boundary.call(), named.name.clone()));
            let first = first.or_insert_with(|| length.clone());
            if *first != length {
                let [first, length] = [&*first, &length].map(describe);
                return refuse(format!(
                    "'{name}' needs equal lengths, but {first} and {length} are not known to be equal"
                ));
            }
        }
    }
    #[cfg(debug_assertions)]
    for (index, pair) in accepted {
        plan.equal_lengths.entry(index).or_default().push(pair);
    }
    Ok(())
}

fn at_call(step: &Step, why: String) -> Refused {
    let note = call_note(&step.call_lines, step.line);
    Refused {
        message: format!("line {}: {why}{note}", step.line),
        lengths: true,
        rounds: false,
        call: vec![],
    }
}

/// Whether the step at `index` runs more than once in a call that begins at
/// `start`, and each time the slot can have another length.
fn changes(loops: &[Range<usize>], index: usize, start: usize, slot: usize) -> bool {
    loops
        .iter()
        .any(|body| body.start >= start && body.contains(&index) && slot > body.start)
}

/// Whether the blocks of a step run at most once each time that it runs. One
/// that is not listed counts as a loop, which can only refuse too much.
fn runs_once(op: &ScalarOp) -> bool {
    matches!(op, ScalarOp::TaskPair(pair) if !pair.op.serves())
        || matches!(
            op,
            ScalarOp::Select { .. }
                | ScalarOp::Logical { .. }
                | ScalarOp::Chain(_)
                | ScalarOp::Match(_)
                | ScalarOp::Boundary(_)
                | ScalarOp::Contract { .. }
                | ScalarOp::MapErr { .. }
                | ScalarOp::WithFile { .. }
                | ScalarOp::ExpectFailure { .. }
        )
}

/// Compare what the check above took as equal, in debug builds only.
#[cfg(debug_assertions)]
impl Plan {
    pub(super) fn compare_lengths(
        &self,
        index: usize,
        values: &[super::Scalar],
        inputs: &[super::Scalar],
    ) -> Result<(), crate::ExecutionFailure> {
        for (place, witness) in self.equal_lengths.get(&index).into_iter().flatten() {
            let step = &self.steps[index];
            let expected = match witness {
                Witness::Slot(slot, place) => length(&values[*slot], place),
                Witness::Input(argument, place) => length(&inputs[*argument], place),
                Witness::Named(name) => (self.extent_signature.iter())
                    .flat_map(|signature| signature.input_names().into_iter().enumerate())
                    .flat_map(|(argument, names)| names.into_iter().map(move |n| (argument, n)))
                    .find(|(_, extent)| extent.name == *name)
                    .and_then(|(argument, extent)| {
                        length(&inputs[argument], &(extent.path, extent.axis))
                    }),
            };
            // A value that was moved out has no length.
            if let (Some(a), Some(b)) = (length(&values[step.src], place), expected)
                && a != b
            {
                return Err(crate::ExecutionFailure::new(
                    crate::FailureClass::Diagnostic,
                    "ascription",
                    format!(
                        "internal error in the Tessera compiler, not in this program: it took the lengths {a} and {b} in a call as equal"
                    ),
                ));
            }
        }
        Ok(())
    }
}

#[cfg(debug_assertions)]
fn length(value: &super::Scalar, (path, axis): &super::lengths::Place) -> Option<usize> {
    use super::Scalar;
    let value = path.iter().try_fold(value, |value, &at| match value {
        Scalar::Tuple(items) => items.get(at),
        Scalar::Record(fields) => fields.get(at).map(|(_, field)| field),
        _ => None,
    })?;
    match value {
        Scalar::Dense { shape, .. } => shape.get(*axis).copied(),
        Scalar::Seq(items) if *axis == 0 => Some(items.len()),
        _ => None,
    }
}
