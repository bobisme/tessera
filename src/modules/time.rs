//! Signed time values and explicitly bound clock implementations.
use super::{
    ClockDomain, Duration, Instant, Timestamp,
    monotonic_clock::{Fault, MonotonicClock},
    timestamp_text,
};
use crate::{ExecutionFailure, FailureClass, modules::stop};
use std::time;

const SECOND: i64 = 1_000_000_000;
const MILLISECOND: i64 = 1_000_000;

impl Duration {
    pub fn from_millis(millis: i64) -> Result<Self, ExecutionFailure> {
        millis
            .checked_mul(MILLISECOND)
            .map(Self)
            .ok_or_else(overflow)
    }

    pub fn from_seconds(seconds: i64) -> Result<Self, ExecutionFailure> {
        seconds.checked_mul(SECOND).map(Self).ok_or_else(overflow)
    }

    pub fn checked_add(self, other: Self) -> Result<Self, ExecutionFailure> {
        self.0.checked_add(other.0).map(Self).ok_or_else(overflow)
    }

    pub fn checked_sub(self, other: Self) -> Result<Self, ExecutionFailure> {
        self.0.checked_sub(other.0).map(Self).ok_or_else(overflow)
    }

    pub(super) fn for_sleep(self) -> Result<time::Duration, ExecutionFailure> {
        let nanos = u64::try_from(self.0).map_err(|_| invalid(NEGATIVE_SLEEP))?;
        Ok(time::Duration::from_nanos(nanos))
    }
}

impl ClockDomain {
    pub fn ticks(&self, instant: &Instant) -> Result<i64, ExecutionFailure> {
        if self.matches(&instant.domain) {
            Ok(instant.nanos)
        } else {
            Err(invalid("instant belongs to a different clock domain"))
        }
    }
}

impl Instant {
    pub fn checked_add(&self, duration: Duration) -> Result<Self, ExecutionFailure> {
        let nanos = self.nanos.checked_add(duration.0).ok_or_else(overflow)?;
        Ok(self.domain.instant(nanos))
    }

    pub fn since(&self, earlier: &Self) -> Result<Duration, ExecutionFailure> {
        let earlier = self.domain.ticks(earlier)?;
        self.nanos
            .checked_sub(earlier)
            .map(Duration)
            .ok_or_else(overflow)
    }

    pub fn reached(&self, deadline: &Self) -> Result<bool, ExecutionFailure> {
        Ok(self.nanos >= self.domain.ticks(deadline)?)
    }
}

impl Timestamp {
    pub fn format(self, zone: &str, rules: &str) -> Result<String, ExecutionFailure> {
        timestamp_text::format(self.0, zone, rules)
            .map_err(|why| invalid(timestamp_text::REFUSALS[why]))
    }
}

// The packaged launcher also reports these.
pub(crate) const OVERFLOW: &str = "signed time nanoseconds overflow";
pub(crate) const NEGATIVE_SLEEP: &str = "sleep duration is negative";
pub(crate) const REGRESSED: &str = "system monotonic clock regressed";

fn overflow() -> ExecutionFailure {
    ExecutionFailure {
        class: FailureClass::Arithmetic,
        ..ExecutionFailure::from(OVERFLOW)
    }
}

fn invalid(message: &str) -> ExecutionFailure {
    ExecutionFailure {
        class: FailureClass::Precondition,
        ..ExecutionFailure::from(message)
    }
}

fn clock_failure(fault: Fault) -> ExecutionFailure {
    match fault {
        Fault::Overflow => overflow(),
        Fault::Regressed => {
            ExecutionFailure::new(FailureClass::HostAbort, "time.monotonic", REGRESSED)
        }
    }
}

#[derive(Default)]
pub(crate) struct SystemClock {
    domain: ClockDomain,
    clock: MonotonicClock,
}

impl SystemClock {
    pub(crate) fn monotonic_now(&mut self) -> Result<Instant, ExecutionFailure> {
        let now = self.clock.now().map_err(clock_failure)?;
        Ok(self.domain.instant(now))
    }

    pub(crate) fn wall_now() -> Result<Timestamp, ExecutionFailure> {
        super::wall_clock::unix_nanos()
            .map(Timestamp)
            .ok_or_else(overflow)
    }

    /// Return early only if a signal ends the wait.
    pub(crate) fn sleep_until(&mut self, deadline: &Instant) -> Result<(), ExecutionFailure> {
        let target = self.domain.ticks(deadline)?;
        let wait = |left| {
            let goes_on = !stop::interrupted();
            if goes_on {
                stop::sleep(left);
            }
            goes_on
        };
        self.clock.sleep_until(target, wait).map_err(clock_failure)
    }
}

/// Deterministic clock used with [`super::VirtualProvider`]. Sleeping advances
/// the world synchronously, with no scheduler or host clock.
#[derive(Clone)]
pub struct VirtualClock {
    domain: ClockDomain,
    ticks: i64,
    wall: i128,
}

impl VirtualClock {
    pub fn new(wall: Timestamp) -> Self {
        Self {
            domain: ClockDomain::default(),
            ticks: 0,
            wall: i128::from(wall.0),
        }
    }

    pub fn set_wall(&mut self, wall: Timestamp) {
        self.wall = i128::from(wall.0);
    }

    pub fn wall_now(&self) -> Result<Timestamp, ExecutionFailure> {
        i64::try_from(self.wall)
            .map(Timestamp)
            .map_err(|_| overflow())
    }

    pub fn monotonic_now(&self) -> Instant {
        self.domain.instant(self.ticks)
    }

    pub fn sleep(&mut self, duration: Duration) -> Result<(), ExecutionFailure> {
        duration.for_sleep()?;
        let ticks = self.ticks.checked_add(duration.0).ok_or_else(overflow)?;
        self.ticks = ticks;
        // A correction can push the wall clock out of the Timestamp range
        // but cannot change whether a monotonic timer fires.
        self.wall += i128::from(duration.0);
        Ok(())
    }

    pub fn sleep_until(&mut self, deadline: &Instant) -> Result<(), ExecutionFailure> {
        let target = self.domain.ticks(deadline)?;
        let delay = target
            .max(self.ticks)
            .checked_sub(self.ticks)
            .ok_or_else(overflow)?;
        self.sleep(Duration(delay))
    }
}
