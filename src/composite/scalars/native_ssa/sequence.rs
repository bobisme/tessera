//! Admit only flat i64 spans and lexical callbacks. A span holds Int items,
//! interleaved (Int, Int) items or a private Seq Bool mask of 0/1 words.
use super::super::sums::{MUST, Sum};
use super::{extents::SHAPE, layouts::Layouts, readers::Readers, *};
use crate::FailureClass;
use crate::composite::scalars::{
    TextOp, flow, patterns::Projection, repetition::Repetition, value_ops,
};
use crate::native_ssa::{BlockId, Op, ValueId, Verified, builder::Builder};
use std::collections::BTreeMap;

#[cfg(all(test, target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
pub(super) mod tests;

pub(super) use crate::native_ssa::sequence::{BUFFER, Helper, OWNED};

pub(super) fn is_sequence(kind: &Kind) -> bool {
    matches!(kind, Kind::Seq(item) if item.unbounded())
}

/// Rank-one Int arrays share the Seq Int storage; the span carries the extent.
pub(super) fn is_flat(kind: &Kind) -> bool {
    is_sequence(kind)
        || matches!(kind, Kind::Dense(cell, shape) if cell.whole() && shape.len() == 1)
}

/// A rank-one Int array of any extent. Its span carries the length.
pub(super) fn is_vector(kind: &Kind) -> bool {
    matches!(kind, Kind::Dense(cell, shape) if cell.unbounded() && shape.len() == 1)
}

/// A Bool per word, zero or one. It never crosses the entry boundary.
pub(super) fn is_mask(kind: &Kind) -> bool {
    matches!(kind, Kind::Seq(item) if **item == Kind::Bool)
        || matches!(kind, Kind::Dense(cell, shape) if **cell == Kind::Bool && shape.len() == 1)
}

pub(super) fn is_span(kind: &Kind, tables: bool) -> bool {
    is_flat(kind) || is_mask(kind) || tables && tables::is_pairs(kind)
}

pub(super) fn holds_mask(kind: &Kind) -> bool {
    is_mask(kind)
        || matrices::parts(kind).is_some_and(|(cell, _)| *cell == Kind::Bool)
        || parts(kind).into_iter().any(holds_mask)
}

/// Whether a value contains any collection span, directly or in a product
/// or alternative.
fn holds_span(kind: &Kind) -> bool {
    is_span(kind, true)
        || is_nested(kind)
        || matrices::is_matrix(kind)
        || parts(kind).into_iter().any(holds_span)
}

pub(super) fn holds_pairs(kind: &Kind) -> bool {
    tables::is_pairs(kind) || parts(kind).into_iter().any(holds_pairs)
}

/// The fields of a by-value product, Option or Result.
pub(super) fn parts(kind: &Kind) -> Vec<&Kind> {
    match kind {
        Kind::Tuple(items) => items.iter().collect(),
        Kind::Record(fields) => fields.iter().map(|(_, kind)| kind).collect(),
        Kind::Option(item) => vec![item],
        Kind::Result(ok, error) => vec![ok, error],
        _ => vec![],
    }
}

/// How one logical item is stored in an i64 span.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Cell {
    Int,
    Bool,
    Pair,
    /// A row of `buffer<rows>` with this layout, reached only through runtime
    /// helpers.
    Row(usize),
}

impl Cell {
    /// Whether items lie in an i64 span.
    pub(super) fn is_words(self) -> bool {
        !matches!(self, Self::Row(_))
    }

    /// Whether a callback result of this kind fills a word cell. `Layouts`
    /// decides for rows.
    pub(super) fn accepts(self, kind: &Kind) -> bool {
        match self {
            Self::Int => kind.whole(),
            Self::Bool => *kind == Kind::Bool,
            Self::Row(_) => false,
            Self::Pair => {
                matches!(kind, Kind::Tuple(items) if items.len() == 2 && items.iter().all(Kind::whole))
            }
        }
    }
}

pub(super) const REFUSED: &str = "host allocator refused native collection storage";
pub(super) const INVALID_CURSOR: &str = "invalid native Seq Int cursor";

pub(super) const NESTED: &str = "nested Seq Int values are admitted only as the operand of concatSeq; shared element owners are not modeled";

/// A `Seq (Seq Int)` value admitted only as an operand of `concatSeq`.
pub(super) fn is_nested(kind: &Kind) -> bool {
    match kind {
        Kind::Seq(item) => is_sequence(item),
        Kind::Dense(cell, shape) => is_sequence(cell) && matches!(**shape, [Some(_)]),
        _ => false,
    }
}

