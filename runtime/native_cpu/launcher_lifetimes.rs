//! When the launcher may free the cells of an array.
//!
//! A slot is a view of a range of one array, its root. The launcher frees a
//! root once every slot that points into it has been read for the last time.
//! Shapes are kept apart and never freed, so guards, extents and messages do
//! not count as reads.
//!
//! If a read were missing here, the reader would find no cells and the program
//! would stop with an internal error. A freed root is never handed out again
//! under its number, so a wrong lifetime cannot change a value.
use super::array_wire::{Action, Array, Stage};

/// Slots with this last read are kept until the results are printed.
pub const END: usize = usize::MAX;

/// Call `read` with every slot whose cells, or whose root, the stage uses.
fn reads(stage: &Stage<'_>, mut read: impl FnMut(usize)) {
    match stage.action {
        // Every input is a range of the root of slot 0.
        Action::Input => read(0),
        // A view of its source. `Each` maps it, `Stack` copies it.
        Action::Alias
        | Action::Flatten
        | Action::Reshape
        | Action::Slice
        | Action::Take
        | Action::Each
        | Action::Stack => read(stage.index),
        // The first result of the stage before slot `index + 1`. That slot
        // holds the roots of all of them.
        Action::Result => read(stage.index + 1),
        Action::Scalar
        | Action::Sum
        | Action::LengthF32
        | Action::Pointwise
        | Action::Filter
        | Action::Matmul
        | Action::SwapAxes
        | Action::SumAxis
        | Action::Exp
        | Action::Embedding
        | Action::Layout => stage.operands.iter().for_each(|&slot| read(slot)),
    }
}

/// The last boundary whose stage reads each slot, or `END`. A slot that no
/// stage reads has the boundary that computes it.
pub fn last_reads(program: &Array<'_>) -> Vec<usize> {
    // Every boundary but the last computes a slot, and slot 0 is an input.
    let slots = 0..program.boundaries.len();
    let mut last: Vec<_> = slots.map(|slot| slot.saturating_sub(1)).collect();
    let mut extend = |slot: usize, at: usize| {
        // Slots beyond these belong to a lifted body.
        if let Some(last) = last.get_mut(slot) {
            *last = at.max(*last);
        }
    };
    for (at, boundary) in program.boundaries.iter().enumerate() {
        let Some(stage) = &boundary.stage else {
            continue;
        };
        reads(stage, |slot| extend(slot, at));
        let Some(each) = &stage.each else {
            continue;
        };
        // Every item reads what the body reads, and a block of items that
        // fails is read again, so all of it lives until the map ends.
        extend(stage.index, each.end);
        let body = program.boundaries.get(at + 1..=each.end).unwrap_or(&[]);
        let lifted = each.lifted.iter().flat_map(|lifted| &lifted.boundaries);
        for stage in body.iter().chain(lifted).filter_map(|b| b.stage.as_ref()) {
            reads(stage, |slot| extend(slot, each.end));
        }
        // A block may give every item a value from outside.
        if let Some(lifted) = &each.lifted {
            extend(lifted.result, each.end);
        }
    }
    for &(_, slot) in &program.fields {
        extend(slot, END);
    }
    extend(program.result, END);
    // Promises are checked after the last stage, against the input.
    for clause in program.contracts.iter().filter(|clause| clause.ensures) {
        extend(clause.slot, END);
        extend(0, END);
    }
    last
}
