//! rustc --edition 2024 -O -Ctarget-cpu=native mechanisms.rs
use std::{hint::black_box as bb, sync::Arc, time::Instant};

fn compare<T: Eq + std::fmt::Debug>(
    case: &str,
    n: usize,
    expected: T,
    methods: &[(&str, &dyn Fn() -> T)],
) {
    for &(name, f) in methods {
        assert_eq!(f(), expected, "{case} {n} {name}");
    }
    for round in 0..12 {
        for i in 0..methods.len() {
            let (name, f) = methods[(i + round) % methods.len()];
            let start = Instant::now();
            let mut count = 0u64;
            loop {
                for _ in 0..32 {
                    bb(f());
                }
                count += 32;
                if start.elapsed().as_millis() >= 4 {
                    break;
                }
            }
            println!(
                "{case} {n} {round} {name} {:.3}",
                start.elapsed().as_nanos() as f64 / count as f64
            );
        }
    }
}

// Three live stages, each computed once. Fan-out retains stage one until
// stage three. A view of the result may escape; region must copy it out.
fn fill(x: &[i64], a: &mut [i64]) {
    for (v, &i) in a.iter_mut().zip(x) {
        *v = i + 3
    }
}
fn next(a: &[i64], b: &mut [i64]) {
    for (v, &i) in b.iter_mut().zip(a) {
        *v = i * i
    }
}
fn end(a: &[i64], b: &[i64], c: &mut [i64]) {
    for ((v, &i), &j) in c.iter_mut().zip(a).zip(b) {
        *v = i + j
    }
}
type Out = (i64, Option<Arc<Vec<i64>>>);
pub fn buffers(x: &[i64], mode: &str, escape: bool, fail: bool) -> Out {
    let n = x.len();
    if mode == "arc" {
        let mut a = Arc::new(vec![0; n]);
        fill(x, Arc::get_mut(&mut a).unwrap());
        let branch = a.clone();
        let mut b = Arc::new(vec![0; n]);
        next(&a, Arc::get_mut(&mut b).unwrap());
        drop(a);
        if fail {
            return (-1, None);
        }
        let mut c = Arc::new(vec![0; n]);
        end(&branch, &b, Arc::get_mut(&mut c).unwrap());
        return (c.iter().sum(), escape.then(|| c.clone()));
    }
    if mode == "region" {
        let mut arena = vec![0; 3 * n];
        let (a, rest) = arena.split_at_mut(n);
        let (b, c) = rest.split_at_mut(n);
        fill(x, a);
        next(a, b);
        if fail {
            return (-1, None);
        }
        end(a, b, c);
        return (c.iter().sum(), escape.then(|| Arc::new(c.to_vec())));
    }
    let mut a = vec![0; n];
    let mut b = vec![0; n];
    fill(x, &mut a);
    next(&a, &mut b);
    if fail {
        return (-1, None);
    }
    for (v, i) in b.iter_mut().zip(a) {
        *v += i
    }
    (b.iter().sum(), escape.then(|| Arc::new(b)))
}

#[inline(never)]
fn helper(xs: &[u8], unicode: bool) -> usize {
    xs.iter()
        .map(|&x| {
            if unicode {
                usize::from(x & 192 != 128)
            } else {
                (x as usize + 3) * 2
            }
        })
        .sum()
}
fn calls(xs: &[u8], chunk: usize, unicode: bool) -> usize {
    xs.chunks(chunk).map(|s| helper(s, unicode)).sum()
}
fn dynamic(x: &[i64], n: usize) -> Option<i64> {
    if n != x.len() || n > 16_777_216 {
        return None;
    }
    x.iter().try_fold(0i64, |s, i| s.checked_add(*i))
}
fn shape<const N: usize>() {
    let x = vec![2; N];
    assert_eq!(dynamic(&x, N + 1), None);
    assert_eq!(dynamic(&x, usize::MAX), None);
    compare(
        "shape",
        N,
        Some(2 * N as i64),
        &[
            ("dynamic", &|| dynamic(bb(x.as_slice()), bb(N))),
            ("fixed", &|| dynamic(bb(x.as_slice()), N)),
        ],
    );
}

