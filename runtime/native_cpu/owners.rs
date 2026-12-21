//! Standalone native CPU buffer ownership. These Rust types are private to the
//! runtime; the v1 adapter exchanges validated words and opaque blob tokens.

use std::{
    alloc::{Layout as AllocationLayout, alloc},
    fmt,
    marker::PhantomData,
    mem::{MaybeUninit, align_of, size_of},
    ops::Range,
    ptr::NonNull,
    slice,
    sync::{
        Mutex, PoisonError,
        atomic::{AtomicUsize, Ordering, fence},
    },
};

pub const MAX_RANK: usize = 8;
pub const ELEMENT_LIMIT: usize = 16_777_216;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Rank,
    Axis,
    Slice,
    Bounds,
    Noncanonical,
    ByteSize,
    Alignment,
    Null,
    Overflow,
    ElementLimit(usize),
    Quota { observed: usize, permitted: usize },
    Allocation,
    RetainLimit,
    OutputLength { initialized: usize, expected: usize },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Quota {
                observed,
                permitted,
            } => {
                write!(
                    f,
                    "payload limit exceeded: requested {observed}, permitted {permitted}"
                )
            }
            Self::ElementLimit(count) => {
                write!(f, "array exceeds element limit ({count} elements)")
            }
            Self::OutputLength {
                initialized,
                expected,
            } => {
                write!(f, "initialized {initialized} of {expected} output elements")
            }
            other => f.write_str(match other {
                Self::Rank => "unsupported rank or mismatched shape and strides",
                Self::Axis => "axis outside array rank",
                Self::Slice => "slice range outside axis extent",
                Self::Bounds => "view reaches outside initialized backing",
                Self::Noncanonical => "ABI array must be canonical row-major",
                Self::ByteSize => "backing byte length is not an integral number of elements",
                Self::Alignment => "misaligned backing address",
                Self::Null => "nonempty backing has a null address",
                Self::Overflow => "array size or address overflow",
                Self::Allocation => "host allocator refused native buffer storage",
                Self::RetainLimit => "native buffer reference count exhausted",
                _ => unreachable!(),
            }),
        }
    }
}

impl std::error::Error for Error {}

mod sealed {
    pub trait Sealed {}
    impl Sealed for u8 {}
    impl Sealed for i64 {}
    impl Sealed for f32 {}
    impl Sealed for f64 {}
}

/// ABI-width storage elements. A binding checks semantic values (e.g. finite
/// floats, 0/1 bool bytes and UTF-8) separately from layout/ownership.
pub trait Element: sealed::Sealed + Copy + Send + Sync {}
impl Element for u8 {}
impl Element for i64 {}
impl Element for f32 {}
impl Element for f64 {}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Layout {
    shape: [usize; MAX_RANK],
    strides: [usize; MAX_RANK],
    rank: usize,
    offset: usize,
    len: usize,
    contiguous: bool,
}

fn element_count(shape: &[usize]) -> Result<usize, Error> {
    if shape.len() > MAX_RANK {
        return Err(Error::Rank);
    }
    let mut count = 1usize;
    for &extent in shape {
        // Keep strides and results of reductions representable on empty axes.
        count = count.checked_mul(extent.max(1)).ok_or(Error::Overflow)?;
        if count > ELEMENT_LIMIT {
            return Err(Error::ElementLimit(count));
        }
    }
    Ok(if shape.contains(&0) { 0 } else { count })
}

impl Layout {
    pub fn dense(shape: &[usize]) -> Result<Self, Error> {
        let len = element_count(shape)?;
        let mut strides = [0; MAX_RANK];
        let mut step = 1;
        for (extent, stride) in shape.iter().zip(&mut strides).rev() {
            *stride = step;
            step *= extent;
        }
        Ok(Self::new(shape, &strides[..shape.len()], 0, len, true))
    }

