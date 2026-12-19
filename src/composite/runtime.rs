// Shared by standalone native programs.
fn compact_positive(xs: &[i64]) -> Vec<i64> {
    #[cfg(target_arch = "x86_64")]
    if xs.len() >= 128 && is_x86_feature_detected!("avx512f") {
        #[target_feature(enable = "avx512f")]
        fn compress(xs: &[i64]) -> Vec<i64> {
            use std::arch::x86_64::*;
            let mut out = Vec::<i64>::with_capacity(xs.len());
            let (rows, tail) = xs.as_chunks::<8>();
            for row in rows {
                let x = unsafe { _mm512_loadu_si512(row.as_ptr().cast()) };
                let mask = _mm512_cmpgt_epi64_mask(x, _mm512_setzero_si512());
                // At least eight free slots remain. Compress stores exactly
                // popcount(mask) contiguous values, preserving input order.
                unsafe {
                    _mm512_mask_compressstoreu_epi64(out.as_mut_ptr().add(out.len()), mask, x);
                    out.set_len(out.len() + mask.count_ones() as usize);
                }
            }
            out.extend(tail.iter().copied().filter(|&x| x > 0));
            out
        }
        return unsafe { compress(xs) };
    }
    xs.iter().copied().filter(|&x| x > 0).collect()
}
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
    // Shifting modulo 64 is injective on [-32,31]. OR is both a
    // vectorizable occupancy reduction and a range check on biased keys.
    let (mut high, mut bits) = (0u64, 0u64);
    for &v in x {
        let key = v.wrapping_add(32) as u64;
        high |= key;
        bits |= 1u64.wrapping_shl(key as u32);
    }
    if high < 64 {
        return bits.count_ones() as i64;
    }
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

// A word stores the count, inverted arrival order, and key. The low
// forty bits never change after insertion. Bounds are checked before
// using speculative buckets; signed outliers cannot escape via truncation.
fn packed<const DESC: bool>(
    values: impl DoubleEndedIterator<Item = i64>,
    len: usize,
) -> Option<Vec<i64>> {
    if len >= 1 << 24 {
        return None;
    }
    let mut table = [0u32; 256];
    let mut first = [0u32; 256];
    let mut high = 0u64;
    for (index, x) in values.rev().enumerate() {
        let key = x.wrapping_add(128) as u64;
        high |= key;
        let i = key as u8 as usize;
        table[i] += 1;
        // The last store in reverse order records the earliest occurrence.
        first[i] = index as u32;
    }
    if high >= 256 {
        return None;
    }
    let mut ranks = [0u64; 256];
    let mut n = 0;
    for (i, count) in table.into_iter().enumerate() {
        if count != 0 {
            let word = ((count as u64) << 40) | ((first[i] as u64) << 8) | i as u64;
            ranks[n] = if DESC { word } else { word ^ (!0u64 << 40) };
            n += 1;
        }
    }
    ranks[..n].sort_unstable_by(|a, b| b.cmp(a));
    Some(
        ranks[..n]
            .iter()
            .map(|&w| i64::from(w as u8) - 128)
            .collect(),
    )
}

fn adaptive_sort(xs: &[i64]) -> Vec<i64> {
    if xs.len() >= 512 {
        let lo = xs.iter().copied().min().unwrap();
        let span = xs.iter().copied().max().unwrap().abs_diff(lo);
        if span < xs.len() as u64 / 2 && span < 4096 {
            let mut counts = vec![0usize; span as usize + 1];
            for &x in xs {
                counts[(x - lo) as usize] += 1;
            }
            let mut sorted = Vec::with_capacity(xs.len());
            for (i, n) in counts.into_iter().enumerate() {
                sorted.resize(sorted.len() + n, lo + i as i64);
            }
            return sorted;
        }
    }
    let mut out = xs.to_vec();
    out.sort_unstable();
    out
}

fn blocked<const K: usize, const DESC: bool, const B: usize>(
    mut it: impl Iterator<Item = i64>,
) -> Option<[i64; K]> {
    let limit = if DESC { i64::MIN } else { i64::MAX };
    let mut best = [limit; K];
    let mut len = 0;
    let insert = |v: i64, a: &mut [i64; K]| {
        if if DESC { v > a[K - 1] } else { v < a[K - 1] } {
            let i = a.partition_point(|&w| if DESC { w > v } else { w < v });
            a.copy_within(i..K - 1, i + 1);
            a[i] = v;
        }
    };
    while it.size_hint().0 >= B {
        let mut buf = [limit; B];
        let mut extreme = limit;
        for v in &mut buf {
            *v = it.next()?;
            extreme = if DESC {
                extreme.max(*v)
            } else {
                extreme.min(*v)
            };
        }
        len += B;
        if if DESC {
            extreme > best[K - 1]
        } else {
            extreme < best[K - 1]
        } {
            for v in buf {
                insert(v, &mut best);
            }
        }
    }
    for v in it {
        insert(v, &mut best);
        len += 1;
    }
    (len >= K).then_some(best)
}
