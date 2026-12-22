//! Time value representations shared with the standalone scalar runtime.
use crate::shared::Arc;
use std::fmt;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Duration(pub(super) i64);

impl Duration {
    pub const fn from_nanos(nanos: i64) -> Self {
        Self(nanos)
    }

    pub const fn as_nanos(self) -> i64 {
        self.0
    }
}

/// A domain is minted by the clock provider. Clones designate the same clock.
#[derive(Clone, Default)]
pub struct ClockDomain(Arc<()>);

impl ClockDomain {
    pub fn instant(&self, nanos: i64) -> Instant {
        Instant {
            domain: self.clone(),
            nanos,
        }
    }

    pub(super) fn matches(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

#[derive(Clone)]
pub struct Instant {
    pub(super) domain: ClockDomain,
    pub(super) nanos: i64,
}

impl PartialEq for Instant {
    fn eq(&self, other: &Self) -> bool {
        self.nanos == other.nanos && self.domain.matches(&other.domain)
    }
}

impl Eq for Instant {}

impl fmt::Debug for Instant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Instant")
    }
}

/// Nanoseconds relative to the Unix epoch, without leap seconds.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Timestamp(pub(super) i64);

impl Timestamp {
    pub const fn from_unix_nanos(nanos: i64) -> Self {
        Self(nanos)
    }

    pub const fn unix_nanos(self) -> i64 {
        self.0
    }
}
