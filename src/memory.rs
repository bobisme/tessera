//! Explicit per-run payload accounting. A lease follows the backing owner,
//! including asynchronous uses which outlive the last visible view.
use crate::{ExecutionFailure, FailureClass};
use serde::Serialize;
use std::{cell::Cell, rc::Rc};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Domain {
    Host,
    Device,
    Workspace,
    Staging,
    Reservation,
}

#[derive(Clone, Copy, Default, Debug, Serialize)]
pub struct Usage {
    pub live: usize,
    pub peak: usize,
}

#[derive(Clone, Copy, Default, Debug, Serialize)]
pub struct Report {
    pub reuse: ReuseReport,
    pub total: Usage,
    pub host: Usage,
    pub device: Usage,
    pub workspace: Usage,
    pub staging: Usage,
    pub reservation: Usage,
}

/// Decisions for same-layout unary CPU operations. Counts accumulate
/// over all runs sharing the budget, including failed runs.
#[derive(Clone, Copy, Default, Debug, Serialize)]
pub struct ReuseReport {
    pub reused: usize,
    pub disabled: usize,
    pub retained: usize,
    pub shared_or_pending: usize,
    pub incompatible_layout: usize,
}

impl Report {
    fn usage(&mut self, domain: Domain) -> &mut Usage {
        match domain {
            Domain::Host => &mut self.host,
            Domain::Device => &mut self.device,
            Domain::Workspace => &mut self.workspace,
            Domain::Staging => &mut self.staging,
            Domain::Reservation => &mut self.reservation,
        }
    }
    fn release(&mut self, domain: Domain, bytes: usize) {
        self.total.live -= bytes;
        self.usage(domain).live -= bytes;
    }
    fn charge(&mut self, domain: Domain, bytes: usize) {
        self.total.live += bytes;
        self.total.peak = self.total.peak.max(self.total.live);
        let usage = self.usage(domain);
        usage.live += bytes;
        usage.peak = usage.peak.max(usage.live);
    }
}

#[derive(Clone, Debug)]
pub struct Budget {
    limit: usize,
    pub(crate) reuse: bool,
    report: Rc<Cell<Report>>,
}

#[derive(Debug)]
struct Charge {
    budget: Budget,
    bytes: usize,
    domain: Cell<Domain>,
}

impl Drop for Charge {
    fn drop(&mut self) {
        let mut report = self.budget.report();
        report.release(self.domain.get(), self.bytes);
        self.budget.report.set(report);
    }
}

#[derive(Clone, Debug)]
#[must_use = "retain a lease until the last use completes"]
pub struct Lease(Rc<Charge>);

impl Lease {
    pub(crate) fn exclusive(&self) -> bool {
        Rc::strong_count(&self.0) == 1
    }

    /// Transfer an existing reservation to its final domain exactly once.
    pub fn commit(&self, domain: Domain) -> Result<(), ExecutionFailure> {
        if self.0.domain.get() != Domain::Reservation || domain == Domain::Reservation {
            return Err("expected an uncommitted memory reservation".into());
        }
        let mut report = self.0.budget.report();
        report.release(Domain::Reservation, self.0.bytes);
        report.charge(domain, self.0.bytes);
        self.0.domain.set(domain);
        self.0.budget.report.set(report);
        Ok(())
    }
}

fn overflow() -> ExecutionFailure {
    ExecutionFailure::new(
        FailureClass::Arithmetic,
        "allocation",
        "array shape, stride or byte count exceeds addressable memory",
    )
}

pub fn payload_bytes(shape: &[usize], width: usize) -> Result<usize, ExecutionFailure> {
    if width == 0 {
        return Err("zero-width array element".into());
    }
    // Empty views still require representable strides.
    let mut bytes = width;
    for &axis in shape.iter().rev() {
        bytes = bytes.checked_mul(axis.max(1)).ok_or_else(overflow)?;
    }
    if bytes > isize::MAX as usize {
        return Err(overflow());
    }
    Ok(if shape.contains(&0) { 0 } else { bytes })
}

impl Budget {
    pub fn new(limit: usize) -> Self {
        Self {
            limit,
            reuse: false,
            report: Rc::default(),
        }
    }

    /// Allow private, last-use host arrays to be overwritten. Disabled by
    /// default so existing callers retain their allocation failure points.
    pub fn with_reuse(mut self) -> Self {
        self.reuse = true;
        self
    }

    pub(crate) fn decision(&self, record: impl FnOnce(&mut ReuseReport)) {
        let mut report = self.report();
        record(&mut report.reuse);
        self.report.set(report);
    }

    pub fn report(&self) -> Report {
        self.report.get()
    }

    pub fn acquire(
        &self,
        domain: Domain,
        shape: &[usize],
        width: usize,
    ) -> Result<Lease, ExecutionFailure> {
        let bytes = payload_bytes(shape, width)?;
        let mut report = self.report();
        let requested = report.total.live.checked_add(bytes).ok_or_else(overflow)?;
        if requested > self.limit {
            return Err(ExecutionFailure::new(FailureClass::ResourceLimit, "allocation",
                format!("{domain:?} allocation needs {bytes} bytes with {} still live; payload limit is {}",report.total.live,self.limit))
                .with_counts("bytes",requested,self.limit));
        }
        report.charge(domain, bytes);
        self.report.set(report);
        Ok(Lease(Rc::new(Charge {
            budget: self.clone(),
            bytes,
            domain: Cell::new(domain),
        })))
    }
}