    pub fn checked(
        backing_len: usize,
        offset: usize,
        shape: &[usize],
        strides: &[usize],
    ) -> Result<Self, Error> {
        if shape.len() != strides.len() {
            return Err(Error::Rank);
        }
        let len = element_count(shape)?;
        if len == 0 {
            return if offset <= backing_len {
                Ok(Self::new(shape, strides, offset, 0, true))
            } else {
                Err(Error::Bounds)
            };
        }
        let mut last = offset;
        let mut expected = 1;
        let mut contiguous = true;
        for (&extent, &stride) in shape.iter().zip(strides).rev() {
            last = (extent - 1)
                .checked_mul(stride)
                .and_then(|span| last.checked_add(span))
                .ok_or(Error::Overflow)?;
            contiguous &= extent == 1 || stride == expected;
            expected *= extent;
        }
        if last >= backing_len {
            return Err(Error::Bounds);
        }
        Ok(Self::new(shape, strides, offset, len, contiguous))
    }

    fn new(
        shape: &[usize],
        strides: &[usize],
        offset: usize,
        len: usize,
        contiguous: bool,
    ) -> Self {
        let rank = shape.len();
        let mut layout = Self {
            shape: [0; MAX_RANK],
            strides: [0; MAX_RANK],
            rank,
            offset,
            len,
            contiguous,
        };
        layout.shape[..rank].copy_from_slice(shape);
        layout.strides[..rank].copy_from_slice(strides);
        layout
    }

    pub fn shape(&self) -> &[usize] {
        &self.shape[..self.rank]
    }

    pub fn strides(&self) -> &[usize] {
        &self.strides[..self.rank]
    }

    pub fn offset(&self) -> usize {
        self.offset
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    fn address(&self, mut logical: usize) -> usize {
        if self.contiguous {
            return self.offset + logical;
        }
        let mut address = self.offset;
        for (&extent, &stride) in self.shape().iter().zip(self.strides()).rev() {
            address += logical % extent * stride;
            logical /= extent;
        }
        address
    }

    fn slice(&self, backing_len: usize, axis: usize, range: Range<usize>) -> Result<Self, Error> {
        let extent = *self.shape().get(axis).ok_or(Error::Axis)?;
        if range.start > range.end || range.end > extent {
            return Err(Error::Slice);
        }
        let mut layout = *self;
        layout.shape[axis] = range.len();
        if !self.is_empty() && !range.is_empty() {
            // A nonempty slice starts at an already-proved reachable element.
            layout.offset += range.start * self.strides[axis];
        }
        Self::checked(backing_len, layout.offset, layout.shape(), layout.strides())
    }
}

/// An immutable loan. All values and views derived from it outlive neither
/// the backing borrow nor the producing call.
#[derive(Clone, Copy)]
pub struct Borrowed<'a, T: Element> {
    backing: &'a [T],
    layout: Layout,
}

impl<'a, T: Element> Borrowed<'a, T> {
    pub fn from_slice(
        backing: &'a [T],
        offset: usize,
        shape: &[usize],
        strides: &[usize],
    ) -> Result<Self, Error> {
        let layout = Layout::checked(backing.len(), offset, shape, strides)?;
        Ok(Self { backing, layout })
    }

    /// Admit the canonical subset of the ABI and check pointer metadata before
    /// constructing a slice. The adapter validates kind and unused wire lanes.
    ///
    /// # Safety
    /// For the resulting lifetime, a nonzero byte extent must name an actual
    /// single allocation of initialized `T` values, immutably accessible to
    /// this call. Address checks cannot establish that contract. Do not infer
    /// the lifetime from an untrusted wire pointer or let the loan escape.
    pub unsafe fn from_abi(
        data: *const T,
        bytes: usize,
        offset: usize,
        shape: &[usize],
        strides: &[usize],
    ) -> Result<Self, Error> {
        if !bytes.is_multiple_of(size_of::<T>()) {
            return Err(Error::ByteSize);
        }
        let dense = Layout::dense(shape)?;
        if dense.strides() != strides {
            return Err(Error::Noncanonical);
        }
        let count = bytes / size_of::<T>();
        let layout = Layout::checked(count, offset, shape, strides)?;
        if bytes > isize::MAX as usize || data.addr().checked_add(bytes).is_none() {
            return Err(Error::Overflow);
        }
        let backing = if bytes == 0 {
            &[]
        } else {
            if data.is_null() {
                return Err(Error::Null);
            }
            if !data.addr().is_multiple_of(align_of::<T>()) {
                return Err(Error::Alignment);
            }
            // SAFETY: metadata checks above plus the native caller's contract.
            unsafe { slice::from_raw_parts(data, count) }
        };
        Ok(Self { backing, layout })
    }

