//! Count positive rows and sum their values by key. The generator supplies
//! the key domain. Keep a separate dense/bitset vs hash decision for DISTINCT.
use super::{Instant, black_box, sample};
use std::collections::{HashMap, HashSet};

type Row = (u32, i64, i64);
struct Data {
    keys: Vec<u32>,
    amounts: Vec<i64>,
    span: usize,
}
impl Data {
    fn new(n: usize, bits: u32, seed: u64) -> Self {
        assert!((1..=32).contains(&bits) && n <= 1 << 24);
        let keys = (0..n as u64)
            .map(|i| {
                let x = (i + seed).wrapping_mul(0x9e3779b97f4a7c15);
                ((x ^ (x >> 29)) >> (64 - bits)) as u32
            })
            .collect();
        let amounts = (0..n as i64).map(|i| (73 * i) % 257 - 128).collect();
        Self {
            keys,
            amounts,
            span: 1usize << bits,
        }
    }
    fn rows(&self) -> impl Iterator<Item = (u32, i64)> + '_ {
        self.keys
            .iter()
            .copied()
            .zip(self.amounts.iter().copied())
            .filter(|&(_, x)| x > 0)
    }
    fn hash(&self) -> Vec<Row> {
        let mut groups = HashMap::<u32, (i64, i64)>::new();
        for (k, x) in self.rows() {
            let entry = groups.entry(k).or_default();
            entry.0 += 1;
            entry.1 += x;
        }
        groups.into_iter().map(|(k, (c, s))| (k, c, s)).collect()
    }
    fn dense(&self) -> Vec<Row> {
        assert!(self.span <= 1 << 22);
        let mut table = vec![(0i64, 0i64); self.span];
        for (k, x) in self.rows() {
            let entry = &mut table[k as usize];
            entry.0 += 1;
            entry.1 += x;
        }
        table
            .into_iter()
            .enumerate()
            .filter(|(_, v)| v.0 > 0)
            .map(|(k, (c, s))| (k as u32, c, s))
            .collect()
    }
    fn distinct(&self, bits: bool) -> usize {
        if !bits {
            return self.keys.iter().copied().collect::<HashSet<_>>().len();
        }
        assert!(self.span <= 1 << 26);
        let mut set = vec![0u64; self.span.div_ceil(64)];
        for &k in &self.keys {
            set[k as usize / 64] |= 1 << (k % 64);
        }
        set.iter().map(|x| x.count_ones() as usize).sum()
    }
}

// Fit with one independent batch per (row count, key width). Include the
// cost of initializing and emitting the result. Use no timing from test data.
fn calibrate<T>(mut run: impl FnMut(bool) -> T) -> [u128; 2] {
    let mut times = [[0; 5]; 2];
    for rep in 0..6 {
        for flag in [rep % 2 == 0, rep % 2 != 0] {
            let start = Instant::now();
            black_box(run(flag));
            if rep > 0 {
                times[flag as usize][rep - 1] = start.elapsed().as_nanos();
            }
        }
    }
    for row in &mut times {
        row.sort_unstable();
    }
    [times[0][2], times[1][2]]
}

// Fit fixed cost + cost per domain slot. Hold out both size and key
// distribution within the domain, and report regret against timed choices.
fn predict() {
    let n = 65536;
    let train = |bits| {
        let d = Data::new(n, bits, 1234567);
        calibrate(|dense| if dense { d.dense() } else { d.hash() })
    };
    let start = Instant::now();
    let lo = train(16);
    let hi = train(22);
    eprintln!("fit: {lo:?} {hi:?} ns in {:?}", start.elapsed());
    for bits in 17..=21 {
        let weight = ((1usize << bits) - 65536) as f64 / ((1usize << 22) - 65536) as f64;
        let price = |i: usize| lo[i] as f64 * (1. - weight) + hi[i] as f64 * weight;
        let choice = usize::from(price(1) < price(0));
        for skew in [false, true] {
            let mut data = Data::new(n, bits, 0);
            if skew {
                for (i, k) in data.keys.iter_mut().enumerate() {
                    if i % 16 != 0 {
                        *k %= 16;
                    }
                }
            }
            let actual = calibrate(|dense| if dense { data.dense() } else { data.hash() });
            let mut hash = data.hash();
            hash.sort_unstable();
            assert_eq!(hash, data.dense());
            eprintln!(
                "predict {bits} skew={skew} dense={} actual={actual:?} regret={:.2}x",
                choice == 1,
                actual[choice] as f64 / *actual.iter().min().unwrap() as f64
            );
        }
    }
}

pub fn run() {
    predict();
    for n in [0, 1, 19, 513] {
        for bits in [1, 3, 8, 14] {
            let data = Data::new(n, bits, 83);
            let mut hash = data.hash();
            hash.sort_unstable();
            assert_eq!(data.dense(), hash);
            assert_eq!(data.distinct(true), data.distinct(false));
        }
    }
    for (n, bits) in [
        (1 << 16, 8),
        (1 << 16, 16),
        (1 << 16, 20),
        (1 << 16, 22),
        (1 << 16, 26),
        (1 << 16, 32),
        (1 << 20, 8),
        (1 << 20, 16),
        (1 << 20, 32),
    ] {
        let train = Data::new(n, bits, 1234567);
        let data = Data::new(n, bits, 0);
        let start = Instant::now();
        let wins = |[hash, compact]: [u128; 2]| compact < hash;
        let dense = bits <= 22 && wins(calibrate(|d| if d { train.dense() } else { train.hash() }));
        let bitmap = bits <= 26 && wins(calibrate(|b| train.distinct(b)));
        eprintln!(
            "n={n} bits={bits} dense={dense} bitset={bitmap} calibration {:?}",
            start.elapsed()
        );
        let mut expected = data.hash();
        expected.sort_unstable();
        if bits <= 22 {
            assert_eq!(data.dense(), expected);
            sample(&format!("group.{bits}.dense"), n, || {
                black_box(&data).dense()
            });
        }
        sample(&format!("group.{bits}.hash"), n, || black_box(&data).hash());
        if bits <= 26 {
            assert_eq!(data.distinct(true), data.distinct(false));
            sample(&format!("distinct.{bits}.bits"), n, || {
                black_box(&data).distinct(true)
            });
        }
        sample(&format!("distinct.{bits}.hash"), n, || {
            black_box(&data).distinct(false)
        });
        let mut actual = if dense { data.dense() } else { data.hash() };
        actual.sort_unstable();
        assert_eq!(actual, expected);
        assert_eq!(data.distinct(bitmap), data.distinct(false));
    }
}

pub fn export() {
    for bits in [8, 16, 32] {
        let data = Data::new(1 << 20, bits, 0);
        let mut rows = if bits <= 22 {
            data.dense()
        } else {
            data.hash()
        };
        rows.sort_unstable();
        for (k, c, s) in rows {
            println!("{bits} {k} {c} {s}");
        }
    }
}
