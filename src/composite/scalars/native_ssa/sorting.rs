//! Admit `sort` and `sortBy`: the order of the keys, then the items in it. For
//! `reverse` the order is known.
use super::{
    rows,
    sequence::{Cell, INVALID_CURSOR, REFUSED},
    *,
};
use crate::{FailureClass, composite::scalars::TextOp, native_ssa::rows::Helper};

#[derive(Clone, Copy)]
pub(super) struct Sort {
    pub(super) items: Cell,
    pub(super) by: By,
    /// Moves rows into an order if nothing reads them again.
    pub(super) reorder: Option<FunctionId>,
    pub(super) refused: SiteId,
}

#[derive(Clone, Copy)]
pub(super) enum By {
    /// The items are their own keys, and this function sorts them.
    Items(FunctionId),
    /// How and where the keys are stored, and the failure if there are more or
    /// fewer of them than items.
    Keys {
        cell: Cell,
        slot: usize,
        mismatch: SiteId,
        order: FunctionId,
        pick: FunctionId,
    },
    /// From the last item to the first.
    Backwards {
        /// Allocates one word for each item.
        allocate: FunctionId,
        /// Copies the items in an order. One word is copied without a call.
        pick: Option<FunctionId>,
        invalid: SiteId,
    },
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
        ScalarOp::Text(TextOp::Sort | TextOp::Reverse, _) => None,
        ScalarOp::Text(TextOp::SortBy, [Some(keys), None]) => Some(keys),
        _ => return Ok(None),
    };
    let Some(items) = layouts.cell(&plan.slots[step.src]) else {
        return Ok(None);
    };
    let name = step.op.name();
    let either = |cell: Cell, words, rows| if cell.is_words() { words } else { rows };
    let by = if matches!(step.op, ScalarOp::Text(TextOp::Reverse, _)) {
        let pick = match items {
            Cell::Pair => Some(Helper::PickSpan),
            items if items.is_words() => None,
            _ => Some(Helper::Pick),
        };
        By::Backwards {
            allocate: sequence::declare(sequence::Helper::Allocate, module, contracts)?,
            pick: pick
                .map(|pick| rows::declare(pick, module, contracts))
                .transpose()?,
            invalid: sequence::site(
                module,
                origin,
                FailureClass::Diagnostic,
                name,
                Some(INVALID_CURSOR),
            )?,
        }
    } else if let Some(slot) = keys {
        let Some(cell) = layouts.cell(&plan.slots[slot]) else {
            return Ok(None);
        };
        let class = FailureClass::Precondition;
        By::Keys {
            cell,
            slot,
            mismatch: sequence::site(module, origin, class, name, None)?,
            order: rows::declare(
                either(cell, Helper::OrderSpan, Helper::Order),
                module,
                contracts,
            )?,
            pick: rows::declare(
                either(items, Helper::PickSpan, Helper::Pick),
                module,
                contracts,
            )?,
        }
    } else {
        let sort = either(items, Helper::SortSpan, Helper::Sort);
        By::Items(rows::declare(sort, module, contracts)?)
    };
    let reorder = match by {
        By::Keys { .. } | By::Backwards { .. } if !items.is_words() && items != Cell::Pair => {
            Some(rows::declare(Helper::Reorder, module, contracts)?)
        }
        _ => None,
    };
    Ok(Some(Sort {
        items,
        by,
        reorder,
        refused: sequence::site(module, origin, FailureClass::HostAbort, name, Some(REFUSED))?,
    }))
}
