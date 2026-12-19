include!(env!("TESSERA_LIB"));
use std::{hint::black_box, time::Instant};

mod buffers;
mod groups;
mod laws;
mod programs;
mod reports;
mod strategies;
use programs::*;
fn finite(x: f64) -> Option<f64> {
    x.is_finite().then_some(x)
}
include!(env!("KERNELS"));

fn check() {
    let graphs = [STATS, ENERGY, OTHER].map(|src| parse(src).unwrap());
    let mut cases = vec![
        vec![],
        vec![i64::MIN],
        vec![i64::MAX, 1],
        vec![i64::MAX, -1],
        vec![1 << 31, 1 << 31],
        vec![1 << 31, 0, 0, 0],
        vec![-32768, 32767],
        vec![0; 257],
    ];
    let mut seed = 19u64;
    for n in 0..512 {
        cases.push(
            (0..n)
                .map(|_| {
                    seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                    (seed >> 48) as i16 as i64
                })
                .collect(),
        );
    }
    for xs in &cases {
        let [a, b, c] = graphs.each_ref().map(|g| {
            g.execute(xs.clone(), false).ok().map(|v| {
                g.outputs
                    .iter()
                    .map(|(_, id)| match v[*id] {
                        Value::Real(x) => x.to_bits(),
                        Value::Int(x) => x as u64,
                        _ => unreachable!(),
                    })
                    .collect::<Vec<_>>()
            })
        });
        assert_eq!(stats(xs).map(|(m, v)| vec![m.to_bits(), v.to_bits()]), a);
        assert_eq!(stats(xs), stats_rust(xs));
        assert_eq!(energy(xs).map(|(x,)| vec![x as u64]), b);
        assert_eq!(energy(xs).map(|(x,)| x), energy_rust(xs));
        assert_eq!(other(xs).map(|(x, y)| vec![x as u64, y as u64]), c);
        assert_eq!(energy_guard(xs).or_else(|| energy(xs)), energy(xs));
        assert_eq!(other_guard(xs).or_else(|| other(xs)), other(xs));
        if let Ok(small) = xs
            .iter()
            .copied()
            .map(i16::try_from)
            .collect::<Result<Vec<_>, _>>()
        {
            assert_eq!(energy_small(&small), energy(xs));
            assert_eq!(other_small(&small), other(xs));
        }
    }
    eprintln!("{} differential inputs passed", cases.len());
}

fn sample<T>(label: &str, n: usize, mut f: impl FnMut() -> T) {
    black_box(f());
    let mut times = [0.; 11];
    for t in &mut times {
        let start = Instant::now();
        let mut reps = 0;
        loop {
            black_box(f());
            reps += 1;
            if start.elapsed().as_millis() >= 10 {
                break;
            }
        }
        *t = start.elapsed().as_secs_f64() * 1e9 / reps as f64 / n as f64;
    }
    times.sort_by(f64::total_cmp);
    println!(
        "{label:24} {n:9} {:9.3} {:9.3} {:9.3}",
        times[5], times[1], times[9]
    );
}

fn baseline(source: &str, label: &str, xs: &[i64]) {
    let graph = parse(source).unwrap();
    // Move a prepared input into slot zero, then recover it outside the graph.
    let mut owned = xs.to_vec();
    sample(label, xs.len(), || {
        let mut values = graph.execute(std::mem::take(&mut owned), true).unwrap();
        black_box(&values);
        let Value::Vector(input) = values.swap_remove(0) else {
            unreachable!()
        };
        owned = input;
    });
}

#[inline(never)]
fn stats_rust(xs: &[i64]) -> Option<(f64, f64)> {
    let total = xs.iter().copied().try_fold(0i64, i64::checked_add)?;
    if xs.is_empty() {
        return None;
    }
    let mean = total as f64 / xs.len() as f64;
    let sum = xs
        .iter()
        .map(|&x| {
            let d = x as f64 - mean;
            d * d
        })
        .sum::<f64>();
    Some((mean, sum / xs.len() as f64))
}

#[inline(never)]
fn energy_rust(xs: &[i64]) -> Option<i64> {
    xs.iter()
        .try_fold(0i64, |s, &x| s.checked_add(x.checked_mul(x)?))
}

#[inline(never)]
fn energy_tuned(xs: &[i64]) -> Option<i64> {
    let m = xs.iter().map(|x| x.unsigned_abs()).max().unwrap_or(0) as u128;
    if (m * m).saturating_mul(xs.len() as u128) > i64::MAX as u128 {
        return energy_rust(xs);
    }
    Some(xs.iter().map(|&x| x * x).sum())
}

fn main() {
    if std::env::args().nth(1).as_deref() == Some("export") {
        return groups::export();
    }
    check();
    if std::env::args().nth(1).as_deref() == Some("reports") {
        return reports::run();
    }
    println!("method                           n    median       p10       p90  ns/element");
    match std::env::args().nth(1).as_deref() {
        Some("select") => return strategies::selection(),
        Some("parallel") => return strategies::parallel(),
        Some("buffers") => return buffers::run(),
        Some("laws") => return laws::run(),
        Some("groups") => return groups::run(),
        Some("check") => return,
        None => (),
        _ => panic!(
            "expected check, select, parallel, buffers, laws, groups, export, or no arguments"
        ),
    }
    for n in [4096, 1 << 20, 1 << 23] {
        let xs: Vec<i64> = (0..n).map(|i| ((i * 73) % 256) as i64 - 127).collect();
        assert_eq!(stats(&xs), Some((0.5, 5461.25)));
        assert_eq!(energy(&xs), Some((10923 * (n as i64 / 2),)));
        assert_eq!(energy_guard(&xs), energy(&xs));
        baseline(STATS, "stats.interpreter", &xs);
        sample("stats.rust", n, || stats_rust(black_box(&xs)));
        sample("stats.generated", n, || stats(black_box(&xs)));
        baseline(ENERGY, "energy.interpreter", &xs);
        sample("energy.rust", n, || energy_rust(black_box(&xs)));
        assert_eq!(energy_tuned(&xs), energy_rust(&xs));
        sample("energy.rust.tuned", n, || energy_tuned(black_box(&xs)));
        sample("energy.generated", n, || energy(black_box(&xs)));
        sample("energy.guard", n, || {
            energy_guard(black_box(&xs)).or_else(|| energy(&xs))
        });
        let small: Vec<i16> = xs.iter().map(|&x| i16::try_from(x).unwrap()).collect();
        assert_eq!(energy_small(&small), energy(&xs));
        sample("energy.i16", n, || energy_small(black_box(&small)));
        sample("energy.pack+i16", n, || {
            let packed: Vec<_> = black_box(&xs)
                .iter()
                .copied()
                .map(i16::try_from)
                .collect::<Result<_, _>>()
                .unwrap();
            energy_small(&packed)
        });
    }
}
