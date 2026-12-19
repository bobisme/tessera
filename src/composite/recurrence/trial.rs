use super::*;
use crate::composite::Program;
use std::{hint::black_box, time::Instant};

// Handwritten three-stage rolling sum. The same input envelope permits
// unchecked i64 arithmetic in every stage after removing the old value.
fn rolling(xs: &[i64]) -> Vec<i64> {
    assert!(
        xs.iter()
            .all(|x| x.unsigned_abs() <= i64::MAX as u64 / 31u64.pow(3))
    );
    let mut first = [0; 31];
    let mut second = [0; 31];
    let (mut a, mut b, mut c) = (0, 0, 0);
    let mut out = Vec::with_capacity(xs.len() - 90);
    for (i, &x) in xs.iter().enumerate() {
        if i >= 31 {
            a -= xs[i - 31];
        }
        a += x;
        let j = i % 31;
        b = b - first[j] + a;
        first[j] = a;
        c = c - second[j] + b;
        second[j] = b;
        if i >= 90 {
            out.push(c);
        }
    }
    out
}

fn median<T>(mut run: impl FnMut() -> T) -> u128 {
    black_box(run());
    let mut samples = [0; 11];
    for t in &mut samples {
        let start = Instant::now();
        black_box(run());
        *t = start.elapsed().as_nanos();
    }
    samples.sort_unstable();
    samples[5]
}

#[test]
#[ignore = "single-thread timing trial; use --release --nocapture"]
fn compare_rolling() {
    let p = Program::parse(include_str!("../../../examples/smooth.tes")).unwrap();
    let plans = p.recurrences.as_ref().unwrap();
    for n in [4096usize, 131072] {
        let xs = (0..n)
            .map(|i| (i * 7919 % 997) as i64 - 500)
            .collect::<Vec<_>>();
        let reference = || {
            plans
                .stages
                .iter()
                .fold(xs.clone(), |a, s| s.direct(&a).unwrap())
        };
        let derived = || plans.run(black_box(&xs)).unwrap();
        assert_eq!(derived(), reference());
        assert_eq!(derived(), rolling(&xs));
        let direct = median(reference);
        let sparse = median(derived);
        let rust = median(|| rolling(black_box(&xs)));
        let mut live = p.live(
            xs.clone(),
            Workload {
                reads: 1,
                edits: n,
                bytes: 16 * n,
            },
        );
        assert_eq!(live.recurrence(), Some((3, 4)));
        let mut pass = 0;
        let edits = median(|| {
            pass += 1;
            for j in 0..n {
                live.edit(j * 7919 % n, pass).unwrap();
            }
            black_box(&live);
        });
        assert_eq!(live.values(), p.reference(&vec![pass; n]));
        println!("n={n} direct={direct}ns derived={sparse}ns rolling={rust}ns {n} edits={edits}ns");
    }
}
