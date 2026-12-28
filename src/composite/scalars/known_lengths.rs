//! Where a one-dimensional array is declared, a `Seq` fits too if the compiler
//! knows that it has the declared length (bn-3tfoh). `map` over a `Vec` gives
//! such a `Seq`, for example.
//!
//! Inference accepts any `Seq` there, because it cannot follow lengths. This
//! check runs on the finished plan. Whether two uses of a name in the signature
//! of a helper have the same length is a question for `call_lengths`.
use super::{
    Kind, Plan, Refused,
    lengths::{Lengths, Term, Witness},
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
        let place = (path.clone(), 0);
        let from_array = table.from_array(step.src, &place);
        let length = table.term(step.src, &place);
        let named = |name: &String| Term::Of(Witness::Named(name.clone()));
        let known = from_array
            && shape[0].is_none_or(|n| length == Term::Fixed(n))
            && name.as_ref().is_none_or(|name| length == named(name));
        if known {
            continue;
        }
        let shown = match (name, shape[0]) {
            (Some(name), _) => name.clone(),
            (None, Some(n)) => n.to_string(),
            (None, None) => "_".into(),
        };
        let why = if from_array {
            format!("is not known to be {shown}")
        } else {
            "does not come from an array".to_owned()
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
