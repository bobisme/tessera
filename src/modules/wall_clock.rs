//! The system's wall clock. The interpreter, stock programs and the packaged
//! launcher read it here, so that they agree on the range and on times before
//! 1970. A simulated clock never does.
use std::time::{SystemTime, UNIX_EPOCH};

/// Nanoseconds since the Unix epoch, unless they are outside `i64`.
pub(crate) fn unix_nanos() -> Option<i64> {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(after) => i64::try_from(after.as_nanos()).ok(),
        // The largest `Duration` has fewer than 95 bits of nanoseconds.
        Err(before) => i64::try_from(-(before.duration().as_nanos() as i128)).ok(),
    }
}
