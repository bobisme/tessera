use std::{hint::black_box, time::Instant};
pub fn input(name: &str, n: usize) -> Vec<i64> {
    let mut s = 17u64;
    (0..n)
        .map(|i| {
            s = s.wrapping_mul(6364136223846793005).wrapping_add(1);
            if name.starts_with("sparse_") && i % 13 != 0 {
                0
            } else {
                (s >> 48) as i64 % 63 - 31
            }
        })
        .collect()
}
fn diff(x: &[i64], k: usize) -> impl Iterator<Item = i64> {
    x[k..].iter().zip(x).map(|(a, b)| a - b)
}
fn scan(x: &[i64]) -> impl Iterator<Item = i64> {
    x.iter().scan(0, |s, v| {
        *s += v;
        Some(*s)
    })
}
fn rolling(x: &[i64], k: usize) -> impl Iterator<Item = i64> {
    let mut s = x[..k].iter().sum::<i64>();
    std::iter::once(s).chain(diff(x, k).map(move |d| {
        s += d;
        s
    }))
}
fn rows(x: &[i64]) -> impl Iterator<Item = i64> {
    x.as_chunks::<64>().0.iter().map(|r| r.iter().sum())
}
fn energy(x: impl Iterator<Item = i64>) -> i64 {
    x.map(|v| v * v).sum()
}
fn spread(x: impl Iterator<Item = i64>) -> i64 {
    let (n, s, q) = x.fold((0, 0, 0), |(n, s, q), v| (n + 1, s + v, q + v * v));
    2 * (n * q - s * s)
}
fn pos(x: &[i64]) -> Vec<i64> {
    x.iter().copied().filter(|&v| v > 0).collect()
}
fn variance(x: &[i64]) -> f64 {
    let m = x.iter().sum::<i64>() as f64 / x.len() as f64;
    x.iter().map(|&v| (v as f64 - m).powi(2)).sum::<f64>() / x.len() as f64
}
fn low(x: impl Iterator<Item = i64>, k: usize) -> Vec<i64> {
    let mut a = vec![i64::MAX; k];
    for v in x {
        if v < a[k - 1] {
            let i = a.partition_point(|&w| w < v);
            a.copy_within(i..k - 1, i + 1);
            a[i] = v;
        }
    }
    a
}
fn best(x: impl Iterator<Item = i64>, k: usize) -> Vec<i64> {
    low(x.map(|v| -v), k).into_iter().map(|v| -v).collect()
}
fn nearest(x: &[i64]) -> Vec<i64> {
    let mut v = x.to_vec();
    v.sort_unstable();
    low(diff(&v, 1).filter(|&d| d > 0), 6)
}
fn distinct(x: &[i64]) -> u32 {
    x.iter()
        .fold(0u64, |s, &v| s | (1 << (v + 31)))
        .count_ones()
}
fn freq(x: &[i64], desc: bool, k: usize) -> Vec<i64> {
    let mut counts = [0usize; 125];
    let mut keys = vec![];
    for &v in x {
        let c = &mut counts[(v + 62) as usize];
        if *c == 0 {
            keys.push(v);
        }
        *c += 1;
    }
    keys.sort_by_key(|v| {
        let n = counts[(*v + 62) as usize];
        if desc { usize::MAX - n } else { n }
    });
    keys.truncate(k);
    keys
}
fn batch(f: impl Fn() -> String) -> f64 {
    let now = Instant::now();
    let mut reps = 0;
    loop {
        for _ in 0..32 {
            black_box(f());
        }
        reps += 32;
        if now.elapsed().as_millis() >= 5 {
            break;
        }
    }
    now.elapsed().as_secs_f64() * 1e6 / reps as f64
}
fn trial(
    name: &str,
    rust: fn(&[i64]) -> String,
    native: fn(&[i64]) -> Option<String>,
    small: &str,
) -> bool {
    let xs = input(name, 4096);
    assert_eq!(rust(&xs[..512]), small, "direct {name}");
    assert_eq!(native(&xs[..512]).as_deref(), Some(small), "{name}");
    assert_eq!(native(&xs).unwrap(), rust(&xs), "{name}");
    let mut r = [0.; 9];
    let mut t = [0.; 9];
    for i in 0..9 {
        for j in 0..2 {
            if (i + j) % 2 == 0 {
                r[i] = batch(|| rust(black_box(&xs)))
            } else {
                t[i] = batch(|| native(black_box(&xs)).unwrap())
            }
        }
    }
    r.sort_by(f64::total_cmp);
    t.sort_by(f64::total_cmp);
    let ratio = t[4] / r[4];
    println!(
        "{name}\t{:.4}\t{:.4}\t{ratio:.3}\t{}",
        r[4],
        t[4],
        if ratio <= 2. { "pass" } else { "slow" }
    );
    ratio <= 2.
}
