//! Isolate the cost of retaining the first overflowing prefix for signed sums.
use std::{hint::black_box as bb, time::Instant};
type Answer = Result<i64, usize>;
fn checked(xs: &[i64]) -> Answer {
    xs.iter()
        .enumerate()
        .try_fold(0i64, |s, (i, v)| s.checked_add(*v).ok_or(i))
}
fn status(xs: &[i64]) -> Answer {
    let mut total = 0i64;
    let mut first = usize::MAX;
    for (i, &v) in xs.iter().enumerate() {
        let (next, bad) = total.overflowing_add(v);
        if bad {
            first = first.min(i)
        }
        total = next;
    }
    if first == usize::MAX {
        Ok(total)
    } else {
        Err(first)
    }
}
fn wide(xs: &[i64]) -> Answer {
    let mut total = 0i128;
    for (i, &v) in xs.iter().enumerate() {
        total += v as i128;
        if i64::try_from(total).is_err() {
            return Err(i);
        }
    }
    Ok(total as i64)
}
fn guarded(xs: &[i64]) -> Answer {
    let max = xs
        .iter()
        .map(|v| v.unsigned_abs())
        .max()
        .unwrap_or_default();
    if (max as u128) * (xs.len() as u128) > i64::MAX as u128 {
        return checked(xs);
    }
    Ok(xs.iter().sum())
}
fn replay(xs: &[i64]) -> Answer {
    let mut total = 0i64;
    let mut bad = false;
    for &v in xs {
        let (next, overflow) = total.overflowing_add(v);
        total = next;
        bad |= overflow;
    }
    if bad { checked(xs) } else { Ok(total) }
}
fn main() {
    let methods: [(&str, fn(&[i64]) -> Answer); 5] = [
        ("checked", checked),
        ("status", status),
        ("guard", guarded),
        ("wide", wide),
        ("replay", replay),
    ];
    let values = [i64::MIN, -1, 0, 1, i64::MAX];
    for mut code in 0..5usize.pow(6) {
        let xs: [i64; 6] = std::array::from_fn(|_| {
            let i = code % 5;
            code /= 5;
            values[i]
        });
        for (_, f) in methods {
            assert_eq!(f(&xs), wide(&xs))
        }
    }
    println!("case size round mode ns");
    for n in [4093, 65536] {
        for case in ["safe", "cancel", "late", "early", "extreme"] {
            let mut x = vec![1i64; n];
            match case {
                "cancel" => x[..3].copy_from_slice(&[i64::MAX, 1, -1]),
                "late" => x[n - 1] = i64::MAX,
                "early" => x[..2].copy_from_slice(&[i64::MIN, -1]),
                "extreme" => x[..2].copy_from_slice(&[i64::MAX, -i64::MAX]),
                _ => (),
            }
            for round in 0..12 {
                for i in 0..methods.len() {
                    let (mode, f) = methods[(round + i) % methods.len()];
                    assert_eq!(f(&x), wide(&x));
                    let start = Instant::now();
                    let mut count = 0u64;
                    loop {
                        for _ in 0..16 {
                            let _ = bb(f(bb(&x)));
                        }
                        count += 16;
                        if start.elapsed().as_millis() >= 10 {
                            break;
                        }
                    }
                    println!(
                        "{case} {n} {round} {mode} {:.3}",
                        start.elapsed().as_nanos() as f64 / count as f64
                    );
                }
            }
        }
    }
}
