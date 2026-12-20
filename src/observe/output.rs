//! A trusted launcher can dedicate a writer to entry outcomes. Nothing in
//! the interpreter or the simulation world receives this handle.
use super::{CapturePolicy, Classification, events::Count};
use crate::{ExecutionFailure, simulation::Stop};
use std::io::Write;

/// Counts refer to complete frames accepted by the buffer, not durable writes.
#[derive(Debug, Default)]
pub struct Health {
    pub buffered: Count,
    pub dropped: Count,
    pub sink_failed: bool,
}

/// The writer is an explicit output capability. Bind a private, independent
/// destination, never an application stream or an application file handle.
/// The policy and classification must cover the whole series, including
/// whether each entry runs and terminates.
pub struct TraceOutput<W> {
    sink: W,
    bytes: Vec<u8>,
    limit: usize,
    health: Health,
}

impl<W: Write> TraceOutput<W> {
    pub fn bind(
        policy: CapturePolicy,
        classification: Classification,
        sink: W,
        limit: usize,
    ) -> Result<Self, &'static str> {
        policy.check_metadata(classification)?;
        if limit > super::events::MAX_BYTES {
            return Err("trace output exceeds byte limit");
        }
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(limit)
            .map_err(|_| "trace output unavailable")?;
        Ok(Self {
            sink,
            bytes,
            limit,
            health: Health::default(),
        })
    }

    /// Execute exactly once, including when the buffer is full. Values,
    /// arguments, warnings and failure details never enter the buffer.
    pub fn run<T>(
        &mut self,
        run: impl FnOnce() -> Result<T, ExecutionFailure>,
    ) -> Result<T, ExecutionFailure> {
        let result = run();
        self.record(result.is_ok(), false);
        result
    }

    pub fn simulate<T>(&mut self, run: impl FnOnce() -> Result<T, Stop>) -> Result<T, Stop> {
        let result = run();
        self.record(result.is_ok(), matches!(result, Err(Stop::Inconclusive(_))));
        result
    }

    fn record(&mut self, ok: bool, inconclusive: bool) {
        let frame: &[u8] = if inconclusive {
            b"{\"version\":1,\"entry\":\"inconclusive\"}\n"
        } else if ok {
            b"{\"version\":1,\"entry\":\"ok\"}\n"
        } else {
            b"{\"version\":1,\"entry\":\"failed\"}\n"
        };
        // Preserve a prefix even when a later, shorter frame would fit.
        if self.health.dropped.value != 0 || frame.len() > self.limit - self.bytes.len() {
            self.health.dropped.add(1);
        } else {
            self.bytes.extend_from_slice(frame);
            self.health.buffered.add(1);
        }
    }

    /// Consume the output after execution. I/O failure is collection health,
    /// never a reason to retry the application. Discard a failed destination:
    /// the writer may have accepted a partial frame.
    pub fn finish(mut self) -> Health {
        if !self.bytes.is_empty() {
            self.health.sink_failed = self
                .sink
                .write_all(&self.bytes)
                .and_then(|()| self.sink.flush())
                .is_err();
        }
        self.health
    }
}
