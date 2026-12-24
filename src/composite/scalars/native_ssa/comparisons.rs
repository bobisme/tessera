//! Admit the order of tuples, and comparisons that give a mask of Bools.
use super::{
    aggregate::{self, Lane},
    layouts::Layouts,
    matrices,
    sequence::{self, Cell, INVALID_CURSOR, REFUSED},
    *,
};
use crate::{
    FailureClass, array_view, composite::arrays::checked_volume, composite::scalars::TextOp,
    native_ssa::text::Helper as TextHelper,
};

/// The first two parts that differ decide the order of two tuples.
#[derive(Clone)]
pub(super) struct Order {
    pub(super) rhs: usize,
    pub(super) op: Compare,
    /// Both sides are read in this shape, whose lanes are the parts in order.
    pub(super) shape: aggregate::Shape,
    /// Compares two texts; the site reports invalid UTF-8.
    pub(super) text: Option<(FunctionId, SiteId)>,
}

/// One operand of a mask.
#[derive(Clone)]
pub(super) struct Side {
    pub(super) slot: usize,
    /// How an array stores its cells, or `None` for one value.
    pub(super) cell: Option<Cell>,
    /// What the type says about the extents.
    pub(super) extents: Vec<Option<usize>>,
}

/// Compare two arrays cell by cell. An axis of extent one is stretched.
#[derive(Clone)]
pub(super) struct Mask {
    pub(super) op: Compare,
    pub(super) sides: [Side; 2],
    /// Reports both shapes, if the types do not prove that they fit.
    pub(super) shapes: Option<SiteId>,
    pub(super) limit: Option<matrices::Limit>,
    pub(super) allocate: FunctionId,
    pub(super) refused: SiteId,
    pub(super) invalid: SiteId,
}

/// How one axis of two operands is walked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Axis {
    /// Both have the extent.
    Both,
    /// Only the left one has it; the right one has one item or no such axis.
    Left,
    Right,
    /// Only the values know. They may even not fit.
    Unknown,
}

/// The axes of the result, from the outermost.
pub(super) fn axes(sides: &[Side; 2]) -> Vec<Axis> {
    let [left, right] = sides.each_ref().map(|side| &side.extents);
    let rank = left.len().max(right.len());
    let extent =
        |extents: &[Option<usize>], axis: usize| match (axis + extents.len()).checked_sub(rank) {
            Some(axis) => extents[axis],
            None => Some(1),
        };
    (0..rank)
        .map(|axis| match (extent(left, axis), extent(right, axis)) {
            (Some(a), Some(b)) if a == b => Axis::Both,
            _ if sides[0].slot == sides[1].slot => Axis::Both,
            (_, Some(1)) => Axis::Left,
            (Some(1), _) => Axis::Right,
            _ => Axis::Unknown,
        })
        .collect()
}

fn shapes_message(sides: &[Side; 2]) -> String {
    let [left, right] = sides
        .each_ref()
        .map(|side| matrices::holes(side.extents.len()));
    format!("cannot broadcast shapes {left} and {right}")
}

/// The largest result that the types allow, or `None` if they do not say.
fn known(sides: &[Side; 2], axes: &[Axis]) -> Option<Vec<usize>> {
    let [left, right] = sides
        .each_ref()
        .map(|side| side.extents.iter().rev().copied());
    let pad = std::iter::repeat(Some(1));
    let mut extents = (left.chain(pad.clone()))
        .zip(right.chain(pad))
        .zip(axes.iter().rev())
        .map(|((left, right), axis)| match axis {
            Axis::Both => left.or(right),
            Axis::Left => left,
            Axis::Right => right,
            Axis::Unknown => None,
        })
        .collect::<Option<Vec<_>>>()?;
    extents.reverse();
    Some(extents)
}

pub(super) enum Operation {
    Order(Order),
    Mask(Mask),
}

pub(super) fn operation(
    plan: &Plan,
    step: &Step,
    index: usize,
    origin: &Origin,
    shape_of: &dyn Fn(&Kind) -> Result<aggregate::Shape, &'static str>,
    layouts: &Layouts<'_>,
    module: &mut Module,
    contracts: &mut Contracts,
) -> Result<Option<Operation>, ExecutionFailure> {
    let (op, sides) = match step.op {
        ScalarOp::Binary(op, rhs) => match comparison(op) {
            Some(op) if !matches!(op, Compare::Eq | Compare::Ne) => (op, [step.src, rhs]),
            _ => return Ok(None),
        },
        // `run` compares, and names, the first argument first.
        ScalarOp::Text(TextOp::EqualEach, [Some(other), _]) => (Compare::Eq, [other, step.src]),
        _ => return Ok(None),
    };
    let site = |module: &mut Module, class, message: &str| {
        sequence::site(module, origin, class, step.op.name(), Some(message))
    };
    let class = step.op.failure_class();
    let kinds = sides.map(|slot| &plan.slots[slot]);
    if let [Kind::Tuple(_), Kind::Tuple(_)] = kinds {
        let Some(Ok(shape)) = kinds[0].joined(kinds[1]).map(|kind| shape_of(&kind)) else {
            return Ok(None);
        };
        let mut texts = false;
        shape.lanes(&mut |ty, lane| {
            debug_assert!(matches!(lane, Lane::Value), "an ordered part");
            texts |= ty == Type::TEXT;
        });
        let text = if texts {
            let callee = TextHelper::Compare
                .declare(module, contracts)
                .map_err(invalid_ssa)?;
            let message = "invalid UTF-8 runtime input";
            Some((callee, site(module, FailureClass::Precondition, message)?))
        } else {
            None
        };
        return Ok(Some(Operation::Order(Order {
            rhs: sides[1],
            op,
            shape,
            text,
        })));
    }
    let Kind::Dense(..) = plan.slots[index + 1] else {
        return Ok(None);
    };
    let side = |slot: usize| {
        let kind = &plan.slots[slot];
        let (cell, extents) = match kind {
            Kind::Dense(cell, shape) if shape.len() > 1 => {
                (Some(layouts.cell(&matrices::cells(cell))?), shape.to_vec())
            }
            Kind::Dense(_, shape) => (Some(layouts.cell(kind)?), shape.to_vec()),
            _ => (None, vec![]),
        };
        Some(Side {
            slot,
            cell,
            extents,
        })
    };
    let [Some(left), Some(right)] = sides.map(side) else {
        return Ok(None);
    };
    let sides = [left, right];
    let axes = axes(&sides);
    let shapes = axes
        .contains(&Axis::Unknown)
        .then(|| site(module, class, &shapes_message(&sides)))
        .transpose()?;
    // A result with the shape of one operand is within the limit.
    let limit = if [Axis::Left, Axis::Right]
        .iter()
        .any(|own| axes.iter().all(|axis| [own, &Axis::Both].contains(&axis)))
    {
        None
    } else {
        match known(&sides, &axes).map(|extents| checked_volume(&extents)) {
            Some(Ok(_)) => None,
            Some(Err(message)) => Some(matrices::Limit::Exceeded(site(module, class, &message)?)),
            None => {
                let message = array_view::ViewError::ElementLimit(0).to_string();
                Some(matrices::Limit::Compared(site(module, class, &message)?))
            }
        }
    };
    Ok(Some(Operation::Mask(Mask {
        op,
        sides,
        shapes,
        limit,
        allocate: sequence::declare(sequence::Helper::Allocate, module, contracts)?,
        refused: site(module, FailureClass::HostAbort, REFUSED)?,
        invalid: site(module, FailureClass::Diagnostic, INVALID_CURSOR)?,
    })))
}
