//! Exact rank intervals. They hold for any distribution of independent runs,
//! so occasional slow runs need no special treatment.

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize)]
pub struct Interval {
    pub value: f64,
    pub low: f64,
    pub high: f64,
}

/// The fewest runs for which a 95% interval on the median exists.
pub const FEWEST_RUNS: usize = 6;

pub fn median(sorted: &[f64]) -> f64 {
    let half = sorted.len() / 2;
    if sorted.len() % 2 == 1 {
        sorted[half]
    } else {
        (sorted[half - 1] + sorted[half]) / 2.0
    }
}

/// The median of `runs` and the narrowest pair of runs around it that covers
/// the true median with probability at least 95%.
pub fn median_interval(runs: &[f64]) -> Interval {
    let mut sorted = runs.to_vec();
    sorted.sort_by(f64::total_cmp);
    // How many runs fall below the true median is Binomial(n, 1/2).
    let mut heads = vec![1.0];
    for _ in runs {
        heads = spread(&heads, 1);
        heads.iter_mut().for_each(|p| *p /= 2.0);
    }
    between(&sorted, &heads, 0.05)
}

/// How many times as long `new` takes as `old`, with a 99% interval: the
/// Hodges–Lehmann estimate and Mann–Whitney interval of the ratio.
pub fn ratio_interval(new: &[f64], old: &[f64]) -> Interval {
    let mut ratios: Vec<f64> = new
        .iter()
        .flat_map(|new| old.iter().map(move |old| new / old))
        .collect();
    ratios.sort_by(f64::total_cmp);
    between(&ratios, &pairs_below(new.len(), old.len()), 0.01)
}

/// Drop as many values from each end as leaves at most `miss` probability
/// outside, given the distribution of how many lie below the true value.
fn between(sorted: &[f64], below: &[f64], miss: f64) -> Interval {
    let mut drop = 0;
    let mut tail = below[0];
    while tail * 2.0 <= miss {
        drop += 1;
        tail += below[drop];
    }
    // With too few runs even the full range misses more often than asked.
    let at = drop.saturating_sub(1);
    Interval {
        value: median(sorted),
        low: sorted[at],
        high: sorted[sorted.len() - 1 - at],
    }
}

/// The distribution of the Mann–Whitney count when nothing changed: how many
/// of the `n × m` pairs have the new run below the old one.
fn pairs_below(n: usize, m: usize) -> Vec<f64> {
    // Its generating function is the Gaussian binomial coefficient, the
    // product of (1 - x^(m+i)) / (1 - x^i) for i from 1 to n.
    let mut counts = vec![0.0; n * m + 1];
    counts[0] = 1.0;
    for i in 1..=n {
        for at in (m + i..counts.len()).rev() {
            counts[at] -= counts[at - m - i];
        }
        for at in i..counts.len() {
            counts[at] += counts[at - i];
        }
    }
    let total: f64 = counts.iter().sum();
    counts.iter().map(|count| count / total).collect()
}

fn spread(counts: &[f64], by: usize) -> Vec<f64> {
    let mut next = counts.to_vec();
    next.resize(counts.len() + by, 0.0);
    for (at, count) in counts.iter().enumerate() {
        next[at + by] += count;
    }
    next
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_distributions() {
        // For three and two runs: 1, 1, 2, 2, 2, 1, 1 of 10 arrangements.
        let expected = [1., 1., 2., 2., 2., 1., 1.].map(|c| c / 10.0);
        assert_eq!(pairs_below(3, 2), expected);
        let tail: f64 = pairs_below(10, 10)[..=16].iter().sum();
        assert!(tail * 2.0 <= 0.01, "{tail}"); // The published 1% bound is 16.
        let tail: f64 = pairs_below(10, 10)[..=17].iter().sum();
        assert!(tail * 2.0 > 0.01, "{tail}");
    }

    #[test]
    fn ten_runs_keep_the_second_and_ninth() {
        let runs: Vec<f64> = (1..=10).map(f64::from).collect();
        let found = median_interval(&runs);
        assert_eq!((found.low, found.value, found.high), (2.0, 5.5, 9.0));
        let six = median_interval(&runs[..FEWEST_RUNS]);
        assert_eq!((six.low, six.high), (1.0, 6.0));
    }

    /// Count how often the intervals miss, on skewed runs with outliers.
    #[test]
    fn intervals_miss_as_rarely_as_they_claim() {
        let mut state = 7u64;
        let mut uniform = || {
            state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut z = state;
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            ((z ^ (z >> 31)) >> 11) as f64 / (1u64 << 53) as f64
        };
        let mut run = || 100.0 + 5.0 * -(1.0 - uniform()).ln();
        let median = 100.0 + 5.0 * 2f64.ln();
        let (mut outside, mut false_alarms, mut missed) = (0, 0, 0);
        for _ in 0..4000 {
            let old: Vec<f64> = (0..10).map(|_| run()).collect();
            let new: Vec<f64> = (0..10).map(|_| run()).collect();
            let slow: Vec<f64> = new.iter().map(|x| x * 1.2).collect();
            let found = median_interval(&old);
            outside += usize::from(found.low > median || found.high < median);
            let same = ratio_interval(&new, &old);
            false_alarms += usize::from(same.low > 1.0 || same.high < 1.0);
            missed += usize::from(ratio_interval(&slow, &old).low <= 1.0);
        }
        assert!(outside < 4000 * 3 / 100, "{outside}"); // 2.1% expected
        assert!(false_alarms < 4000 * 15 / 1000, "{false_alarms}"); // 0.9%
        assert!(missed < 400, "{missed}");
    }
}
