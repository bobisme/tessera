use std::time::{Duration, Instant};

/// Site identifiers are local to one lowered CPU array plan.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum ArraySite {
    Bind,
    Input(usize),
    /// The zero-based execution boundary and guard index at that boundary.
    Guard(usize, usize),
    /// The destination slot in the lowered array plan.
    Step(usize),
}

/// Element precision used by the CPU execution. SIMD integer products
/// multiply narrow inputs into full-width integer accumulators.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ArrayPrecision {
    Int64,
    Float32,
    Float64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ArrayRecord {
    pub site: ArraySite,
    pub path: ArrayPath,
    pub fallback: Option<ArrayFallback>,
    pub precision: ArrayPrecision,
    pub succeeded: bool,
    pub failure_class: Option<FailureClass>,
    pub duration: Duration,
}

/// Bounded metadata for the most recent invocation. No values or diagnostics
/// are kept. Only a prefix is available if `dropped()` is nonzero.
pub struct ArrayRecorder {
    records: Vec<ArrayRecord>,
    dropped: usize,
}

impl ArrayRecorder {
    pub const MAX_RECORDS: usize = 4_096;

    fn allocate(capacity: usize) -> Result<Self, &'static str> {
        if capacity > Self::MAX_RECORDS {
            return Err("array observation capacity exceeds 4096 records");
        }
        Ok(Self {
            records: Vec::with_capacity(capacity),
            dropped: 0,
        })
    }

    pub fn records(&self) -> &[ArrayRecord] {
        &self.records
    }

    pub fn dropped(&self) -> usize {
        self.dropped
    }
}

pub(crate) struct Selection(ArrayPath, Option<ArrayFallback>);

pub(crate) trait ArrayFailure {
    fn array_failure_class(&self) -> FailureClass;
}

impl SelectPath for Selection {
    fn select(&mut self, path: ArrayPath, fallback: Option<ArrayFallback>) {
        self.0 = path;
        self.1 = fallback;
    }
}

pub(crate) trait RecordArray {
    type Selection: SelectPath;

    fn reset(&mut self) {}

    fn measure<R, E: ArrayFailure>(
        &mut self,
        site: ArraySite,
        precision: ArrayPrecision,
        initial: ArrayPath,
        run: impl FnOnce(&mut Self::Selection) -> Result<R, E>,
    ) -> Result<R, E>;
}

impl RecordArray for () {
    type Selection = ();

    #[inline(always)]
    fn measure<R, E: ArrayFailure>(
        &mut self,
        _: ArraySite,
        _: ArrayPrecision,
        _: ArrayPath,
        run: impl FnOnce(&mut ()) -> Result<R, E>,
    ) -> Result<R, E> {
        run(&mut ())
    }
}

impl RecordArray for ArrayRecorder {
    type Selection = Selection;

    fn reset(&mut self) {
        self.records.clear();
        self.dropped = 0;
    }

    fn measure<R, E: ArrayFailure>(
        &mut self,
        site: ArraySite,
        precision: ArrayPrecision,
        initial: ArrayPath,
        run: impl FnOnce(&mut Selection) -> Result<R, E>,
    ) -> Result<R, E> {
        let mut path = Selection(initial, None);
        if self.records.len() == self.records.capacity() {
            self.dropped = self.dropped.saturating_add(1);
            return run(&mut path);
        }
        let start = Instant::now();
        let result = run(&mut path);
        self.records.push(ArrayRecord {
            site,
            path: path.0,
            fallback: path.1,
            precision,
            succeeded: result.is_ok(),
            failure_class: result.as_ref().err().map(ArrayFailure::array_failure_class),
            duration: start.elapsed(),
        });
        result
    }
}
