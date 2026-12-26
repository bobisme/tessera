//! Arrays of rank two to eight. A matrix is a product of its cells in
//! row-major order, stored as a `Seq` of the element, and a word for each
//! extent. Joins, fields, rows and publication treat it as any other product.
//!
//! The cells of a value that exists number as many as its extents say, and the
//! product of `max(extent, 1)` is at most [`LIMIT`], so the offset of a row
//! cannot overflow. The launcher, the literal and `stack` establish both; indexing,
//! joins and moves keep them. They need not hold in the lanes of a case that
//! is not selected, so nothing may rely on them there.
use super::{
    extents,
    layouts::Layouts,
    sequence::{self, Cell, REFUSED},
    *,
};
use crate::{
    FailureClass, array_view, composite::arrays::checked_volume, composite::scalars::TextOp,
    native_ssa::HOLE, native_ssa::rows::Helper as RowsHelper,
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
        Kind::Int(_) | Kind::I64 | Kind::U8 => Kind::INT,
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

/// How one row, or one matrix of a higher rank, is copied (bn-sfh4w).
#[derive(Clone, Copy)]
pub(super) struct Row {
    pub(super) store: Store,
    pub(super) refused: SiteId,
    pub(super) invalid: SiteId,
}

#[derive(Clone)]
pub(super) enum Operation<'a> {
    Length,
    Index {
        offset: usize,
        bounds: SiteId,
        row: Row,
    },
    Literal(Literal<'a>),
    Stack(Stack),
    List(List),
}

/// A `Seq` that holds a copy of each row, or of each array of a lower rank.
#[derive(Clone)]
pub(super) struct List {
    pub(super) row: Row,
    /// The layout of the items.
    pub(super) item: usize,
    /// The extents that the type of an item fixes and the array does not prove.
    pub(super) declared: Option<(Vec<Option<i64>>, SiteId)>,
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

/// A `Seq` whose items are sequences or arrays, as one array. The first pass
/// measures and compares, the second copies. Nothing is allocated before the
/// last comparison.
#[derive(Clone)]
pub(super) struct Stack {
    /// The `Seq`s around the cells or arrays, from the outermost.
    pub(super) levels: Vec<Level>,
    /// How the cells are copied. A vector is the `Seq` itself if both store
    /// their items alike.
    pub(super) store: Option<Store>,
    /// The layout of the innermost items if they are Ints with bounds, which a
    /// `Seq` keeps in rows and an array in words.
    pub(super) bounded: Option<usize>,
    pub(super) refused: SiteId,
    pub(super) invalid: SiteId,
}

/// One `Seq` of a stack. Its array has one more extent than its items.
#[derive(Clone)]
pub(super) struct Level {
    /// The layout of the items, or `None` if they are cells.
    pub(super) row: Option<usize>,
    /// Reports the number and the shape of an item, then the first's. `None`
    /// if the type proves that all items have the shape in `empty`.
    pub(super) ragged: Option<SiteId>,
    /// The extents of the items of an empty level, which come from the type.
    pub(super) empty: Vec<i64>,
    /// Reports an empty level if the type does not give those extents.
    pub(super) unknown: Option<SiteId>,
    pub(super) declared: Option<(Vec<Option<i64>>, SiteId)>,
    pub(super) limit: Limit,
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

/// The message about a shape of this rank that differs from the first.
fn ragged_message(rank: usize) -> String {
    let shape = holes(rank);
    format!("element {HOLE} has shape {shape}; expected {shape}")
}

/// The declared extents as words, if each of them is one.
fn declared_words(extents: &[Option<usize>]) -> Option<Vec<Option<i64>>> {
    let word = |extent: &Option<usize>| extent.map(i64::try_from).transpose().ok();
    extents.iter().map(word).collect()
}

fn declared_message(extents: &[Option<i64>]) -> String {
    let fixed = |extent: &Option<i64>| extent.map(extents::Extent::Fixed);
    extents::shape_message(&extents.iter().map(fixed).collect::<Vec<_>>())
}

fn limit_message() -> String {
    array_view::ViewError::ElementLimit(0).to_string()
}

/// Why a step that reads a matrix has no lowering yet, and the function over
/// arrays that does the same, if there is one. Such a function is compiled as an
/// array program. It takes only arrays, and `_` for a length does not make one.
pub(super) fn refusal(plan: &Plan, step: &Step) -> Option<String> {
    let array = |slot: usize| {
        let (cell, shape) = parts(&plan.slots[slot])?;
        let names = ["a", "b", "c", "d", "e", "f", "g", "h"];
        let names = names.get(..shape.len())?;
        let ty = match names {
            [a, b] => format!("Matrix {cell} {a} {b}"),
            names => format!("Array {cell} [{}]", names.join(", ")),
        };
        let numeric = matches!(cell, Kind::Int(None) | Kind::Real | Kind::F32);
        Some((cell, numeric.then_some(ty)))
    };
    let (what, way) = match &step.op {
        ScalarOp::Text(TextOp::Reduce(op), _) => {
            let (cell, ty) = array(step.src)?;
            match op {
                Binary::Mul => ("multiply the items of a matrix", None),
                _ => (
                    "add up the items of a matrix here",
                    ty.map(|ty| format!("f(m) : {ty} → {cell} ← sum(m)")),
                ),
            }
        }
        &ScalarOp::Elementwise(op, rhs) => {
            let (cell, ty) = array(step.src).or_else(|| array(rhs))?;
            // Whole numbers have no division in an array program.
            let ty = ty.filter(|_| op != Binary::Div || !cell.whole());
            (
                "do arithmetic on a matrix here",
                ty.map(|ty| format!("f(m) : {ty} → {ty} ← m + m")),
            )
        }
        _ => return None,
    };
    let way = way.map_or_else(String::new, |example| {
        format!("; a function that takes only arrays can, with a name for each length: {example}")
    });
    Some(format!("native builds cannot {what} yet{way} (bn-1xv0o)"))
}

/// Whether this step reads a matrix as a `Seq` whose items are stored as its
/// rows are.
pub(super) fn lists_rows(plan: &Plan, step: &Step, index: usize, layouts: &Layouts<'_>) -> bool {
    let input = &plan.slots[step.src];
    let (ScalarOp::ToSeq, Some((cell, shape)), Kind::Seq(item)) =
        (&step.op, parts(input), &plan.slots[index + 1])
    else {
        return false;
    };
    let row = Kind::Dense(cell.clone().into(), shape[1..].into());
    let same = match (layouts.shape(&row), layouts.shape(item)) {
        (Ok(row), Ok(item)) => row == item,
        _ => false,
    };
    same && matches!(layouts.cell(&plan.slots[index + 1]), Some(Cell::Row(_)))
}

/// How a loop over this array gets its items, unless it is a vector.
pub(super) fn row(
    input: &Kind,
    step: &Step,
    origin: &Origin,
    layouts: &Layouts<'_>,
    module: &mut Module,
    contracts: &mut Contracts,
) -> Result<Option<Row>, ExecutionFailure> {
    let Some((cell, _)) = parts(input) else {
        return Ok(None);
    };
    let Some(store) = store(cell, layouts, module, contracts)? else {
        return Ok(None);
    };
    let mut site =
        |class, message| sequence::site(module, origin, class, step.op.name(), Some(message));
    Ok(Some(Row {
        store,
        refused: site(FailureClass::HostAbort, REFUSED)?,
        invalid: site(FailureClass::Diagnostic, sequence::INVALID_CURSOR)?,
    }))
}

/// How cells of this kind are stored, if they can be.
fn store(
    cell: &Kind,
    layouts: &Layouts<'_>,
    module: &mut Module,
    contracts: &mut Contracts,
) -> Result<Option<Store>, ExecutionFailure> {
    Ok(match layouts.cell(&cells(cell)) {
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
        store(cell, layouts, module, contracts)
    };
    match &step.op {
        ScalarOp::Text(TextOp::Length, _) if is_matrix(input) => Ok(Some(Operation::Length)),
        ScalarOp::Text(TextOp::Index, [Some(offset), None]) if is_matrix(input) => {
            let bounds = site(module, FailureClass::Bounds, None)?;
            let row = row(input, step, origin, layouts, module, contracts)?;
            Ok(row.map(|row| Operation::Index {
                offset: *offset,
                bounds,
                row,
            }))
        }
        ScalarOp::ToSeq if lists_rows(plan, step, index, layouts) => {
            let row = row(input, step, origin, layouts, module, contracts)?;
            let (Some(row), Some(Cell::Row(item)), Kind::Seq(kind), Some((_, known))) =
                (row, layouts.cell(result), result, parts(input))
            else {
                return Ok(None);
            };
            let declared = match &**kind {
                Kind::Dense(_, extents) => {
                    let mut axes = extents.iter().zip(&known[1..]);
                    let proved = axes.all(|(fixed, known)| fixed.is_none() || fixed == known);
                    match declared_words(extents) {
                        _ if proved => None,
                        None => return Ok(None),
                        Some(extents) => {
                            let message = declared_message(&extents);
                            Some((extents, site(module, class, Some(&message))?))
                        }
                    }
                }
                _ => None,
            };
            Ok(Some(Operation::List(List {
                row,
                item,
                declared,
            })))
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
                Some(site(module, class, Some(&ragged_message(inner)))?)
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
                let Some(extents) = declared_words(declared) else {
                    return Ok(None);
                };
                let site = site(module, class, Some(&declared_message(&extents)))?;
                Some((extents, site))
            };
            let known = match first {
                Some(first) => first,
                None => Some(empty.clone()),
            };
            let known = known.map(|inner| {
                let shape: Vec<_> = [rows.len()].into_iter().chain(inner).collect();
                checked_volume(&shape)
            });
            let limit = match known {
                Some(Ok(_)) => None,
                Some(Err(message)) => Some(Limit::Exceeded(site(module, class, Some(&message))?)),
                None => {
                    let site = site(module, class, Some(&limit_message()))?;
                    Some(Limit::Compared(site))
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
        ScalarOp::Text(TextOp::Stack, _) if let Kind::Dense(cell, shape) = result => {
            let mut leaf = input;
            while let Kind::Seq(item) = leaf
                && matches!(**item, Kind::Seq(_))
            {
                leaf = item;
            }
            let bounded = match (leaf, layouts.cell(leaf)) {
                (Kind::Seq(item), Some(Cell::Row(row))) if item.whole() => Some(row),
                _ => None,
            };
            let store = match shape.len() {
                1 if bounded.is_none() => None,
                _ => match store(cell, module, contracts)? {
                    Some(store) => Some(store),
                    None => return Ok(None),
                },
            };
            let mut levels = Vec::new();
            let mut seq = input;
            while let Kind::Seq(item) = seq {
                let declared = &shape[levels.len()..];
                let row = match (declared.len(), layouts.cell(seq)) {
                    (1, Some(_)) => None,
                    (_, Some(Cell::Row(row))) => Some(row),
                    _ => return Ok(None),
                };
                // The type of the result repeats what the type of an array
                // proves, and can add to it.
                let proved: &[_] = match &**item {
                    Kind::Dense(_, dims) => dims,
                    _ => &[],
                };
                let Some(words) = declared_words(declared) else {
                    return Ok(None);
                };
                let fixed = !proved.is_empty() && !proved.contains(&None);
                let ragged = (row.is_some() && !fixed)
                    .then(|| site(module, class, Some(&ragged_message(declared.len() - 1))))
                    .transpose()?;
                let known: Option<Vec<_>> = declared[1..].iter().copied().collect();
                let unknown = match known {
                    Some(_) => None,
                    None => {
                        let message = "empty collection needs a known element shape";
                        Some(site(module, class, Some(message))?)
                    }
                };
                // An empty array has the extents that its type declares.
                let message = match known.map(|inner| checked_volume(&[&[0], &*inner].concat())) {
                    Some(Err(message)) => Err(message),
                    _ => Ok(limit_message()),
                };
                let limit = match message {
                    Ok(message) => Limit::Compared(site(module, class, Some(&message))?),
                    Err(message) => Limit::Exceeded(site(module, class, Some(&message))?),
                };
                // A `Seq` inside has compared all but the first extent.
                let compares = match proved {
                    [] => declared[0].is_some(),
                    proved => declared[0].is_some() || declared[1..] != *proved,
                };
                let declared = if compares {
                    Some((
                        words.clone(),
                        site(module, class, Some(&declared_message(&words)))?,
                    ))
                } else {
                    None
                };
                levels.push(Level {
                    row,
                    ragged,
                    empty: words[1..]
                        .iter()
                        .map(|extent| extent.unwrap_or(0))
                        .collect(),
                    unknown,
                    declared,
                    limit,
                });
                seq = item;
            }
            Ok(Some(Operation::Stack(Stack {
                levels,
                store,
                bounded,
                refused: refused(module)?,
                invalid: invalid(module)?,
            })))
        }
        _ => Ok(None),
    }
}