#[derive(Clone, Copy)]
pub(super) enum Operation<'a> {
    Length,
    /// `truth` marks Bool items, which are stored as words.
    Index {
        offset: usize,
        truth: bool,
        failure: SiteId,
    },
    Loop(Loop<'a>),
    CallbackInput,
    Literal {
        items: &'a [usize],
        allocation: (FunctionId, SiteId),
        invalid_cursor: SiteId,
    },
    Slice {
        cell: Cell,
        range: [usize; 2],
        bounds: SiteId,
        allocation: (FunctionId, SiteId),
        invalid_cursor: SiteId,
    },
    Filter {
        cell: Cell,
        mask: usize,
        mismatch: SiteId,
        allocation: (FunctionId, SiteId),
        invalid_cursor: SiteId,
    },
    /// A nested value stored as its concatenation. It is built where the
    /// source builds the parts, so their failures keep their order.
    Flatten(Flatten<'a>),
    /// `concatSeq` or an ascription of a flattened value.
    Alias,
}

impl Operation<'_> {
    pub(super) fn fills_span(self) -> bool {
        match self {
            Self::Loop(spec) => spec.output.is_some(),
            Self::Literal { .. } => true,
            _ => matches!(
                self,
                Self::Slice { .. } | Self::Filter { .. } | Self::Flatten(_)
            ),
        }
    }

    pub(super) fn reads_span(self) -> bool {
        matches!(
            self,
            Self::Index { .. }
                | Self::Loop(_)
                | Self::Slice { .. }
                | Self::Filter { .. }
                | Self::Flatten(_)
        )
    }
}

#[derive(Clone, Copy)]
pub(super) enum Producer<'a> {
    Items(&'a [usize]),
    /// Each callback selects a borrowed sequence and allocates nothing.
    Map(Map<'a>),
    /// Each callback yields `extent` Ints, stored directly in the result.
    Parts(Map<'a>, usize),
}

#[derive(Clone, Copy)]
pub(super) struct Map<'a> {
    pub(super) source: usize,
    pub(super) cell: Cell,
    pub(super) item: usize,
    pub(super) body: &'a Block,
}

#[derive(Clone, Copy)]
pub(super) struct Flatten<'a> {
    pub(super) producer: Producer<'a>,
    pub(super) allocation: (FunctionId, SiteId),
    pub(super) invalid_cursor: SiteId,
}

/// One ordered pass over a flat source. `output` is present when the loop
/// emits one cell per item: the map result or each scanned state.
#[derive(Clone, Copy)]
pub(super) struct Loop<'a> {
    pub(super) cell: Cell,
    pub(super) item: usize,
    pub(super) state: Option<(usize, usize)>,
    pub(super) body: &'a Block,
    pub(super) output: Option<(Cell, FunctionId, SiteId)>,
    pub(super) invalid_cursor: SiteId,
}

pub(super) fn declare(
    helper: Helper,
    module: &mut Module,
    contracts: &mut Contracts,
) -> Result<FunctionId, ExecutionFailure> {
    helper
        .declare(module, contracts)
        .map_err(|why| ExecutionFailure::new(FailureClass::Diagnostic, "native SSA sequence", why))
}

fn refuse(step: &Step, origin: &Origin, reason: &str) -> ExecutionFailure {
    let mut failure = unsupported(step.op.name(), reason);
    failure.declaration = origin.operation.clone().map(Box::new);
    failure.call = origin.inlined_at.first().cloned().map(Box::new);
    failure
}

/// The flattened form of a nested Int sequence, which copies every part.
pub(super) fn flatten<'a>(
    plan: &'a Plan,
    step: &'a Step,
    origin: &Origin,
    layouts: &Layouts<'_>,
    module: &mut Module,
    contracts: &mut Contracts,
) -> Result<Option<Flatten<'a>>, ExecutionFailure> {
    let Some(producer) = producer(plan, step, layouts) else {
        return Ok(None);
    };
    Ok(Some(Flatten {
        producer,
        allocation: allocation(step, origin, module, contracts)?,
        invalid_cursor: invalid_cursor(step, origin, module)?,
    }))
}

pub(super) fn allocation(
    step: &Step,
    origin: &Origin,
    module: &mut Module,
    contracts: &mut Contracts,
) -> Result<(FunctionId, SiteId), ExecutionFailure> {
    Ok((
        declare(Helper::Allocate, module, contracts)?,
        site(
            module,
            origin,
            FailureClass::HostAbort,
            step.op.name(),
            Some("host allocator refused native Seq Int storage"),
        )?,
    ))
}

