//! Checked, immutable views over owned host array storage.

use std::{fmt, ops::Range, sync::Arc};

pub(crate) const LIMIT: usize = 16_777_216;

/// Failure to construct or materialize a host array view.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum ViewError {
    Rank,
    Axis,
    Slice,
    Bounds,
    Overflow,
    ElementLimit(usize),
    ShapeLength,
    ReshapeLength,
    Allocation,
}

impl fmt::Display for ViewError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Rank => "array extents and strides must have equal rank",
            Self::Axis => "axis outside array rank",
            Self::Slice => "slice range outside axis extent",
            Self::Bounds => "view reaches outside backing storage",
            Self::Overflow => "array size or address overflow",
            Self::ElementLimit(_) => "array exceeds element limit",
            Self::ShapeLength => "array shape incompatible with backing length",
            Self::ReshapeLength => "reshape changes element count",
            Self::Allocation => "host allocator refused array payload",
        })
    }
}

impl std::error::Error for ViewError {}

/// Validate element-based view metadata before accessing a backing buffer.
///
/// `backing_len` is the number of initialized elements. This function does
/// not inspect memory or verify pointer validity, alignment or ownership.
/// Empty layouts reach no elements and may start at `backing_len`.
pub fn validate_layout(
    backing_len: usize,
    offset: usize,
    shape: &[usize],
    strides: &[usize],
) -> Result<(), ViewError> {
    checked_layout(backing_len, offset, shape, strides).map(|_| ())
}

fn checked_layout(
    backing_len: usize,
    offset: usize,
    shape: &[usize],
    strides: &[usize],
) -> Result<(usize, bool), ViewError> {
    if shape.len() != strides.len() {
        return Err(ViewError::Rank);
    }
    let len = element_count(shape)?;
    if len == 0 {
        return if offset <= backing_len {
            Ok((0, true))
        } else {
            Err(ViewError::Bounds)
        };
    }
    let mut last = offset;
    let mut expected = 1;
    let mut dense = true;
    for (&extent, &step) in shape.iter().zip(strides).rev() {
        last = (extent - 1)
            .checked_mul(step)
            .and_then(|span| last.checked_add(span))
            .ok_or(ViewError::Overflow)?;
        dense &= extent == 1 || step == expected;
        expected *= extent;
    }
    if last >= backing_len {
        return Err(ViewError::Bounds);
    }
    Ok((len, dense))
}

pub(crate) fn element_count(shape: &[usize]) -> Result<usize, ViewError> {
    let mut n = 1usize;
    // Bound nonzero sub-products too: an empty array can reduce to a
    // nonempty result, and its row-major strides must be representable.
    for &extent in shape {
        n = n.checked_mul(extent.max(1)).ok_or(ViewError::Overflow)?;
        if n > LIMIT {
            return Err(ViewError::ElementLimit(n));
        }
    }
    Ok(if shape.contains(&0) { 0 } else { n })
}

// Requires a shape already checked by element_count.
pub(crate) fn strides(shape: &[usize]) -> Vec<usize> {
    let mut steps = vec![1; shape.len()];
    for i in (1..shape.len()).rev() {
        steps[i - 1] = steps[i] * shape[i];
    }
    steps
}

/// An immutable host array with shared ownership of its backing allocation.
///
/// Offsets and strides count elements. Zero strides (broadcasts) and
/// overlapping elements are permitted; negative strides are not supported.
/// Cloning retains the owner and copies only the layout metadata.
#[derive(Debug)]
pub struct ArrayView<T> {
    pub(crate) shape: Vec<usize>,
    pub(crate) strides: Vec<usize>,
    pub(crate) data: Arc<Vec<T>>,
    offset: usize,
    len: usize,
    dense: bool,
}

impl<T> Clone for ArrayView<T> {
    fn clone(&self) -> Self {
        Self {
            shape: self.shape.clone(),
            strides: self.strides.clone(),
            data: self.data.clone(),
            offset: self.offset,
            len: self.len,
            dense: self.dense,
        }
    }
}

impl<T> ArrayView<T> {
    /// Take ownership of a row-major payload whose length matches the shape.
    pub fn from_vec(shape: Vec<usize>, data: Vec<T>) -> Result<Self, ViewError> {
        let len = element_count(&shape)?;
        if len != data.len() {
            return Err(ViewError::ShapeLength);
        }
        Ok(Self {
            strides: strides(&shape),
            shape,
            data: Arc::new(data),
            offset: 0,
            len,
            dense: true,
        })
    }

    /// Retain an existing owner and validate the entire reachable span.
    ///
    /// `offset` is relative to the start of `owner`. Empty layouts reach no
    /// elements and may start anywhere through one past the last element.
    /// A scalar (rank zero) reaches exactly one element.
    pub fn from_owner(
        owner: Arc<Vec<T>>,
        offset: usize,
        strides: Vec<usize>,
        shape: Vec<usize>,
    ) -> Result<Self, ViewError> {
        // A valid Vec already bounds the full allocation's byte size.
        let (len, dense) = checked_layout(owner.len(), offset, &shape, &strides)?;
        Ok(Self {
            shape,
            strides,
            data: owner,
            offset,
            len,
            dense,
        })
    }

