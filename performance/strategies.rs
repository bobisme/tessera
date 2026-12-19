use super::*;

// Only valid for nonnegative contributions: a chunk sum that overflows
// implies the full sum must overflow. Keep diagnostics on the reference path.
fn chunks(xs: &[i64], workers: usize) -> Option<i64> {
    let local = |part: &[i64]| {
        part.chunks(4096).try_fold(0i64, |sum, block| {
            let (s,) = energy_guard(block).or_else(|| energy(block))?;
            sum.checked_add(s)
        })
    };
    if workers == 1 || xs.is_empty() {
        return local(xs);
    }
    std::thread::scope(|scope| {
        let handles: Vec<_> = xs
            .chunks(xs.len().div_ceil(workers))
            .map(|part| scope.spawn(move || local(part)))
            .collect();
        handles
            .into_iter()
            .try_fold(0i64, |sum, h| sum.checked_add(h.join().unwrap()?))
    })
}

pub fn parallel() {
    for n in [4096, 1 << 20, 1 << 23] {
        let mut xs: Vec<i64> = (0..n).map(|i| ((i * 73) % 256) as i64 - 127).collect();
        for workers in [1, 2, 4, 8] {
            assert_eq!(chunks(&xs, workers), energy_rust(&xs));
            sample(&format!("energy.blocked.{workers}"), n, || {
                chunks(black_box(&xs), workers)
            });
        }
        xs[n - 1] = 1 << 31;
        assert_eq!(chunks(&xs, 4), energy_rust(&xs));
        xs[0] = 1 << 31;
        assert_eq!(chunks(&xs, 4), None);
    }
}

// Plain integer sort → strict take. Equal keys are indistinguishable here.
// These alternatives are NOT interchangeable for stable frequency ranking.
#[derive(Clone, Copy, Debug)]
enum Plan {
    Sort,
    Insert,
    Partition,
    Reuse,
    Adaptive,
}
const PLANS: [Plan; 5] = [
    Plan::Sort,
    Plan::Insert,
    Plan::Partition,
    Plan::Reuse,
    Plan::Adaptive,
];

impl Plan {
    fn run(self, xs: &[i64], k: usize, scratch: &mut Vec<i64>) -> Option<Vec<i64>> {
        if k > xs.len() {
            return None;
        }
        if k == 0 {
            return Some(Vec::new());
        }
        match self {
            Self::Sort => {
                let mut sorted = xs.to_vec();
                sorted.sort();
                Some(sorted[..k].to_vec())
            }
            Self::Insert | Self::Adaptive => {
                // Limit work on ordered or nearly ordered input. Each update
                // moves at most k slots. Restart from the unchanged input.
                // A small k still pays a branch and a shift on each insert.
                let mut budget = (xs.len().saturating_mul(2) / k).min(xs.len() / 64);
                if matches!(self, Self::Adaptive) && budget < k {
                    return Self::Partition.run(xs, k, scratch);
                }
                let mut best = Vec::with_capacity(k);
                for &x in xs.iter().rev() {
                    if best.len() == k && x >= best[k - 1] {
                        continue;
                    }
                    if matches!(self, Self::Adaptive) {
                        if budget == 0 {
                            return Self::Partition.run(xs, k, scratch);
                        }
                        budget -= 1;
                    }
                    let i = best.partition_point(|&y| y < x);
                    if best.len() == k {
                        best.pop();
                    }
                    best.insert(i, x);
                }
                Some(best)
            }
            Self::Partition | Self::Reuse => {
                let mut owned = Vec::new();
                let work = if matches!(self, Self::Reuse) {
                    scratch
                } else {
                    &mut owned
                };
                work.clear();
                work.extend_from_slice(xs);
                work.select_nth_unstable(k - 1);
                work[..k].sort_unstable();
                Some(work[..k].to_vec())
            }
        }
    }
}

fn tune(xs: &[i64], k: usize) -> Plan {
    PLANS
        .into_iter()
        .min_by_key(|plan| {
            let mut scratch = Vec::new();
            black_box(plan.run(xs, k, &mut scratch));
            let mut trials = [0; 5];
            for trial in &mut trials {
                let start = Instant::now();
                black_box(plan.run(black_box(xs), k, &mut scratch));
                *trial = start.elapsed().as_nanos();
            }
            trials.sort_unstable();
            trials[2]
        })
        .unwrap()
}

pub fn selection() {
    let mut seed = 12345u64;
    let mut make = |n| {
        (0..n)
            .map(|_| {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                (seed >> 32) as i64
            })
            .collect::<Vec<_>>()
    };
    let mut scratch = Vec::new();
    for len in 0..40 {
        let xs: Vec<_> = make(len).into_iter().map(|x| x % 5 - 2).collect();
        for k in 0..=len + 1 {
            let g = parse(&format!("f(xs) ← xs → sort → take {k}")).unwrap();
            let expected = g.execute(xs.clone(), false).ok().map(|v| {
                let Value::Vector(out) = v.last().unwrap() else {
                    unreachable!()
                };
                out.clone()
            });
            for plan in PLANS {
                assert_eq!(plan.run(&xs, k, &mut scratch), expected);
            }
        }
    }
    let n = 1 << 16;
    let training = make(n);
    let random = make(n);
    let ordered: Vec<_> = (0..n as i64).collect();
    for k in [3, 64, 1024] {
        let start = Instant::now();
        let chosen = tune(&training, k);
        eprintln!("k={k} calibrated {chosen:?} in {:?}", start.elapsed());
        for (tag, xs) in [("random", &random), ("ordered", &ordered)] {
            let expected = Plan::Sort.run(xs, k, &mut scratch);
            for plan in PLANS {
                assert_eq!(plan.run(xs, k, &mut scratch), expected);
                sample(&format!("{tag}.{k}.{plan:?}"), n, || {
                    plan.run(black_box(xs), k, &mut scratch)
                });
            }
        }
    }
}