// Return the step and lane. All products precede all additions in source.
type Checked = Result<i64, (u8, usize)>;
fn ordered(x: &[i64]) -> Checked {
    let mut acc = 0i64;
    let mut failed = None;
    for (i, v) in x.iter().enumerate() {
        let p = v.checked_mul(*v).ok_or((0, i))?;
        let (sum, bad) = acc.overflowing_add(p);
        if bad && failed.is_none() {
            failed = Some((1, i))
        }
        acc = sum;
    }
    failed.map_or(Ok(acc), Err)
}
fn replay(x: &[i64]) -> Checked {
    let mut acc = 0i64;
    for v in x {
        let Some(s) = v.checked_mul(*v).and_then(|p| acc.checked_add(p)) else {
            return ordered(x);
        };
        acc = s;
    }
    Ok(acc)
}
fn wide(x: &[i64]) -> Checked {
    // For squares all terms are nonnegative. Stop at the first bad
    // prefix and replay for graph priority, long before i128 overflow.
    let mut acc = 0i128;
    for &v in x {
        acc += v as i128 * v as i128;
        if acc > i64::MAX as i128 {
            return ordered(x);
        }
    }
    Ok(acc as i64)
}
fn guarded(x: &[i64]) -> Checked {
    let max = x.iter().map(|i| i.unsigned_abs()).max().unwrap_or(0) as u128;
    if (max * max).saturating_mul(x.len() as u128) > i64::MAX as u128 {
        return ordered(x);
    }
    Ok(x.iter().map(|&v| v * v).sum())
}
fn oracle(x: &[i64]) -> Checked {
    let p = x
        .iter()
        .enumerate()
        .map(|(i, v)| v.checked_mul(*v).ok_or((0, i)))
        .collect::<Result<Vec<_>, _>>()?;
    p.into_iter()
        .enumerate()
        .try_fold(0i64, |s, (i, v)| s.checked_add(v).ok_or((1, i)))
}
fn main() {
    println!("case size round mode ns");
    shape::<0>();
    shape::<8>();
    shape::<4093>();
    shape::<65536>();
    for n in [0, 8, 4093, 65536] {
        let x: Vec<i64> = (0..n).map(|i| (i % 97) as i64 - 48).collect();
        for (name, escape, fail) in [
            ("fanout", false, false),
            ("escape", true, false),
            ("failure", false, true),
        ] {
            let expected: Vec<_> = x.iter().map(|i| (i + 3) * (i + 3) + (i + 3)).collect();
            let expected = if fail {
                (-1, None)
            } else {
                (expected.iter().sum(), escape.then(|| Arc::new(expected)))
            };
            compare(
                name,
                n,
                expected,
                &[
                    ("arc", &|| buffers(bb(&x), "arc", escape, fail)),
                    ("region", &|| buffers(bb(&x), "region", escape, fail)),
                    ("reuse", &|| buffers(bb(&x), "reuse", escape, fail)),
                ],
            );
        }
        for unicode in [false, true] {
            let text = "λa猫🐈".repeat(n);
            let bytes = text.as_bytes();
            let expected = if unicode {
                text.chars().count()
            } else {
                bytes.iter().map(|&v| 2 * (v as usize + 3)).sum()
            };
            compare(
                if unicode { "unicode" } else { "collection" },
                bytes.len(),
                expected,
                &[
                    ("inline", &|| {
                        bb(bytes)
                            .iter()
                            .map(|&v| {
                                if unicode {
                                    usize::from(v & 192 != 128)
                                } else {
                                    2 * (v as usize + 3)
                                }
                            })
                            .sum()
                    }),
                    ("element", &|| calls(bb(bytes), 1, unicode)),
                    ("batch", &|| calls(bb(bytes), 256, unicode)),
                    ("whole", &|| helper(bb(bytes), unicode)),
                ],
            );
        }
        for name in ["safe", "early", "late", "priority", "accumulate"] {
            let mut v = x.clone();
            if n < 3 && name != "safe" {
                continue;
            }
            match name {
                "early" => v[0] = i64::MIN,
                "late" => v[n - 1] = i64::MAX,
                "priority" => {
                    v[..2].fill(3037000499);
                    v[n - 1] = i64::MAX
                }
                "accumulate" => v[..2].fill(3037000499),
                _ => (),
            }
            compare(
                name,
                n,
                oracle(&v),
                &[
                    ("ordered", &|| ordered(bb(&v))),
                    ("replay", &|| replay(bb(&v))),
                    ("wide", &|| wide(bb(&v))),
                    ("guard", &|| guarded(bb(&v))),
                ],
            );
        }
    }
    // A final widened sum alone would accept this input.
    assert_eq!(dynamic(&[i64::MAX, 1, -1], 3), None);
}
