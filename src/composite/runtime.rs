// Shared by standalone native programs.
fn checked_sum(row: &[i64]) -> Option<i64> {
    row.iter().copied().try_fold(0i64, i64::checked_add)
}
fn rolling(x: &[i64], w: usize) -> impl Iterator<Item = i64> + '_ {
    let mut total = 0i64;
    x.windows(w).enumerate().map(move |(i, row)| {
        total = if i == 0 {
            row.iter().copied().fold(0i64, i64::wrapping_add)
        } else {
            total.wrapping_sub(x[i - 1]).wrapping_add(row[w - 1])
        };
        total
    })
}
fn rolling_map(n: usize, w: usize, at: impl Fn(usize) -> i64) -> impl Iterator<Item = i64> {
    let mut total = (0..w.min(n)).map(&at).fold(0i64, i64::wrapping_add);
    std::iter::once(total)
        .take((n >= w) as usize)
        .chain((w..n).map(move |i| {
            total = total.wrapping_sub(at(i - w)).wrapping_add(at(i));
            total
        }))
}
fn magnitude(x: &[i64]) -> u128 {
    x.iter().map(|v| v.unsigned_abs()).max().unwrap_or(0).max(1) as u128
}
fn select<const K: usize, const DESC: bool>(it: impl Iterator<Item = i64>) -> Option<[i64; K]> {
    let mut best = [if DESC { i64::MIN } else { i64::MAX }; K];
    let mut n = 0usize;
    for v in it {
        n += 1;
        if if DESC {
            v > best[K - 1]
        } else {
            v < best[K - 1]
        } {
            let i = best.partition_point(|&w| if DESC { w > v } else { w < v });
            best.copy_within(i..K - 1, i + 1);
            best[i] = v;
        }
    }
    (n >= K).then_some(best)
}
fn histogram(x: &[i64]) -> Vec<(i64, usize)> {
    let mut rows: Vec<(i64, usize)> = Vec::new();
    let lo = x.iter().copied().min().unwrap_or(0);
    let span = x.iter().copied().max().unwrap_or(0).abs_diff(lo);
    if span < 65536 && span <= x.len() as u64 {
        let mut slots = vec![usize::MAX; span as usize + 1];
        for &v in x {
            let at = &mut slots[(v - lo) as usize];
            if *at == usize::MAX {
                *at = rows.len();
                rows.push((v, 0));
            }
            rows[*at].1 += 1;
        }
    } else {
        let mut slots = std::collections::HashMap::new();
        for &v in x {
            let i = *slots.entry(v).or_insert_with(|| {
                rows.push((v, 0));
                rows.len() - 1
            });
            rows[i].1 += 1;
        }
    }
    rows
}

// A compact key set is sufficient when no consumer observes a rank or count.
fn cardinality(x: &[i64]) -> i64 {
    let lo = x.iter().copied().min().unwrap_or(0);
    let hi = x.iter().copied().max().unwrap_or(0);
    if hi.abs_diff(lo) < 64 {
        x.iter()
            .fold(0u64, |s, &v| s | (1u64 << (v - lo)))
            .count_ones() as i64
    } else {
        histogram(x).len() as i64
    }
}
