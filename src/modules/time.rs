//! Signed time values and explicitly bound clock implementations.
use super::{ClockDomain, Duration, Instant, Timestamp};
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
        let nanos = u64::try_from(self.0).map_err(|_| invalid("sleep duration is negative"))?;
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
        if rules != "fixed-offset-v1" {
            return Err(invalid("unsupported date rules; expected fixed-offset-v1"));
        }
        let (offset, suffix) = match zone.as_bytes() {
            b"UTC" => (0, "Z"),
            [sign @ (b'+' | b'-'), h1, h2, b':', m1, m2]
                if [h1, h2, m1, m2].into_iter().all(u8::is_ascii_digit) =>
            {
                let hour = (h1 - b'0') * 10 + (h2 - b'0');
                let minute = (m1 - b'0') * 10 + (m2 - b'0');
                if hour > 23 || minute > 59 || zone == "-00:00" {
                    return Err(invalid("invalid fixed UTC offset"));
                }
                let offset = i64::from(hour) * 3600 + i64::from(minute) * 60;
                (if *sign == b'-' { -offset } else { offset }, zone)
            }
            _ => return Err(invalid("expected UTC or a fixed zone ±HH:MM")),
        };
        let seconds = self.0.div_euclid(SECOND) + offset;
        let nanos = self.0.rem_euclid(SECOND);
        let (year, month, day) = civil_date(seconds.div_euclid(86_400));
        let day_seconds = seconds.rem_euclid(86_400);
        let (hour, minute, second) = (day_seconds / 3600, day_seconds / 60 % 60, day_seconds % 60);
        Ok(format!(
            "{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{nanos:09}{suffix}"
        ))
    }
}

fn civil_date(mut days: i64) -> (i64, usize, i64) {
    fn leap(year: i64) -> bool {
        year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
    }
    fn year_days(year: i64) -> i64 {
        365 + i64::from(leap(year))
    }
    // Signed nanoseconds restrict the search to fewer than 300 years on
    // either side of the epoch, including after applying a zone offset.
    let mut year = 1970;
    while days < 0 {
        year -= 1;
        days += year_days(year);
    }
    while days >= year_days(year) {
        days -= year_days(year);
        year += 1;
    }
    let months = [
        31,
        28 + i64::from(leap(year)),
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    for (index, len) in months.into_iter().enumerate() {
        if days < len {
            return (year, index + 1, days + 1);
        }
        days -= len;
    }
    unreachable!("day is within the selected year")
}

/// Also reported by the packaged launcher.
pub(crate) const OVERFLOW: &str = "signed time nanoseconds overflow";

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

fn nanos(value: time::Duration) -> i128 {
    // The maximum std Duration fits in i128 nanoseconds.
    i128::from(value.as_secs()) * i128::from(SECOND) + i128::from(value.subsec_nanos())
}

#[derive(Default)]
pub(crate) struct SystemClock {
    domain: ClockDomain,
    origin: Option<time::Instant>,
    last: Option<time::Instant>,
}

impl SystemClock {
    pub(crate) fn monotonic_now(&mut self) -> Result<Instant, ExecutionFailure> {
        let now = time::Instant::now();
        if self.last.is_some_and(|last| now < last) {
            return Err(ExecutionFailure::new(
                FailureClass::HostAbort,
                "time.monotonic",
                "system monotonic clock regressed",
            ));
        }
        let origin = *self.origin.get_or_insert(now);
        let elapsed = i64::try_from(nanos(now.duration_since(origin))).map_err(|_| overflow())?;
        self.last = Some(now);
        Ok(self.domain.instant(elapsed))
    }

    pub(crate) fn wall_now() -> Result<Timestamp, ExecutionFailure> {
        super::wall_clock::unix_nanos()
            .map(Timestamp)
            .ok_or_else(overflow)
    }

    /// Return early only if a signal ends the wait.
    pub(crate) fn sleep_until(&mut self, deadline: &Instant) -> Result<(), ExecutionFailure> {
        let target = self.domain.ticks(deadline)?;
        loop {
            let now = self.monotonic_now()?.nanos;
            if now >= target || stop::interrupted() {
                return Ok(());
            }
            let delay = target.checked_sub(now).map(Duration).ok_or_else(overflow)?;
            stop::sleep(delay.for_sleep()?);
        }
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
