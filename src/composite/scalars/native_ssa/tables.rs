//! `Seq (Int, Int)` as a flat span of interleaved pairs. Tables themselves are
//! `buffer<rows>` values; see `rows.rs`.
use super::{
    sequence::{self, Helper},
    *,
};
use crate::{FailureClass, composite::scalars::TextOp};

#[cfg(all(test, target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
mod tests;

pub(super) fn is_pairs(kind: &Kind) -> bool {
    matches!(kind, Kind::Seq(item) if matches!(item.as_ref(), Kind::Tuple(items)
        if items.len() == 2 && items.iter().all(Kind::unbounded)))
}

#[derive(Clone, Copy)]
pub(super) enum Operation {
    Length,
    Pair {
        callee: FunctionId,
        offset: usize,
        failure: SiteId,
    },
}

/// How a table operation changes one key.
#[derive(Clone, Copy)]
pub(super) enum Update {
    Remove,
    Insert(Option<usize>),
    Optional(usize),
}

pub(super) fn operation(
    plan: &Plan,
    step: &Step,
    origin: &Origin,
    module: &mut Module,
    contracts: &mut Contracts,
) -> Result<Option<Operation>, ExecutionFailure> {
    if !is_pairs(&plan.slots[step.src]) {
        return Ok(None);
    }
    Ok(match step.op {
        ScalarOp::Text(TextOp::Length, _) => Some(Operation::Length),
        ScalarOp::Text(TextOp::Index, [Some(offset), None]) => Some(Operation::Pair {
            callee: sequence::declare(Helper::Pair, module, contracts)?,
            offset,
            failure: sequence::site(module, origin, FailureClass::Bounds, step.op.name(), None)?,
        }),
        _ => None,
    })
}