/// What allocates the items of a new sequence.
pub(super) fn storage(
    cell: Cell,
    step: &Step,
    origin: &Origin,
    layouts: &Layouts<'_>,
    module: &mut Module,
    contracts: &mut Contracts,
) -> Result<(FunctionId, SiteId), ExecutionFailure> {
    let Cell::Row(item) = cell else {
        return allocation(step, origin, module, contracts);
    };
    let helper = if layouts.small(item) {
        rows::Helper::Allocate
    } else {
        rows::Helper::Make
    };
    let allocate = rows::declare(helper, module, contracts)?;
    let class = FailureClass::HostAbort;
    let site = site(module, origin, class, step.op.name(), Some(REFUSED))?;
    Ok((allocate, site))
}

pub(super) fn invalid_cursor(
    step: &Step,
    origin: &Origin,
    module: &mut Module,
) -> Result<SiteId, ExecutionFailure> {
    site(
        module,
        origin,
        FailureClass::Diagnostic,
        step.op.name(),
        Some(INVALID_CURSOR),
    )
}

/// Slots read by a callback body but defined before it, including the body
/// result itself when the callback returns an outer value unchanged.
fn captured<'a>(plan: &'a Plan, body: &'a Block) -> impl Iterator<Item = usize> + 'a {
    let outer = move |slot: &usize| *slot <= body.steps.start;
    std::iter::once(body.result)
        .chain(plan.steps[body.steps.clone()].iter().flat_map(
            move |nested| -> Box<dyn Iterator<Item = usize> + 'a> {
                match nested.op {
                    ScalarOp::MapItem | ScalarOp::LoopInput { .. } => Box::new(std::iter::empty()),
                    ScalarOp::Boundary(_) => {
                        Box::new(nested.op.nested().iter().map(|arm| arm.result))
                    }
                    _ => Box::new(flow::operands(nested)),
                }
            },
        ))
        .filter(outer)
}

/// Callbacks may read outer primitive scalars and flat Int sequences. The
/// loop keeps such loans and owners live; nothing else crosses the boundary.
fn admitted_capture(plan: &Plan, slot: usize) -> bool {
    let kind = &plan.slots[slot];
    super::plain_type(kind).is_some() || is_flat(kind)
}

fn arguments_inside(plan: &Plan, body: &Block) -> bool {
    plan.steps[body.steps.clone()]
        .iter()
        .any(|nested| matches!(nested.op, ScalarOp::Argument(_)))
}

/// The narrow loops do not read entry arguments inside their body.
pub(super) fn arguments_inside_step(plan: &Plan, step: &Step) -> bool {
    step.op
        .nested()
        .iter()
        .any(|body| arguments_inside(plan, body))
}

fn spans_inside(plan: &Plan, steps: std::ops::Range<usize>) -> bool {
    plan.slots[steps.start + 1..=steps.end]
        .iter()
        .any(holds_span)
}