    pub fn layout(&self) -> &Layout {
        &self.layout
    }

    pub fn slice(&self, axis: usize, range: Range<usize>) -> Result<Self, Error> {
        let layout = self.layout.slice(self.backing.len(), axis, range)?;
        Ok(Self {
            backing: self.backing,
            layout,
        })
    }

    pub fn as_slice(&self) -> Option<&'a [T]> {
        self.layout.contiguous.then(|| {
            let start = self.layout.offset;
            &self.backing[start..start + self.layout.len]
        })
    }

    pub fn get(&self, logical: usize) -> Option<&'a T> {
        (logical < self.layout.len).then(|| &self.backing[self.layout.address(logical)])
    }

    pub fn iter(&self) -> impl ExactSizeIterator<Item = &'a T> + '_ {
        (0..self.layout.len).map(|i| &self.backing[self.layout.address(i)])
    }

    pub fn compact(&self, budget: &Budget) -> Result<View<T>, Error> {
        let mut stage = budget.stage(self.layout.shape())?;
        stage.cells.extend(self.iter().copied());
        stage.freeze()
    }
}

// A small fallibly allocated strong-reference block. Arc::try_new is not
// stable. There are no weak references, cycles, or FFI-exposed pointers.
struct SharedCell<T> {
    refs: AtomicUsize,
    value: T,
}

struct Shared<T>(NonNull<SharedCell<T>>);

// SAFETY: only shared borrows are exposed while there is another owner;
// the atomic count keeps the cell live across threads and against teardown.
unsafe impl<T: Send + Sync> Send for Shared<T> {}
unsafe impl<T: Send + Sync> Sync for Shared<T> {}

impl<T> Shared<T> {
    fn new(value: T) -> Result<Self, Error> {
        // SAFETY: this nonzero layout is exactly the one later freed by Box.
        let raw = unsafe { alloc(AllocationLayout::new::<SharedCell<T>>()) };
        let cell = NonNull::new(raw.cast::<SharedCell<T>>()).ok_or(Error::Allocation)?;
        // SAFETY: the successful allocation holds one uninitialized cell.
        unsafe {
            cell.as_ptr().write(SharedCell {
                refs: AtomicUsize::new(1),
                value,
            })
        };
        Ok(Self(cell))
    }

    fn cell(&self) -> &SharedCell<T> {
        // SAFETY: this object is one live strong reference.
        unsafe { self.0.as_ref() }
    }

    fn try_retain(&self) -> Result<Self, Error> {
        self.cell()
            .refs
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |refs| {
                (refs < isize::MAX as usize).then_some(refs + 1)
            })
            .map_err(|_| Error::RetainLimit)?;
        Ok(Self(self.0))
    }

    fn try_take(self) -> Result<T, Self> {
        if self
            .cell()
            .refs
            .compare_exchange(1, 0, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            return Err(self);
        }
        let ptr = self.0;
        std::mem::forget(self);
        // SAFETY: this was the sole owner, with no weak pointers or borrows
        // that can create another owner. Acquire observes other releases.
        let SharedCell { value, .. } = *unsafe { Box::from_raw(ptr.as_ptr()) };
        Ok(value)
    }
}

