//! Test-only access to the actual selected kernels, without formatting vectors.
use super::Program;
use crate::{Value, indexed};
use std::{fs, hint::black_box, io::Write, path::Path, time::Instant};

// SplitMix64, fixed mapping independent of the Rust rand crate and host word size.
struct Draw(u64);
impl Draw {
    fn pick(&mut self, n: u64) -> usize {
        self.0 = self.0.wrapping_add(0x9e3779b97f4a7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
        ((z ^ (z >> 31)) % n) as usize
    }
    fn input(&mut self, n: usize) -> Vec<i64> {
        (0..n).map(|_| self.pick(25) as i64 - 12).collect()
    }
}

// Alternate measurement order; median per call of seven fixed-size batches.
fn times<T: PartialEq + std::fmt::Debug>(
    a: impl Fn() -> T,
    b: impl Fn() -> T,
    reps: u128,
) -> (u128, u128) {
    assert_eq!(a(), b());
    fn measure<T>(f: &impl Fn() -> T, n: u128) -> u128 {
        let start = Instant::now();
        for _ in 0..n {
            black_box(f());
        }
        start.elapsed().as_nanos() / n
    }
    let mut x = [0; 7];
    let mut y = [0; 7];
    for i in 0..7 {
        if i % 2 == 0 {
            x[i] = measure(&a, reps);
            y[i] = measure(&b, reps);
        } else {
            y[i] = measure(&b, reps);
            x[i] = measure(&a, reps);
        }
    }
    x.sort_unstable();
    y.sort_unstable();
    (x[3], y[3])
}

#[derive(Clone, Copy)]
enum Step {
    Window(usize),
    Lag(usize),
    Abs,
}

// Rolling baseline with two reusable buffers. The generator limits the
// input to [-12,12] and at most four stages with amplification <= 25 each.
fn rolling(xs: &[i64], steps: &[Step]) -> Vec<i64> {
    assert!(xs.iter().all(|x| x.unsigned_abs() <= 12));
    let mut a = xs.to_vec();
    let mut b = Vec::with_capacity(a.len());
    for &s in steps {
        b.clear();
        match s {
            Step::Window(w) => {
                if a.len() < w {
                    return vec![];
                }
                let mut sum = a[..w].iter().sum::<i64>();
                b.push(sum);
                for (&old, &new) in a.iter().zip(&a[w..]) {
                    sum += new - old;
                    b.push(sum);
                }
            }
            Step::Lag(k) => b.extend(a.iter().skip(k).zip(&a).map(|(r, l)| r - l)),
            Step::Abs => {
                for x in &mut a {
                    *x = x.abs();
                }
                continue;
            }
        }
        std::mem::swap(&mut a, &mut b);
    }
    a
}

fn linear(id: usize, r: &mut Draw, out: &Path, log: &mut fs::File) {
    let mut steps = vec![];
    let mut src = "f(x) ← x".to_owned();
    for i in 0..2 + r.pick(3) {
        let w = 3 + r.pick(23);
        if i == 1 && id >= 16 {
            steps.push(Step::Abs);
            src.push_str(" → abs");
        }
        if i > 0 && r.pick(3) == 0 {
            steps.push(Step::Lag(w));
            src.push_str(&format!(" → lagDiff {w}"));
        } else {
            steps.push(Step::Window(w));
            src.push_str(&format!(" → windowSum {w}"));
        }
    }
    let p = Program::parse(&src).unwrap();
    let run = |xs: &[i64]| {
        if let Some(v) = p.window_kernel(xs) {
            return v;
        }
        let mut slots = p.graph.execute(xs.to_vec(), false).unwrap();
        let Value::Vector(v) = slots.pop().unwrap() else {
            unreachable!()
        };
        v
    };
    for n in [0, 1, 17, 63, 101, 257] {
        let xs = r.input(n);
        assert_eq!(p.reference(&xs), p.run(&xs), "{src}");
        assert_eq!(run(&xs), rolling(&xs, &steps), "{src}");
    }
    for x in [i64::MAX, i64::MIN] {
        let xs = vec![x; 128];
        assert_eq!(p.reference(&xs), p.run(&xs), "{src}");
    }
    let xs = r.input(8192);
    assert_eq!(p.run(&xs), p.reference(&xs), "{src}");
    let label = if p.window_kernel(&xs).is_some() {
        p.recurrences.as_ref().map_or_else(
            || p.regions.as_ref().unwrap().choice(xs.len()),
            |p| p.choice(xs.len()),
        )
    } else {
        "direct".into()
    };
    let (a, b) = times(
        || run(black_box(&xs)),
        || rolling(black_box(&xs), &steps),
        24,
    );
    let family = if id < 16 { "linear" } else { "barrier" };
    writeln!(log, "{id}\t{family}\t8192\t{label}\t{a}\t{b}\t{src}").unwrap();
    if label != "direct" {
        export(out, id, Program::algebra(&[p]));
    }
}

// Independent power identities: sum (x ± y)^k for k=1..4.
// Minus is invariant under translation. Each shifted value fits [-24,24].
fn powers(xs: &[i64], sign: i64, coeff: [i64; 4]) -> i64 {
    assert!(xs.len() <= 8192);
    let origin = if sign < 0 {
        xs.first().copied().unwrap_or(0)
    } else {
        0
    };
    let (mut a, mut b, mut c, mut d) = (0, 0, 0, 0);
    let k = 1 + sign;
    let cubic = coeff[2] * k != 0;
    let quartic = coeff[3] != 0;
    for &x in xs {
        let t = x.checked_sub(origin).unwrap();
        assert!(t.unsigned_abs() <= 24);
        let q = t * t;
        a += t;
        b += q;
        if cubic || quartic {
            c += q * t;
        }
        if quartic {
            d += q * q;
        }
    }
    let n = xs.len() as i64;
    coeff[0] * k * n * a
        + coeff[1] * 2 * (n * b + sign * a * a)
        + coeff[2] * k * (n * c + 3 * a * b)
        + coeff[3] * (2 * n * d + 8 * sign * a * c + 6 * b * b)
}

// Exact row-prefix extrema for sum x*y. Every term and every ordered
// partial sum fits iff these extrema fit (for the benchmark input sizes).
fn products(xs: &[i64]) -> Option<i64> {
    let (mut sum, mut lo, mut hi, mut peak) = (0i128, 0, 0, 0);
    for &x in xs {
        sum += x as i128;
        lo = lo.min(sum);
        hi = hi.max(sum);
        peak = peak.max((x as i128).abs());
    }
    i64::try_from(peak * peak).ok()?;
    let mut acc = 0i128;
    for &x in xs {
        i64::try_from(acc + x as i128 * lo).ok()?;
        i64::try_from(acc + x as i128 * hi).ok()?;
        acc += x as i128 * sum;
    }
    i64::try_from(acc).ok()
}

fn export(out: &Path, id: usize, proof: Result<String, String>) {
    match proof {
        Ok(code) => fs::write(out.join(format!("{id}.lean")), code).unwrap(),
        Err(e) => fs::write(out.join(format!("{id}.err")), e).unwrap(),
    }
}

fn polynomial(id: usize, r: &mut Draw, out: &Path, log: &mut fs::File) {
    let sign = if id < 32 { -1 } else { 1 };
    let product = id >= 40;
    let mut src = "f(x) ← ∑i,j ".to_owned();
    let mut coeff = [0i64; 4];
    let base = if sign < 0 {
        "(x[i]-x[j])"
    } else {
        "(x[i]+x[j])"
    };
    if product {
        src.push_str("x[i]*x[j]");
    } else {
        for j in 0..3 + r.pick(4) {
            let k = if j == 0 {
                2 + 2 * r.pick(2)
            } else {
                1 + r.pick(4)
            };
            let minus = j > 0 && r.pick(2) == 0;
            if j > 0 {
                src.push_str(if minus { " - " } else { " + " });
            }
            coeff[k - 1] += if minus { -1 } else { 1 };
            src.push_str(&vec![base; k].join("*"));
        }
    }
    let p = indexed::Program::parse(&src).unwrap();
    let plan = p.plan().unwrap();
    let mixed = Program::parse(&src).unwrap();
    let oracle = |xs: &[i64]| {
        if product {
            products(xs)
        } else {
            Some(powers(xs, sign, coeff))
        }
    };
    for n in [0, 1, 7, 32, 103] {
        let xs = r.input(n);
        assert_eq!(p.reference(&xs).unwrap()[0], oracle(&xs).unwrap(), "{src}");
        assert_eq!(mixed.run(&xs), mixed.reference(&xs), "{src}");
    }
    for xs in [
        vec![i64::MIN, i64::MAX],
        vec![i64::MAX; 3],
        vec![2_000_000_000; 4],
    ] {
        assert_eq!(p.run(&xs), p.reference(&xs), "{src}");
        assert_eq!(mixed.run(&xs), mixed.reference(&xs), "{src}");
    }
    let (family, xs) = if product {
        let v = 100_000_000 + r.pick(2_800_000_000) as i64;
        let mut xs = vec![v; 256];
        for x in xs.iter_mut().step_by(2) {
            *x = -v;
        }
        let mut grouped = xs.clone();
        grouped.sort_unstable();
        for input in [&xs, &grouped] {
            assert_eq!(p.run(input), p.reference(input));
            assert_eq!(p.reference(input).ok().map(|a| a[0]), products(input));
        }
        ("cancellation", xs)
    } else if sign < 0 {
        (
            "offset",
            r.input(8192)
                .into_iter()
                .map(|x| i64::MAX - 12 + x)
                .collect(),
        )
    } else {
        ("ordinary", r.input(8192))
    };
    let expected = oracle(&xs).unwrap();
    assert_eq!(
        mixed.run(&xs).unwrap(),
        format!("⟨result: {expected}⟩"),
        "{src}"
    );
    let label = plan.adaptive(&xs).map_or("direct".into(), |d| {
        format!("{:?}:{:?}", d.moments, d.accumulator)
    });
    let (a, b) = times(
        || {
            plan.adaptive(black_box(&xs))
                .map(|d| d.values[0])
                .unwrap_or_else(|_| p.reference(&xs).unwrap()[0])
        },
        || oracle(black_box(&xs)).unwrap(),
        if product { 2 } else { 24 },
    );
    writeln!(
        log,
        "{id}\t{family}\t{}\t{label}\t{a}\t{b}\t{src}",
        xs.len()
    )
    .unwrap();
    if label != "direct" {
        export(out, id, plan.lean());
    }
}

#[test]
#[ignore = "run with performance/discovery/run.py"]
fn seeded_trial() {
    let scratch = tempfile::tempdir().unwrap();
    let dir = std::env::var_os("TESSERA_DISCOVERY_DIR");
    let out = dir.as_deref().map_or(scratch.path(), Path::new);
    let mut rng = Draw(
        std::env::var("TESSERA_DISCOVERY_SEED")
            .unwrap_or_else(|_| "42".into())
            .parse()
            .unwrap(),
    );
    let mut log = fs::File::create(out.join("cases.tsv")).unwrap();
    for id in 0..48 {
        if id < 24 {
            linear(id, &mut rng, out, &mut log);
        } else {
            polynomial(id, &mut rng, out, &mut log);
        }
    }
}
