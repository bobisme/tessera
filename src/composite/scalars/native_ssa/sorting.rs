//! Admit `sort` and `sortBy`: the order of the keys, then the items in it.
use super::{
    rows,
    sequence::{Cell, REFUSED},
    *,
};
use crate::{FailureClass, composite::scalars::TextOp, native_ssa::rows::Helper};

#[derive(Clone, Copy)]
pub(super) struct Sort {
    /// How the keys are stored, and where unless the items are their own.
    pub(super) keys: (Cell, Option<(usize, SiteId)>),
    pub(super) items: Cell,
    pub(super) order: FunctionId,
    pub(super) pick: FunctionId,
    pub(super) refused: SiteId,
}

pub(super) fn operation(
    plan: &Plan,
    step: &Step,
    origin: &Origin,
    layouts: &layouts::Layouts<'_>,
    module: &mut Module,
    contracts: &mut Contracts,
) -> Result<Option<Sort>, ExecutionFailure> {
    let keys = match step.op {
        ScalarOp::Text(TextOp::Sort, _) => None,
        ScalarOp::Text(TextOp::SortBy, [Some(keys), None]) => Some(keys),
        _ => return Ok(None),
    };
    let Some(items) = layouts.cell(&plan.slots[step.src]) else {
        return Ok(None);
    };
    let Some(cell) = layouts.cell(&plan.slots[keys.unwrap_or(step.src)]) else {
        return Ok(None);
    };
    let name = step.op.name();
    let keys = keys
        .map(|keys| {
            let class = FailureClass::Precondition;
            let site = sequence::site(module, origin, class, name, None)?;
            Ok::<_, ExecutionFailure>((keys, site))
        })
        .transpose()?;
    let [order, pick] = [
        (cell, Helper::OrderSpan, Helper::Order),
        (items, Helper::PickSpan, Helper::Pick),
    ]
    .map(|(cell, words, rows)| if cell.is_words() { words } else { rows });
    Ok(Some(Sort {
        keys: (cell, keys),
        items,
        order: rows::declare(order, module, contracts)?,
        pick: rows::declare(pick, module, contracts)?,
        refused: sequence::site(module, origin, FailureClass::HostAbort, name, Some(REFUSED))?,
    }))
}