impl<T> Drop for Shared<T> {
    fn drop(&mut self) {
        if self.cell().refs.fetch_sub(1, Ordering::Release) == 1 {
            fence(Ordering::Acquire);
            // SAFETY: the last owner observes all prior releases and frees
            // exactly the original initialized allocation.
            drop(unsafe { Box::from_raw(self.0.as_ptr()) });
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Usage {
    /// Requested payload bytes (not allocator reserve size or metadata).
    pub live_bytes: usize,
    pub peak_bytes: usize,
    pub allocations: usize,
    pub releases: usize,
}

#[derive(Default)]
struct State {
    usage: Usage,
    #[cfg(test)]
    allocations_before_failure: Option<usize>,
}

pub struct Budget {
    limit: usize,
    state: Shared<Mutex<State>>,
}

impl Budget {
    pub fn new(limit: usize) -> Result<Self, Error> {
        Ok(Self {
            limit,
            state: Shared::new(Mutex::default())?,
        })
    }

    pub fn usage(&self) -> Usage {
        self.state
            .cell()
            .value
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .usage
    }

    pub fn stage<T: Element>(&self, shape: &[usize]) -> Result<Stage<T>, Error> {
        let layout = Layout::dense(shape)?;
        let bytes = layout
            .len
            .checked_mul(size_of::<T>())
            .ok_or(Error::Overflow)?;
        if bytes > isize::MAX as usize {
            return Err(Error::Overflow);
        }
        let state = self.state.try_retain()?;
        let mut stats = state
            .cell()
            .value
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let observed = stats
            .usage
            .live_bytes
            .checked_add(bytes)
            .ok_or(Error::Overflow)?;
        if observed > self.limit {
            return Err(Error::Quota {
                observed,
                permitted: self.limit,
            });
        }
        let mut cells = Vec::new();
        if bytes != 0 {
            #[cfg(test)]
            stats.allocation_checkpoint()?;
            cells
                .try_reserve_exact(layout.len)
                .map_err(|_| Error::Allocation)?;
            stats.usage.live_bytes = observed;
            stats.usage.peak_bytes = stats.usage.peak_bytes.max(observed);
            stats.usage.allocations = stats.usage.allocations.saturating_add(1);
        }
        drop(stats);
        Ok(Stage {
            cells,
            charge: Charge { bytes, state },
            layout,
        })
    }

    /// Run with individually allocated request-local temporaries. The fresh
    /// scope lifetime cannot appear in `R`: only independent owners may return.
    pub fn with_scratch<R>(&self, run: impl for<'scope> FnOnce(ScratchScope<'scope>) -> R) -> R {
        run(ScratchScope { budget: self })
    }

    #[cfg(test)]
    pub fn fail_allocation_after(&self, successful_attempts: usize) {
        self.state
            .cell()
            .value
            .lock()
            .unwrap()
            .allocations_before_failure = Some(successful_attempts);
    }
}

#[cfg(test)]
impl State {
    fn allocation_checkpoint(&mut self) -> Result<(), Error> {
        if let Some(remaining) = &mut self.allocations_before_failure {
            if *remaining == 0 {
                self.allocations_before_failure = None;
                return Err(Error::Allocation);
            }
            *remaining -= 1;
        }
        Ok(())
    }
}

struct Charge {
    bytes: usize,
    state: Shared<Mutex<State>>,
}

impl Drop for Charge {
    fn drop(&mut self) {
        if self.bytes != 0 {
            let mut state = self
                .state
                .cell()
                .value
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            state.usage.live_bytes -= self.bytes;
            state.usage.releases = state.usage.releases.saturating_add(1);
        }
    }
}

/// Private, unique output staging with an initialized prefix. Vec drops only
/// initialized elements; uncommitted staging never becomes an immutable result.
pub struct Stage<T: Element> {
    cells: Vec<T>,
    charge: Charge,
    layout: Layout,
}

impl<T: Element> Stage<T> {
    pub fn push(&mut self, cell: T) -> Result<(), Error> {
        if self.cells.len() == self.layout.len {
            return Err(Error::Bounds);
        }
        self.cells.push(cell);
        Ok(())
    }

    pub fn initialized_mut(&mut self) -> &mut [T] {
        &mut self.cells
    }

    pub fn spare_mut(&mut self) -> &mut [MaybeUninit<T>] {
        let remaining = self.layout.len - self.cells.len();
        &mut self.cells.spare_capacity_mut()[..remaining]
    }

    /// Borrow the complete staging payload without allocating a shared owner.
    /// An into-buffer adapter can use this to copy after all checks/cleanup.
    pub fn borrow(&self) -> Result<Borrowed<'_, T>, Error> {
        self.check_initialized()?;
        Ok(Borrowed {
            backing: &self.cells,
            layout: self.layout,
        })
    }

    /// Extend the initialized prefix after a successful private native write.
    ///
    /// # Safety
    /// Exactly the first `count` previously spare elements must now hold
    /// initialized `T` values. Do not call on an unverified failure path.
    pub unsafe fn commit_prefix(&mut self, count: usize) -> Result<(), Error> {
        if count > self.layout.len - self.cells.len() {
            return Err(Error::Bounds);
        }
        let initialized = self.cells.len() + count;
        // SAFETY: the caller established initialization, and the check
        // bounds the new prefix by the original allocation request.
        unsafe { self.cells.set_len(initialized) };
        Ok(())
    }

    pub fn freeze(self) -> Result<View<T>, Error> {
        self.check_initialized()?;
        #[cfg(test)]
        self.charge
            .state
            .cell()
            .value
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .allocation_checkpoint()?;
        let Self {
            cells,
            charge,
            layout,
        } = self;
        Ok(View {
            backing: Shared::new(Backing { cells, charge })?,
            layout,
        })
    }

    fn check_initialized(&self) -> Result<(), Error> {
        if self.cells.len() != self.layout.len {
            return Err(Error::OutputLength {
                initialized: self.cells.len(),
                expected: self.layout.len,
            });
        }
        Ok(())
    }
}

pub struct ScratchScope<'scope> {
    budget: &'scope Budget,
}