pub(super) fn operation<'a>(
    plan: &'a Plan,
    step: &'a Step,
    index: usize,
    origin: &Origin,
    with_rows: bool,
    layouts: &Layouts<'_>,
    module: &mut Module,
    contracts: &mut Contracts,
) -> Result<Option<Operation<'a>>, ExecutionFailure> {
    if matches!(
        step.op,
        ScalarOp::MapItem
            | ScalarOp::LoopInput { .. }
            | ScalarOp::MapErrInput
            | ScalarOp::FoldItem
            | ScalarOp::FoldState
    ) {
        return Ok(Some(Operation::CallbackInput));
    }
    let result = &plan.slots[index + 1];
    match &step.op {
        ScalarOp::Collection(items) if is_flat(result) => {
            if items.iter().any(|&item| !plan.slots[item].whole()) {
                return Err(refuse(
                    step,
                    origin,
                    "native Seq Int literals require Int items",
                ));
            }
            return Ok(Some(Operation::Literal {
                items,
                allocation: allocation(step, origin, module, contracts)?,
                invalid_cursor: invalid_cursor(step, origin, module)?,
            }));
        }
        ScalarOp::Ascribe(..)
            if is_nested(result)
                && is_nested(&plan.slots[step.src])
                && result.accepts(&plan.slots[step.src])
                && flattened(plan, &layouts.readers, index) =>
        {
            return Ok(Some(Operation::Alias));
        }
        ScalarOp::Text(TextOp::ConcatSeq, _)
            if is_sequence(result)
                && is_nested(&plan.slots[step.src])
                && (!layouts.values()
                    || step
                        .src
                        .checked_sub(1)
                        .is_some_and(|at| flattens(plan, at, layouts))) =>
        {
            return Ok(Some(Operation::Alias));
        }
        ScalarOp::Collection(_) | ScalarOp::Map { .. }
            if is_nested(result) && (!layouts.values() || flattens(plan, index, layouts)) =>
        {
            let producer = producer(plan, step, layouts)
                .filter(|_| flattened(plan, &layouts.readers, index))
                .ok_or_else(|| refuse(step, origin, NESTED))?;
            return Ok(Some(Operation::Flatten(Flatten {
                producer,
                allocation: allocation(step, origin, module, contracts)?,
                invalid_cursor: invalid_cursor(step, origin, module)?,
            })));
        }
        ScalarOp::Text(TextOp::Slice, [Some(start), Some(end)])
            if let Some(cell) = words(result, &plan.slots[step.src], layouts) =>
        {
            return Ok(Some(Operation::Slice {
                cell,
                range: [*start, *end],
                bounds: site(module, origin, FailureClass::Bounds, step.op.name(), None)?,
                allocation: allocation(step, origin, module, contracts)?,
                invalid_cursor: invalid_cursor(step, origin, module)?,
            }));
        }
        ScalarOp::Text(TextOp::Filter, [Some(mask), None])
            if is_mask(&plan.slots[*mask])
                && let Some(cell) = words(result, &plan.slots[step.src], layouts) =>
        {
            return Ok(Some(Operation::Filter {
                cell,
                mask: *mask,
                mismatch: site(
                    module,
                    origin,
                    step.op.failure_class(),
                    step.op.name(),
                    None,
                )?,
                allocation: allocation(step, origin, module, contracts)?,
                invalid_cursor: invalid_cursor(step, origin, module)?,
            }));
        }
        _ => {}
    }
    let Some(cell) = layouts.cell(&plan.slots[step.src]) else {
        return Ok(None);
    };
    let output = layouts.cell(result);
    if with_rows && regroups_items(plan, step, result, [Some(cell), output], layouts) {
        return Ok(Some(Operation::Alias));
    }
    let (item, state, body, output) = match &step.op {
        ScalarOp::Text(TextOp::Length, _) if cell != Cell::Pair => {
            return Ok(Some(Operation::Length));
        }
        ScalarOp::Text(TextOp::Index, [Some(offset), None])
            if matches!(cell, Cell::Int | Cell::Bool) =>
        {
            let failure = site(module, origin, FailureClass::Bounds, step.op.name(), None)?;
            return Ok(Some(Operation::Index {
                offset: *offset,
                truth: cell == Cell::Bool,
                failure,
            }));
        }
        ScalarOp::Map {
            item,
            body,
            parallel: false,
        } if output.is_some() && matches!(result, Kind::Seq(_)) => (*item, None, body, output),
        ScalarOp::Repeat(repeat)
            if matches!(repeat.kind, Repetition::Fold | Repetition::Scan)
                && repeat.offsets.is_none() =>
        {
            let seed = repeat.seed.expect("typed fold seed");
            let state = repeat.state.expect("typed fold state");
            let item = repeat.item.expect("typed fold item");
            let emits = repeat.kind == Repetition::Scan;
            if emits && !matches!(output, Some(Cell::Int | Cell::Row(_))) {
                return Ok(None);
            }
            (
                item,
                Some((state, seed)),
                &repeat.body,
                output.filter(|_| emits),
            )
        }
        _ => return Ok(None),
    };
    // Row loops carry every owner and end each iteration's temporaries, so
    // the storage verifier alone decides which captures and bodies are sound.
    let captures_outer = arguments_inside(plan, body)
        || !with_rows && captured(plan, body).any(|slot| !admitted_capture(plan, slot));
    let returned = &plan.slots[body.result];
    let text_state = state.is_some_and(|(state, seed)| {
        with_rows
            && matches!(plan.slots[state], Kind::String | Kind::Rune)
            && plan.slots[seed] == plan.slots[state]
            && *returned == plan.slots[state]
    });
    let scalar_body = (text_state && output.is_none()
        || if output.is_some() {
            layouts.fills(result, returned)
        } else {
            returned.whole()
        })
        && state.is_none_or(|(state, seed)| {
            text_state || plan.slots[seed].whole() && plan.slots[state].unbounded()
        })
        && (with_rows || !spans_inside(plan, body.steps.clone()));
    if captures_outer || !scalar_body {
        let reason = if captures_outer {
            "native Seq Int callbacks may capture only primitive scalars and Seq Int values"
        } else if with_rows {
            "native collection callbacks must return Int, Bool, Rune, String or pairs of Int, Rune and String, and fold state must be unrefined Int, Rune or String"
        } else {
            "native Seq Int callbacks must return Int, Bool or (Int, Int) items without inner collections, and fold state must be unrefined Int"
        };
        return Err(refuse(step, origin, reason));
    }
    let output = output
        .map(|cell| {
            let (allocate, refused) = storage(cell, step, origin, layouts, module, contracts)?;
            Ok::<_, ExecutionFailure>((cell, allocate, refused))
        })
        .transpose()?;
    Ok(Some(Operation::Loop(Loop {
        cell,
        item,
        state,
        body,
        output,
        invalid_cursor: invalid_cursor(step, origin, module)?,
    })))
}

