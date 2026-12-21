//! Checked shape operations shared by the native array binder and launcher.
use super::*;

pub(super) fn resolve_axes(
    axes: &[ViewAxis],
    shapes: &[Vec<usize>],
) -> Option<TensorResult<Vec<Option<usize>>>> {
    let mut result = Vec::with_capacity(axes.len());
    for axis in axes {
        result.push(match axis {
            ViewAxis::Infer => None,
            ViewAxis::Fixed(value) => Some(*value),
            ViewAxis::Slot(slot, axis) => Some(*shapes.get(*slot)?.get(*axis)?),
            ViewAxis::Product(factors) => {
                let factors = factors
                    .iter()
                    .map(|factor| match *factor {
                        ViewFactor::Fixed(value) => Some(value),
                        ViewFactor::Slot(slot, axis) => shapes.get(slot)?.get(axis).copied(),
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
