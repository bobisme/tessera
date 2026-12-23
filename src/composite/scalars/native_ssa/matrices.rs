//! Arrays of rank two to eight. A matrix is a product of its cells in
//! row-major order, stored as a `Seq` of the element, and a word for each
//! extent. Joins, fields, rows and publication treat it as any other product.
//!
//! The cells of a value that exists number as many as its extents say, and the
//! product of `max(extent, 1)` is at most [`LIMIT`], so the offset of a row
//! cannot overflow. The launcher and the literal establish both; indexing,
//! joins and moves keep them. They need not hold in the lanes of a case that
//! is not selected, so nothing may rely on them there.
use super::{
    super::Interpolation,
    extents,
    layouts::Layouts,
    sequence::{self, Cell, REFUSED},
    *,
};
use crate::{
    FailureClass, array_view, composite::scalars::TextOp, native_ssa::HOLE,
    native_ssa::rows::Helper as RowsHelper,
};

pub(super) const LIMIT: i64 = array_view::LIMIT as i64;

/// The element type and the extents of an array of rank two or more.
pub(super) fn parts(kind: &Kind) -> Option<(&Kind, &[Option<usize>])> {
    match kind {
        Kind::Dense(cell, shape) if shape.len() > 1 => Some((cell, shape)),
        _ => None,
    }
}

pub(super) fn is_matrix(kind: &Kind) -> bool {
    parts(kind).is_some()
}

/// The sequence that stores the cells. The bounds of an Int take no space.
pub(super) fn cells(cell: &Kind) -> Kind {
    Kind::seq(match cell {
        Kind::Int(_) => Kind::INT,
        cell => cell.clone(),
    })
}

/// How the cells of a result are made.
#[derive(Clone, Copy)]
pub(super) enum Store {
    /// The allocator of a word span.
    Words(FunctionId),
    Rows {
        item: usize,
        /// Copies a range of rows.
        slice: FunctionId,
    },
}

#[derive(Clone)]
pub(super) enum Operation<'a> {
    Length,
    /// A copy of one row, or of one matrix of a higher rank (bn-sfh4w).
    Index {
        offset: usize,
        bounds: SiteId,
        store: Store,
        refused: SiteId,
        invalid: SiteId,
    },
    Literal(Literal<'a>),
}

#[derive(Clone)]
pub(super) struct Literal<'a> {
    pub(super) items: &'a [usize],
    /// The items whose type does not prove the shape of the first.
    pub(super) compared: Vec<usize>,
    /// Reports the number and the shape of such an item, then the first's.
    pub(super) ragged: Option<SiteId>,
    /// The declared extents, if the first item does not prove them.
    pub(super) declared: Option<(Vec<Option<i64>>, SiteId)>,
    /// The extents of an empty literal, which come from its type.
    pub(super) empty: Vec<i64>,
    pub(super) limit: Option<Limit>,
    pub(super) store: Store,
    pub(super) refused: SiteId,
    pub(super) invalid: SiteId,
}

/// What is left of the element limit.
#[derive(Clone, Copy)]
pub(super) enum Limit {
    Exceeded(SiteId),
    /// The extents of the items decide.
    Compared(SiteId),
}

/// The message about a shape of this rank, with a hole for each lane.
pub(super) fn holes(rank: usize) -> String {
    format!("[{}]", vec![HOLE.to_string(); rank].join(", "))
}

/// Why a step that reads a matrix has no lowering yet.
pub(super) fn refusal(plan: &Plan, step: &Step) -> Option<&'static str> {
    let is = |slot: usize| is_matrix(&plan.slots[slot]);
    match &step.op {
        ScalarOp::Repeat(_) | ScalarOp::TryFold { .. } if is(step.src) => Some(
            "native builds cannot loop over the rows of a matrix yet; loop over the row numbers and index the matrix (bn-f1mlw)",
        ),
        ScalarOp::Text(TextOp::Reduce(_), _) if is(step.src) => {
            Some("native builds cannot add or multiply the items of a matrix yet (bn-1xv0o)")
        }
        &ScalarOp::Elementwise(_, rhs) if is(step.src) || is(rhs) => {
            Some("native builds have no arithmetic on matrices yet (bn-1xv0o)")
        }
        ScalarOp::Interpolate(parts)
            if parts
                .iter()
                .any(|part| matches!(part, Interpolation::Value(slot) if is(*slot))) =>
        {
            Some("native builds cannot format a matrix yet (bn-2fcf)")
        }
        _ => None,
    }
}

