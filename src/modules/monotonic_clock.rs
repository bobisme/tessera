//! The system's monotonic clock, counted from its first reading. The
//! interpreter, stock programs and the packaged launcher read it and wait for
//! it here, so that they agree on its range and on every failure. A simulated
//! clock never does.
use std::time::{Duration, Instant};

/// Why the clock has no answer. The packaged launcher numbers its messages in
/// this order.
#[derive(Clone, Copy)]
pub(crate) enum Fault {
    /// More nanoseconds than `i64` holds.
    Overflow,
    /// The system reported an earlier time than before.
    Regressed,
}

#[derive(Default)]
pub(crate) struct MonotonicClock {
    origin: Option<Instant>,
    last: Option<Instant>,
}

impl MonotonicClock {
    pub(crate) fn now(&mut self) -> Result<i64, Fault> {
        let now = Instant::now();
        if self.last.is_some_and(|last| now < last) {
            return Err(Fault::Regressed);
        }
        let origin = *self.origin.get_or_insert(now);
        let elapsed = now.duration_since(origin).as_nanos();
        let elapsed = i64::try_from(elapsed).map_err(|_| Fault::Overflow)?;
        self.last = Some(now);
        Ok(elapsed)
    }

    /// Wait until the clock reads at least `target`, and not at all if it
    /// already does. `wait` sleeps that long, or returns false to end early.
    pub(crate) fn sleep_until(
        &mut self,
        target: i64,
        wait: impl Fn(Duration) -> bool,
    ) -> Result<(), Fault> {
        loop {
            let now = self.now()?;
            if now >= target {
                return Ok(());
            }
            // Never negative: `now` is not, and `target` is later.
            if !wait(Duration::from_nanos((target - now) as u64)) {
                return Ok(());
            }
        }
    }
}
