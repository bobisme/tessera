//! Bounded, opt-in metadata for physical CPU array execution.

use super::{CapturePolicy, Classification};
use crate::{ExecutionFailure, FailureClass};

include!("array_paths.rs");
include!("array_recording.rs");

impl ArrayFailure for ExecutionFailure {
    fn array_failure_class(&self) -> FailureClass {
        self.class
    }
}

/// The supplied CPU array payload, in declared input order.
pub enum ArrayInput<'a> {
    Int(&'a [i64]),
    F32(&'a [f32]),
    F64(&'a [f64]),
}

impl ArrayRecorder {
    /// Classify the metadata and the data that controls its paths and failures.
    pub fn new(
        policy: CapturePolicy,
        classification: Classification,
        capacity: usize,
    ) -> Result<Self, &'static str> {
        policy.check_metadata(classification)?;
        Self::allocate(capacity)
    }
}