pub(super) fn operation<'a>(
    plan: &'a Plan,
    step: &'a Step,
    index: usize,
    origin: &Origin,
    layouts: &Layouts<'_>,
    module: &mut Module,
    contracts: &mut Contracts,
) -> Result<Option<Operation<'a>>, ExecutionFailure> {
    let input = &plan.slots[step.src];
    let result = &plan.slots[index + 1];
    let class = step.op.failure_class();
    let site = |module: &mut Module, class, message: Option<&str>| {
        sequence::site(module, origin, class, step.op.name(), message)
    };
    let refused = |module: &mut Module| site(module, FailureClass::HostAbort, Some(REFUSED));
    let invalid = |module: &mut Module| {
        let message = Some(sequence::INVALID_CURSOR);
        site(module, FailureClass::Diagnostic, message)
    };
    let store = |cell: &Kind, module: &mut Module, contracts: &mut Contracts| {
        Ok::<_, ExecutionFailure>(match layouts.cell(&cells(cell)) {
            Some(Cell::Row(item)) => Some(Store::Rows {
                item,
                slice: rows::declare(RowsHelper::Slice, module, contracts)?,
            }),
            Some(_) => {
                let allocate = sequence::Helper::Allocate;
                Some(Store::Words(sequence::declare(
                    allocate, module, contracts,
                )?))
            }
            None => None,
        })
    };
    match &step.op {
        ScalarOp::Text(TextOp::Length, _) if is_matrix(input) => Ok(Some(Operation::Length)),
        ScalarOp::Text(TextOp::Index, [Some(offset), None])
            if let Some((cell, _)) = parts(input) =>
        {
            let Some(store) = store(cell, module, contracts)? else {
                return Ok(None);
            };
            Ok(Some(Operation::Index {
                offset: *offset,
                bounds: site(module, FailureClass::Bounds, None)?,
                store,
                refused: refused(module)?,
                invalid: invalid(module)?,
            }))
        }
        ScalarOp::Collection(items) if let Some((cell, declared)) = parts(result) => {
            let rows: Option<Vec<_>> = items
                .iter()
                .map(|&item| match &plan.slots[item] {
                    Kind::Dense(_, shape) if shape.len() + 1 == declared.len() => {
                        Some(shape.as_ref())
                    }
                    _ => None,
                })
                .collect();
            let (Some(rows), Some(store)) = (rows, store(cell, module, contracts)?) else {
                return Ok(None);
            };
            let inner = declared.len() - 1;
            let fixed = |shape: &[Option<usize>]| shape.iter().copied().collect::<Option<Vec<_>>>();
            let first = rows.first().map(|first| fixed(first));
            let compared: Vec<_> = (1..rows.len())
                .filter(|&at| rows[at] != rows[0] || fixed(rows[at]).is_none())
                .collect();
            let ragged = if compared.is_empty() {
                None
            } else {
                let shape = holes(inner);
                let message = format!("element {HOLE} has shape {shape}; expected {shape}");
                Some(site(module, class, Some(&message))?)
            };
            let empty = match rows.first() {
                Some(_) => Some(vec![]),
                None => fixed(&declared[1..]),
            };
            let Some(empty) = empty else {
                return Ok(None);
            };
            // The parser counted the items.
            let proved = rows.first().is_none_or(|first| {
                let mut axes = declared[1..].iter().zip(first.iter());
                axes.all(|(declared, known)| declared.is_none() || declared == known)
            }) && declared[0].is_none_or(|count| count == rows.len());
            let declared = if proved {
                None
            } else {
                let Some(extents) = declared
                    .iter()
                    .map(|extent| extent.map(i64::try_from).transpose().ok())
                    .collect::<Option<Vec<_>>>()
                else {
                    return Ok(None);
                };
                let message = extents::shape_message(
                    &extents
                        .iter()
                        .map(|extent| extent.map(extents::Extent::Fixed))
                        .collect::<Vec<_>>(),
                );
                let site = site(module, class, Some(&message))?;
                Some((extents, site))
            };
            let known = match first {
                Some(first) => first,
                None => Some(empty.clone()),
            };
            let known = known.map(|inner| {
                let shape: Vec<_> = [rows.len()].into_iter().chain(inner).collect();
                array_view::element_count(&shape).is_ok()
            });
            let limit = match known {
                Some(true) => None,
                known => {
                    let message = array_view::ViewError::ElementLimit(0).to_string();
                    let site = site(module, class, Some(&message))?;
                    Some(match known {
                        None => Limit::Compared(site),
                        Some(_) => Limit::Exceeded(site),
                    })
                }
            };
            Ok(Some(Operation::Literal(Literal {
                items,
                compared,
                ragged,
                declared,
                // An extent beyond i64 exceeds the element limit.
                empty: empty.iter().map(|&extent| extent as i64).collect(),
                limit,
                store,
                refused: refused(module)?,
                invalid: invalid(module)?,
            })))
        }
        _ => Ok(None),
    }
}
