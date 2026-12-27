//! Where a one-dimensional array is declared, a `Seq` fits too if the compiler
//! knows that it has the declared length (bn-3tfoh). `map` over a `Vec` gives
//! such a `Seq`, for example.
//!
//! Inference accepts any `Seq` there, because it cannot follow lengths. This
//! check runs on the finished plan. Whether two uses of a name in the signature
//! of a helper have the same length is a question for `call_lengths`.
use super::{
    Kind, Plan, Refused,
    lengths::{Lengths, Witness},
};
use crate::parser::call_note;

/// A step that reads a `Seq` as an array, the fields that lead to it, and the
/// name of its length if this is a result of the entry.
pub(super) type Read = (usize, Vec<usize>, Option<String>);

pub(super) fn check(plan: &Plan, reads: &[Read]) -> Result<(), Refused> {
    let table = Lengths::of(plan);
    for (index, path, name) in reads {
        let step = &plan.steps[*index];
        let field = |slot: usize| plan.slots[slot].at(path).expect("a field of both types");
        let (Kind::Dense(cell, shape), actual) = (field(index + 1), field(step.src)) else {
            unreachable!("a read as an array")
        };
        let length = table.at(step.src, &(path.clone(), 0));
        let axis = length.axis(plan);
        let known = axis.is_some_and(|known| shape[0].is_none() || shape[0] == known)
            && (name.as_ref()).is_none_or(|name| length == Witness::Named(name.clone()));
        if known {
            continue;
        }
        let shown = match (name, shape[0]) {
            (Some(name), _) => name.clone(),
            (None, Some(n)) => n.to_string(),
            (None, None) => "_".into(),
        };
        let why = if axis.is_none() {
            "does not come from an array".to_owned()
        } else {
            format!("is not known to be {shown}")
        };
        let note = call_note(&step.call_lines, step.line);
        return Err(format!(
            "line {}: expected Vec {cell} {shown}, got {actual}, whose length {why}{note}",
            step.line
        )
        .into());
    }
    Ok(())
}
