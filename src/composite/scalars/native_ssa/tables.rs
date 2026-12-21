//! Flat private layouts for ordered Map Int Int, Set Int and their pair views.
use super::{
    sequence::{self, BUFFER, Helper},
    *,
};
use crate::{
    FailureClass,
    composite::scalars::{TextOp, table_storage::FREQUENCY_OVERFLOW, tables::TableOp},
};

#[cfg(all(test, target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
mod tests;

pub(super) fn is_table(kind: &Kind) -> bool {
    match kind {
        Kind::Map(key, item) => **key == Kind::INT && **item == Kind::INT,
        Kind::Set(key) => **key == Kind::INT,
        _ => false,
    }
}

pub(super) fn is_pairs(kind: &Kind) -> bool {
    matches!(kind, Kind::Seq(item) if matches!(item.as_ref(), Kind::Tuple(items)
        if items.as_ref() == [Kind::INT, Kind::INT]))
}

pub(super) fn storage(kind: &Kind) -> Option<Type> {
    (is_table(kind) || is_pairs(kind)).then_some(BUFFER)
}

#[derive(Clone, Copy)]
pub(super) enum Operation {
    Alias,
    Length {
        pairs: bool,
    },
    Pair {
        callee: FunctionId,
        offset: usize,
        failure: SiteId,
    },
    Frequencies {
        callee: FunctionId,
        overflow: SiteId,
        allocation: SiteId,
    },
    Call {
        callee: FunctionId,
        width: i64,
        mode: Call,
    },
}

#[derive(Clone, Copy)]
pub(super) enum Call {
    Build {
        storage: Type,
        failure: SiteId,
    },
    Change {
        key: usize,
        update: Update,
        failure: SiteId,
    },
    Query {
        key: usize,
        failure: Option<SiteId>,
    },
    Equal {
        rhs: usize,
        negate: bool,
    },
}

#[derive(Clone, Copy)]
pub(super) enum Update {
    Remove,
    Insert(Option<usize>),
    Optional(usize),
}

pub(super) fn operation(
    plan: &Plan,
    step: &Step,
    index: usize,
    origin: &Origin,
    module: &mut Module,
    contracts: &mut Contracts,
) -> Result<Option<Operation>, ExecutionFailure> {
    let input = &plan.slots[step.src];
    let result = &plan.slots[index + 1];
    let pairs = is_pairs(input);
    let table = is_table(input);
    let site = |module: &mut Module, class, message| {
        sequence::site(module, origin, class, step.op.name(), message)
    };
    let allocation = |module: &mut Module| {
        site(
            module,
            FailureClass::HostAbort,
            Some("host allocator refused native table result"),
        )
    };
    let width = if pairs || matches!(input, Kind::Map(..)) {
        2
    } else {
        1
    };
    let (helper, mode) = match step.op {
        ScalarOp::Binary(op @ (Binary::Equal | Binary::Unequal), rhs)
            if table && *input == plan.slots[rhs] =>
        {
            (
                Helper::TableEqual,
                Call::Equal {
                    rhs,
                    negate: matches!(op, Binary::Unequal),
                },
            )
        }
        ScalarOp::Text(TextOp::Length, _) if pairs || table => {
            return Ok(Some(Operation::Length { pairs: width == 2 }));
        }
        ScalarOp::Text(TextOp::Index, [Some(offset), None]) if pairs => {
            let callee = sequence::declare(Helper::TablePair, module, contracts)?;
            let failure = site(module, FailureClass::Bounds, None)?;
            return Ok(Some(Operation::Pair {
                callee,
                offset,
                failure,
            }));
        }
        ScalarOp::Text(TextOp::Table(op), args) => match (op, args) {
            (TableOp::Frequencies, _) if sequence::is_sequence(input) && is_table(result) => {
                return Ok(Some(Operation::Frequencies {
                    callee: sequence::declare(Helper::TableFrequencies, module, contracts)?,
                    overflow: site(module, FailureClass::Arithmetic, Some(FREQUENCY_OVERFLOW))?,
                    allocation: allocation(module)?,
                }));
            }
            (TableOp::MapFromEntries, _) if pairs && is_table(result) => (
                Helper::TableBuild,
                Call::Build {
                    storage: BUFFER,
                    failure: allocation(module)?,
                },
            ),
            (TableOp::SetFromItems, _) if sequence::is_sequence(input) && is_table(result) => (
                Helper::TableBuild,
                Call::Build {
                    storage: BUFFER,
                    failure: allocation(module)?,
                },
            ),
            (TableOp::MapEntries | TableOp::SetItems, _) if table => {
                // The canonical span is already the ordered sequence representation.
                return Ok(Some(Operation::Alias));
            }
            (TableOp::MapGet, [Some(key), None]) if table => (
                Helper::TableQuery,
                Call::Query {
                    key,
                    failure: Some(site(
                        module,
                        FailureClass::Precondition,
                        Some("map key is absent"),
                    )?),
                },
            ),
            (TableOp::ContainsKey, [Some(key), None]) if table => {
                (Helper::TableQuery, Call::Query { key, failure: None })
            }
            (TableOp::SerializeSorted, _) if table => (
                Helper::TableSorted,
                Call::Build {
                    storage: Type::TEXT,
                    failure: allocation(module)?,
                },
            ),
            (TableOp::MapInsert, [Some(key), Some(value)]) if table => (
                Helper::TableChange,
                Call::Change {
                    key,
                    update: Update::Insert(Some(value)),
                    failure: allocation(module)?,
                },
            ),
            (TableOp::SetInsert, [Some(key), None]) if table => (
                Helper::TableChange,
                Call::Change {
                    key,
                    update: Update::Insert(None),
                    failure: allocation(module)?,
                },
            ),
            (TableOp::MapRemove | TableOp::SetRemove, [Some(key), None]) if table => (
                Helper::TableChange,
                Call::Change {
                    key,
                    update: Update::Remove,
                    failure: allocation(module)?,
                },
            ),
            (TableOp::StoreOptionalEntry, [Some(key), Some(value)]) if table => (
                Helper::TableChange,
                Call::Change {
                    key,
                    update: Update::Optional(value),
                    failure: allocation(module)?,
                },
            ),
            _ => return Ok(None),
        },
        _ => return Ok(None),
    };
    let callee = sequence::declare(helper, module, contracts)?;
    Ok(Some(Operation::Call {
        callee,
        width,
        mode,
    }))
}
