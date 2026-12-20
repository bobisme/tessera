//! Analysis of device intervals on a shared timeline. Host enqueue durations
//! and elapsed measurements with no shared epoch are not device intervals.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Interval<'clock> {
    /// Identifies the device, epoch and tick unit within this inventory.
    pub clock: &'clock str,
    pub start: u64,
    pub end: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Activity {
    /// Ticks with at least one active operation.
    pub busy: u64,
    /// Ticks with at least two active operations, counted once even for three.
    pub overlap: u64,
}

/// Summarize half-open intervals from one comparable device clock.
/// Reject mixed/unknown clocks and reversed intervals.
pub fn activity(intervals: &[Interval<'_>]) -> Option<Activity> {
    let Some(first) = intervals.first() else {
        return Some(Activity::default());
    };
    let mut edges = Vec::new();
    for interval in intervals {
        if first.clock.is_empty() || interval.clock != first.clock || interval.end < interval.start
        {
            return None;
        }
        if interval.start < interval.end {
            edges.push((interval.start, true));
            edges.push((interval.end, false));
        }
    }
    edges.sort_unstable();
    let mut result = Activity::default();
    let mut active = 0usize;
    let mut previous = 0;
    for (tick, begin) in edges {
        let elapsed = tick - previous;
        if active > 0 {
            result.busy += elapsed;
        }
        if active > 1 {
            result.overlap += elapsed;
        }
        if begin {
            active += 1;
        } else {
            active -= 1;
        }
        previous = tick;
    }
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_clock_overlap() {
        let a = Interval {
            clock: "device0",
            start: 100,
            end: 120,
        };
        let b = Interval {
            start: 105,
            end: 112,
            ..a
        };
        assert_eq!([a.end - a.start, b.end - b.start], [20, 7]);
        assert_eq!(
            activity(&[a, b, b]),
            Some(Activity {
                busy: 20,
                overlap: 7,
            })
        );
        assert_eq!(
            activity(&[
                a,
                Interval {
                    start: 120,
                    end: 127,
                    ..a
                }
            ]),
            Some(Activity {
                busy: 27,
                overlap: 0
            })
        );
        assert_eq!(
            activity(&[
                a,
                Interval {
                    clock: "device1",
                    ..b
                }
            ]),
            None
        );
        assert_eq!(activity(&[Interval { end: 0, ..a }]), None);
    }
}