/// Whether a map only gives the fields of each item other names, as in
/// `map(row ↦ (row.name, row.value), rows)`. If both rows have the same lanes,
/// the result is the source.
fn regroups_items(
    plan: &Plan,
    step: &Step,
    result: &Kind,
    cells: [Option<Cell>; 2],
    layouts: &Layouts<'_>,
) -> bool {
    let (
        ScalarOp::Map {
            item,
            body,
            parallel: false,
        },
        [Some(Cell::Row(from)), Some(Cell::Row(to))],
        [Kind::Seq(_), Kind::Seq(_)],
    ) = (&step.op, cells, [&plan.slots[step.src], result])
    else {
        return false;
    };
    let lanes = |id| {
        let mut lanes = Vec::new();
        let shape = layouts.row_shape(id)?;
        shape.lanes(&mut |ty, lane| lanes.push((ty, lane)));
        Some(lanes)
    };
    let (Some(old), Some(new)) = (lanes(from), lanes(to)) else {
        return false;
    };
    // The lanes of the item in each slot of the callback.
    let mut slots = BTreeMap::from([(*item, (0..old.len()).collect::<Vec<_>>())]);
    for index in body.steps.clone() {
        let step = &plan.steps[index];
        let found = match &step.op {
            ScalarOp::MapItem if index + 1 == *item => continue,
            ScalarOp::Field(key) | ScalarOp::MatchProject(Projection::Field(key)) => {
                let field = plan.slots[step.src].field(key);
                let shape = layouts.shape(&plan.slots[step.src]).ok();
                let part = field.zip(shape).zip(slots.get(&step.src));
                part.map(|(((field, _), shape), lanes)| lanes[shape.field(field).1].to_vec())
            }
            ScalarOp::Product(layout, _) => {
                let mut lanes = Some(Vec::new());
                let _: Result<_, std::convert::Infallible> = layout.try_map(&mut |id| {
                    lanes = lanes.take().zip(slots.get(id)).map(|(mut all, more)| {
                        all.extend(more);
                        all
                    });
                    Ok(())
                });
                lanes
            }
            _ => None,
        };
        let Some(found) = found else {
            return false;
        };
        slots.insert(index + 1, found);
    }
    let all = slots.get(&body.result);
    old == new
        && layouts.small(from) == layouts.small(to)
        && all.is_some_and(|all| all.iter().copied().eq(0..old.len()))
}

/// The storage of the items of a source and its copy, if both are spans.
fn words(result: &Kind, source: &Kind, layouts: &Layouts<'_>) -> Option<Cell> {
    let cell = layouts.cell(source).filter(|cell| cell.is_words())?;
    (layouts.cell(result) == Some(cell)).then_some(cell)
}

/// Whether a nested Int sequence is stored as its concatenation: a flattened
/// producer, or an ascription of one.
pub(super) fn flattens(plan: &Plan, index: usize, layouts: &Layouts<'_>) -> bool {
    let step = &plan.steps[index];
    let source = match step.op {
        ScalarOp::Ascribe(..) => step
            .src
            .checked_sub(1)
            .is_some_and(|at| is_nested(&plan.slots[step.src]) && flattens(plan, at, layouts)),
        _ => producer(plan, step, layouts).is_some(),
    };
    source && flattened(plan, &layouts.readers, index)
}

/// Whether every reader of a nested value only concatenates it. Such a value
/// can be stored as its concatenation, which loses the part boundaries.
fn flattened(plan: &Plan, readers: &Readers, index: usize) -> bool {
    readers.all(index + 1, |at| match plan.steps[at].op {
        ScalarOp::Text(TextOp::ConcatSeq, _) => is_sequence(&plan.slots[at + 1]),
        ScalarOp::Ascribe(..) => is_nested(&plan.slots[at + 1]) && flattened(plan, readers, at),
        _ => false,
    })
}