    pub fn shape(&self) -> &[usize] {
        &self.shape
    }

    pub fn strides(&self) -> &[usize] {
        &self.strides
    }

    pub fn base_offset(&self) -> usize {
        self.offset
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Borrow the full backing allocation's initialized elements. This is
    /// useful with layout metadata; use `iter` for the actual view values.
    pub fn backing(&self) -> &[T] {
        &self.data
    }

    pub fn shares_storage(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.data, &other.data)
    }

    /// Borrow the view as a slice when contiguous in logical row-major order.
    pub fn as_slice(&self) -> Option<&[T]> {
        self.dense
            .then(|| &self.data[self.offset..self.offset + self.len])
    }

    /// Get an element by its flat, logical row-major index.
    pub fn get(&self, index: usize) -> Option<&T> {
        (index < self.len).then(|| &self.data[self.offset(index)])
    }

    pub fn iter(&self) -> impl ExactSizeIterator<Item = &T> + '_ {
        (0..self.len).map(|i| &self.data[self.offset(i)])
    }

    // Caller must supply a valid logical index. The layout check proves that
    // all partial sums and the final address are in bounds.
    pub(crate) fn offset(&self, mut index: usize) -> usize {
        if self.dense {
            return self.offset + index;
        }
        let mut at = self.offset;
        for (&extent, &step) in self.shape.iter().zip(&self.strides).rev() {
            at += index % extent * step;
            index /= extent;
        }
        at
    }

    /// Slice one axis by a half-open range, sharing the backing owner.
    pub fn slice(&self, axis: usize, range: Range<usize>) -> Result<Self, ViewError> {
        let extent = *self.shape.get(axis).ok_or(ViewError::Axis)?;
        if range.start > range.end || range.end > extent {
            return Err(ViewError::Slice);
        }
        let mut shape = self.shape.clone();
        shape[axis] = range.end - range.start;
        let offset = if self.is_empty() || range.is_empty() {
            self.offset
        } else {
            // A nonempty slice starts at a reachable parent element.
            self.offset + range.start * self.strides[axis]
        };
        Self::from_owner(self.data.clone(), offset, self.strides.clone(), shape)
    }

    pub fn swap_axes(&self, a: usize, b: usize) -> Result<Self, ViewError> {
        if a.max(b) >= self.shape.len() {
            return Err(ViewError::Axis);
        }
        let mut shape = self.shape.clone();
        let mut steps = self.strides.clone();
        shape.swap(a, b);
        steps.swap(a, b);
        Self::from_owner(self.data.clone(), self.offset, steps, shape)
    }

    /// Try a zero-copy reshape. `Ok(None)` means a logical-order copy is
    /// needed; a shape with a different element count is an error.
    pub fn reshape_view(&self, shape: Vec<usize>) -> Result<Option<Self>, ViewError> {
        if element_count(&shape)? != self.len {
            return Err(ViewError::ReshapeLength);
        }
        Ok(self.dense.then(|| Self {
            strides: strides(&shape),
            shape,
            data: self.data.clone(),
            offset: self.offset,
            len: self.len,
            dense: true,
        }))
    }
}

impl<T: Clone> ArrayView<T> {
    /// Reshape in logical row-major order, copying if not contiguous.
    pub fn reshape(&self, shape: Vec<usize>) -> Result<Self, ViewError> {
        match self.reshape_view(shape.clone())? {
            Some(view) => Ok(view),
            None => Self::from_vec(shape, self.copy_payload()?),
        }
    }

    /// Copy exactly the logical elements into an independent row-major owner.
    pub fn compact(&self) -> Result<Self, ViewError> {
        Self::from_vec(self.shape.clone(), self.copy_payload()?)
    }

    fn copy_payload(&self) -> Result<Vec<T>, ViewError> {
        let mut data = Vec::new();
        data.try_reserve_exact(self.len)
            .map_err(|_| ViewError::Allocation)?;
        data.extend(self.iter().cloned());
        Ok(data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The launcher of native programs and the literal of a matrix count with
    /// this too (bn-lsy2).
    #[test]
    fn an_empty_axis_does_not_hide_the_others_from_the_limit() {
        assert_eq!(element_count(&[4096, 4096]), Ok(LIMIT));
        assert_eq!(element_count(&[0, LIMIT]), Ok(0));
        assert_eq!(element_count(&[LIMIT, 0]), Ok(0));
        for shape in [&[4096, 4097][..], &[0, LIMIT + 1], &[LIMIT, 0, 2]] {
            let counted = element_count(shape);
            assert!(
                matches!(counted, Err(ViewError::ElementLimit(_))),
                "{shape:?}"
            );
        }
        assert_eq!(element_count(&[2, usize::MAX]), Err(ViewError::Overflow));
    }
}
