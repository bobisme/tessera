//! Checked shape operations shared by the native array binder and launcher.
use super::*;

/// The outer `None` is malformed metadata: a slot, axis or name that does not
/// exist. An inner error is the reshape's own failure.
pub(super) fn resolve_axes(
    axes: &[ViewAxis],
    shapes: &[Vec<usize>],
    entry: &Bindings,
) -> Option<TensorResult<Vec<Option<usize>>>> {
    let mut result = Vec::with_capacity(axes.len());
    for axis in axes {
        result.push(match axis {
            ViewAxis::Infer => None,
            ViewAxis::Fixed(value) => Some(*value),
            ViewAxis::Slot(slot, axis) => Some(*shapes.get(*slot)?.get(*axis)?),
            ViewAxis::Entry(name) => Some(*entry.get(name)?),
            ViewAxis::Product(factors) => {
                let factors = factors
                    .iter()
                    .map(|factor| match factor {
                        ViewFactor::Fixed(value) => Some(*value),
                        ViewFactor::Slot(slot, axis) => shapes.get(*slot)?.get(*axis).copied(),
                        ViewFactor::Entry(name) => entry.get(name).copied(),
                    })
                    .collect::<Option<Vec<_>>>()?;
                match volume_checked(&factors) {
                    Ok(value) => Some(value),
                    Err(error) => return Some(Err(error)),
                }
            }
        });
    }
    Some(Ok(result))
}

pub(super) fn reshape_dimensions(len: usize, axes: &[Option<usize>]) -> TensorResult<Vec<usize>> {
    let mut shape = axes
        .iter()
        .map(|axis| axis.unwrap_or(1))
        .collect::<Vec<_>>();
    if let Some(index) = axes.iter().position(Option::is_none) {
        let divisor = volume_checked(&shape)?;
        if divisor == 0 {
            return Err(TensorFailure::bounds(
                "ambiguous reshape with zero divisor: cannot infer reshape dimension",
            ));
        }
        if !len.is_multiple_of(divisor) {
            return Err(TensorFailure::bounds(
                "cannot infer reshape dimension: requires exact divisibility",
            ));
        }
        shape[index] = len / divisor;
    }
    if volume_checked(&shape)? != len {
        return Err(array_view::ViewError::ReshapeLength.into());
    }
    Ok(shape)
}

pub(super) struct SliceLayout {
    pub(super) shape: Vec<usize>,
    pub(super) inner: usize,
    pub(super) leading: usize,
    pub(super) axis_extent: usize,
    pub(super) start: usize,
    pub(super) selected: usize,
}

impl SliceLayout {
    pub(super) fn contiguous(&self) -> bool {
        self.leading <= 1
            || self.selected == self.axis_extent
            || self.inner == 0
            || self.selected == 0
    }

    pub(super) fn len(&self) -> usize {
        self.leading * self.selected * self.inner
    }

    pub(super) fn first(&self) -> usize {
        if self.len() == 0 {
            0
        } else {
            self.start * self.inner
        }
    }
}

pub(super) fn slice_layout(
    shape: &[usize],
    axis: usize,
    start: usize,
    end: usize,
) -> TensorResult<SliceLayout> {
    let extent = *shape.get(axis).ok_or(array_view::ViewError::Axis)?;
    if start > end || end > extent {
        return Err(array_view::ViewError::Slice.into());
    }
    let mut result = shape.to_vec();
    result[axis] = end - start;
    volume_checked(&result)?;
    Ok(SliceLayout {
        shape: result,
        inner: volume_checked(&shape[axis + 1..])?,
        leading: volume_checked(&shape[..axis])?,
        axis_extent: extent,
        start,
        selected: end - start,
    })
}

/// A `Layout` with every extent resolved against the bound slot shapes.
pub(super) struct BoundLayout {
    pub buffers: Vec<Vec<usize>>,
    pub extents: Vec<usize>,
}

/// The cell count of a buffer. Integer vectors have no element limit in the
/// reference; only a count that cannot be represented fails.
pub(super) fn cell_count(shape: &[usize], vector: bool) -> TensorResult<usize> {
    if !vector {
        return volume_checked(shape);
    }
    shape
        .iter()
        .try_fold(1usize, |count, &extent| count.checked_mul(extent))
        .ok_or(TensorFailure::Overflow)
}

/// Run the ordered shape checks, then size the private buffers. The outer
/// `None` is malformed metadata; an inner error is the operation's failure.
/// The launcher reports `Equal` itself, with the vector diagnostic.
pub(super) fn bind_layout(
    layout: &Layout<'_>,
    shapes: &[Vec<usize>],
    vector: bool,
) -> Option<TensorResult<BoundLayout>> {
    let resolve = |extents: &[Extent]| {
        extents
            .iter()
            .map(|extent| extent.resolve(shapes))
            .collect::<Option<Vec<_>>>()
    };
    for check in &layout.checks {
        let result = match check {
            Check::Nonempty(shape, detail) if resolve(shape)?.contains(&0) => {
                Err(TensorFailure::bounds(*detail))
            }
            Check::Nonempty(..) | Check::Equal(..) => Ok(0),
            Check::Volume(shape) => volume_checked(&resolve(shape)?),
            Check::Terms(shape, reduced) => {
                let reduced = resolve(reduced)?;
                if reduced.contains(&0) || resolve(shape)?.contains(&0) {
                    Ok(0)
                } else {
                    volume_checked(&reduced)
                }
            }
        };
        if let Err(error) = result {
            return Some(Err(error));
        }
    }
    let buffers = layout
        .buffers
        .iter()
        .map(|shape| resolve(shape))
        .collect::<Option<Vec<_>>>()?;
    if let Err(error) = buffers
        .iter()
        .try_for_each(|shape| cell_count(shape, vector).map(drop))
    {
        return Some(Err(error));
    }
    Some(Ok(BoundLayout {
        buffers,
        extents: resolve(&layout.extents)?,
    }))
}