fn producer<'a>(plan: &'a Plan, step: &'a Step, layouts: &Layouts<'_>) -> Option<Producer<'a>> {
    match &step.op {
        ScalarOp::Collection(items) => items
            .iter()
            .all(|&item| is_sequence(&plan.slots[item]))
            .then_some(Producer::Items(items)),
        ScalarOp::Map {
            item,
            body,
            parallel: false,
        } => {
            let map = Map {
                source: step.src,
                cell: layouts.cell(&plan.slots[step.src])?,
                item: *item,
                body,
            };
            if arguments_inside(plan, body)
                || captured(plan, body).any(|slot| !admitted_capture(plan, slot))
            {
                None
            } else if let Some(extent) = static_part(plan, body) {
                Some(Producer::Parts(map, extent))
            } else {
                (is_sequence(&plan.slots[body.result])
                    && selects_borrowed(plan, body.steps.clone(), body.result))
                .then_some(Producer::Map(map))
            }
        }
        _ => None,
    }
}

/// A region that only selects among borrowed sequences allocates nothing, so
/// the length pass and the copy pass of a flattened map see equal values.
/// Selections stay in tail position: no span value joins inside the loop.
fn selects_borrowed(plan: &Plan, steps: std::ops::Range<usize>, slot: usize) -> bool {
    if slot > steps.start
        && slot == steps.end
        && let ScalarOp::Select { arms } = &plan.steps[slot - 1].op
    {
        return !spans_inside(plan, steps.start..arms[0].steps.start)
            && arms
                .iter()
                .all(|arm| selects_borrowed(plan, arm.steps.clone(), arm.result));
    }
    !spans_inside(plan, steps)
}

/// Parts are unrolled, so bound the code each callback can expand to.
const MAX_PART: usize = 16;

/// The number of Ints a callback region always yields, when it ends in an
/// Int literal or an ordered map over one that nothing else reads.
/// `Lowering::part` evaluates such a region without storing the literal.
fn static_part(plan: &Plan, block: &Block) -> Option<usize> {
    (block.result == block.steps.end)
        .then(|| static_region(plan, block.steps.clone()))
        .flatten()
}

fn static_region(plan: &Plan, range: std::ops::Range<usize>) -> Option<usize> {
    if range.is_empty() || !is_flat(&plan.slots[range.end]) {
        return None;
    }
    let index = range.end - 1;
    let literal = |at: usize| match &plan.steps[at].op {
        ScalarOp::Collection(items)
            if items.len() <= MAX_PART && items.iter().all(|&item| plan.slots[item].whole()) =>
        {
            Some(items.len())
        }
        _ => None,
    };
    match &plan.steps[index].op {
        ScalarOp::Collection(_) => {
            literal(index).filter(|_| !spans_inside(plan, range.start..index))
        }
        ScalarOp::Map {
            body,
            parallel: false,
            ..
        } => {
            let at = part_literal(plan, index)?;
            let private = plan
                .steps
                .iter()
                .enumerate()
                .all(|(reader, step)| reader == index || !reads(step, at + 1));
            let extent = literal(at)?;
            (at >= range.start
                && private
                && plan.slots[body.result].whole()
                && !spans_inside(plan, range.start..at)
                && !spans_inside(plan, at + 1..index))
            .then_some(extent)
        }
        // The ascription must follow the part it types.
        ScalarOp::Ascribe(..) if plan.steps[index].src == index => {
            static_region(plan, range.start..index)
        }
        ScalarOp::Match(branch) => {
            let ([arm], [bindings, body]) = (branch.arms.as_slice(), branch.blocks.as_slice())
            else {
                return None;
            };
            (!arm.guarded && !spans_inside(plan, range.start..bindings.steps.end))
                .then(|| static_part(plan, body))
                .flatten()
        }
        _ => None,
    }
}

/// The step defining the literal that an inner map traverses.
pub(super) fn part_literal(plan: &Plan, map: usize) -> Option<usize> {
    plan.steps[map].src.checked_sub(1)
}

/// Loop inputs name their source without reading it as a value.
fn reads(step: &Step, slot: usize) -> bool {
    !matches!(step.op, ScalarOp::MapItem | ScalarOp::LoopInput { .. })
        && flow::operands(step).any(|used| used == slot)
}

pub(super) fn site(
    module: &mut Module,
    origin: &Origin,
    class: FailureClass,
    operation: &str,
    message: Option<&str>,
) -> Result<SiteId, ExecutionFailure> {
    let origin = module.add_origin(origin.clone());
    module
        .add_failure_site(FailureSite {
            class,
            operation: operation.into(),
            message: message.map(str::to_owned),
            origin: Some(origin),
        })
        .map_err(invalid_ssa)
}