impl<'scope> ScratchScope<'scope> {
    pub fn stage<T: Element>(&self, shape: &[usize]) -> Result<Scratch<'scope, T>, Error> {
        Ok(Scratch {
            stage: self.budget.stage(shape)?,
            scope: PhantomData,
        })
    }
}

/// Individually owned temporary, statically bounded by the request scope.
/// Its private backing cannot be frozen or handed off as an owned result.
pub struct Scratch<'scope, T: Element> {
    stage: Stage<T>,
    scope: PhantomData<&'scope ()>,
}

impl<T: Element> Scratch<'_, T> {
    pub fn push(&mut self, cell: T) -> Result<(), Error> {
        self.stage.push(cell)
    }

    pub fn initialized_mut(&mut self) -> &mut [T] {
        self.stage.initialized_mut()
    }

    pub fn spare_mut(&mut self) -> &mut [MaybeUninit<T>] {
        self.stage.spare_mut()
    }

    /// # Safety
    /// Same initialized-prefix obligation as [`Stage::commit_prefix`].
    pub unsafe fn commit_prefix(&mut self, count: usize) -> Result<(), Error> {
        unsafe { self.stage.commit_prefix(count) }
    }

    /// To escape the request, materialize this read-only view using `compact`
    /// into a checked, independently owned allocation.
    pub fn borrow(&self) -> Result<Borrowed<'_, T>, Error> {
        self.stage.borrow()
    }
}

struct Backing<T: Element> {
    cells: Vec<T>,
    charge: Charge,
}

/// An immutable view with a strong reference to the initialized backing.
pub struct View<T: Element> {
    backing: Shared<Backing<T>>,
    layout: Layout,
}

impl<T: Element> View<T> {
    pub fn borrow(&self) -> Borrowed<'_, T> {
        Borrowed {
            backing: &self.backing.cell().value.cells,
            layout: self.layout,
        }
    }

    pub fn try_retain(&self) -> Result<Self, Error> {
        Ok(Self {
            backing: self.backing.try_retain()?,
            layout: self.layout,
        })
    }

    pub fn shares_storage(&self, other: &Self) -> bool {
        self.backing.0 == other.backing.0
    }

    pub fn view(&self, offset: usize, shape: &[usize], strides: &[usize]) -> Result<Self, Error> {
        let layout = Layout::checked(
            self.backing.cell().value.cells.len(),
            offset,
            shape,
            strides,
        )?;
        Ok(Self {
            backing: self.backing.try_retain()?,
            layout,
        })
    }

    pub fn slice(&self, axis: usize, range: Range<usize>) -> Result<Self, Error> {
        let layout = self.borrow().slice(axis, range)?.layout;
        Ok(Self {
            backing: self.backing.try_retain()?,
            layout,
        })
    }

    /// Try to recover a fully initialized private stage without copying.
    /// The caller must first prove this is the value's last observable use,
    /// and that using the same layout preserves failure and limit semantics.
    pub fn try_into_stage(self) -> Result<Stage<T>, Self> {
        if !self.layout.contiguous
            || self.layout.offset != 0
            || self.layout.len != self.backing.cell().value.cells.len()
        {
            return Err(self);
        }
        let Self { backing, layout } = self;
        match backing.try_take() {
            Ok(Backing { cells, charge }) => Ok(Stage {
                cells,
                charge,
                layout,
            }),
            Err(backing) => Err(Self { backing, layout }),
        }
    }
}