/// Failures whose message needs run-time integers from the lane words.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Dynamic {
    /// One lane: the signed source index.
    Index,
    /// One lane: a negative endpoint. Two lanes: a range outside the source.
    Slice,
    /// Two lanes: the mask and source lengths.
    Filter,
    /// Two lanes: the numbers of keys and items.
    SortBy,
    /// Two lanes: the length and the expected extent.
    Shape,
    /// One lane: the item where a reduction overflowed.
    Overflow,
    /// One lane: the item where elementwise arithmetic failed. The site's
    /// message is what failed, up to the index.
    Item,
    /// Two lanes: the lengths of the operands of elementwise arithmetic.
    Lengths,
    /// A lane for each hole in the site's message.
    Holes,
    /// One lane: how many elements an array would have.
    Elements,
    /// Two lanes: the address and length of a text that a helper made.
    Text,
}

/// Ends the message of a site whose lane is the index of an item.
pub(super) const AT_INDEX: &str = " at logical index";
/// Ends the message of a site whose lane is a refused number of elements.
pub(in crate::composite) const ELEMENTS: &str = "array exceeds element limit";
/// The message of a site whose lanes are two lengths.
pub(super) const LENGTHS: &str = "elementwise arithmetic needs equal lengths";

const SUM: TextOp = TextOp::Reduce(Binary::Add);
const PRODUCT: TextOp = TextOp::Reduce(Binary::Mul);

impl Dynamic {
    pub(crate) fn of(module: Verified<'_>, site: SiteId) -> Option<Self> {
        let site = module.failure_sites.get(site.0)?;
        if site.holes() > 0 {
            return Some(Self::Holes);
        }
        if let Some(message) = &site.message {
            return match message.as_str() {
                LENGTHS => Some(Self::Lengths),
                // Of an array helper. What scalars make reports no count.
                message
                    if site.class == FailureClass::ResourceLimit && message.ends_with(ELEMENTS) =>
                {
                    Some(Self::Elements)
                }
                message if message.ends_with(SHAPE) => Some(Self::Shape),
                message => message.ends_with(AT_INDEX).then_some(Self::Item),
            };
        }
        if site.operation == Sum::Must.name() {
            return Some(Self::Text);
        }
        // A failure inside a contract clause has the class of the clause.
        let is = |class| [class, FailureClass::PredicateEvaluation].contains(&site.class);
        if is(FailureClass::Precondition)
            && ["constructor", "type ascription"].contains(&site.operation.as_str())
        {
            return Some(Self::Shape);
        }
        [
            (TextOp::Index, FailureClass::Bounds, Self::Index),
            (TextOp::Slice, FailureClass::Bounds, Self::Slice),
            (TextOp::Filter, FailureClass::Precondition, Self::Filter),
            (TextOp::SortBy, FailureClass::Precondition, Self::SortBy),
            (TextOp::RegexSpans, FailureClass::Precondition, Self::Text),
            (TextOp::RealCall, FailureClass::Arithmetic, Self::Text),
            (SUM, FailureClass::Arithmetic, Self::Overflow),
            (PRODUCT, FailureClass::Arithmetic, Self::Overflow),
        ]
        .into_iter()
        .find_map(|(op, class, dynamic)| {
            (is(class) && site.operation == op.name()).then_some(dynamic)
        })
    }
}

/// Rebuild the interpreter's diagnostic from the ABI's lane words. Normal
/// checked callback failures still use their ordinary static site.
pub(in crate::composite) fn failure(
    module: Verified<'_>,
    site: SiteId,
    lanes: &[u64],
) -> Option<ExecutionFailure> {
    let message = match (Dynamic::of(module, site), lanes) {
        (None, []) => return module.static_failure(site),
        (Some(Dynamic::Index), &[index]) => value_ops::index_bounds_message(index as i64),
        (Some(Dynamic::Slice), &[endpoint]) if (endpoint as i64) < 0 => {
            value_ops::index_bounds_message(endpoint as i64)
        }
        (Some(Dynamic::Slice), &[start, end]) => {
            value_ops::slice_bounds_message(start as usize, end as usize)
        }
        (Some(Dynamic::Filter), &[mask, items]) => {
            value_ops::filter_length_message(mask as usize, items as usize)
        }
        (Some(Dynamic::Item), &[index]) => {
            let what = module.failure_sites.get(site.0)?.message.as_ref()?;
            format!("{what} {index}")
        }
        (Some(Dynamic::Lengths), &[left, right]) => {
            value_ops::equal_lengths_message(left as usize, right as usize)
        }
        (Some(Dynamic::Holes), lanes) => {
            let message = module.failure_sites.get(site.0)?.message.as_deref()?;
            crate::native_ssa::launcher::flat::fill(message, lanes)?
        }
        (Some(Dynamic::Elements), &[_]) => module.failure_sites.get(site.0)?.message.clone()?,
        // The text is in the memory of the program that failed, which is another
        // process if `tessera bench` asks. Only its launcher reads it.
        (Some(Dynamic::Text), &[_, bytes])
            if module.failure_sites.get(site.0)?.operation == Sum::Must.name() =>
        {
            let why = if bytes == 0 { "" } else { "an error" };
            format!("{MUST}{why}")
        }
        (Some(Dynamic::Text), &[_, 0]) => String::new(),
        (Some(Dynamic::Text), &[_, _]) => {
            let name = &module.failure_sites.get(site.0)?.operation;
            let regex = name == TextOp::RegexSpans.name();
            let why = if regex {
                "invalid regular expression"
            } else {
                "the result is not a finite number"
            };
            why.into()
        }
        (Some(Dynamic::SortBy), &[keys, items]) => {
            value_ops::sort_length_message(keys as usize, items as usize)
        }
        (Some(Dynamic::Overflow), &[index]) => {
            let name = &module.failure_sites.get(site.0)?.operation;
            value_ops::overflow_message(name, index as usize)
        }
        (Some(Dynamic::Shape), &[length, extent]) => {
            // What is compared comes first, if the operation does not say it.
            let message = module.failure_sites.get(site.0)?.message.as_deref();
            let what = message.and_then(|message| message.strip_suffix(SHAPE));
            let what = what.unwrap_or_default();
            format!("{what}shape [{length}] does not match expected [{extent}]")
        }
        _ => return None,
    };
    module.failure_with_message(site, &message)
}

#[derive(Clone, Copy)]
pub(super) struct Publication {
    copy: FunctionId,
    allocation: SiteId,
    /// Copies for the other owned lanes of the rows profile.
    rows: Option<(FunctionId, super::text::Publication)>,
    bytes: Option<FunctionId>,
}

impl Publication {
    pub(super) fn new(
        module: &mut Module,
        contracts: &mut Contracts,
        operation: &str,
        origin: Origin,
        rows: Option<rows::Access>,
    ) -> Result<Self, ExecutionFailure> {
        let copy_rows = rows
            .map(|access| {
                let copy = rows::declare(rows::Helper::Copy, module, contracts)?;
                Ok::<_, ExecutionFailure>((copy, access.copy_text))
            })
            .transpose()?;
        Ok(Self {
            rows: copy_rows,
            bytes: rows.and_then(|access| access.bytes).map(|[copy, _]| copy),
            copy: declare(Helper::Copy, module, contracts)?,
            allocation: site(
                module,
                &origin,
                FailureClass::HostAbort,
                operation,
                Some(if rows.is_some() {
                    "host allocator refused native collection result"
                } else {
                    "host allocator refused native Seq Int result"
                }),
            )?,
        })
    }

    /// The site of a refused copy.
    pub(super) fn refused(self) -> SiteId {
        self.allocation
    }

    /// Whether a lane of this type needs an independent owner to leave its
    /// scope. Text keeps its own rules outside the rows profile.
    pub(super) fn copies(self, ty: Type) -> bool {
        ty == BUFFER
            || self.rows.is_some() && matches!(ty, Type::ROWS | Type::TEXT)
            || self.bytes.is_some() && ty == Type::BYTES
    }

    pub(super) fn emit(
        self,
        builder: &mut Builder<'_>,
        block: &mut BlockId,
        input: ValueId,
        ty: Type,
        metadata: &Metadata,
    ) -> Result<ValueId, crate::native_ssa::Error> {
        // The lanes of a variant that a value does not have, for example.
        if lower::is_empty(builder, input) {
            let owner = builder.emit(*block, Op::EmptyOwner(ty), metadata.clone())?;
            return Ok(owner[0]);
        }
        let copy = match (ty, self.rows) {
            (Type::TEXT, Some((_, text))) => return text.emit(builder, block, input, metadata),
            (Type::ROWS, Some((copy, _))) => copy,
            (Type::BYTES, _) => self.bytes.expect("admitted bytes lane"),
            _ => self.copy,
        };
        let output = builder.emit(*block, Op::Call(copy, vec![input]), metadata.clone())?;
        lower::guard(builder, block, output[1], self.allocation, metadata)?;
        Ok(output[0])
    }
}
