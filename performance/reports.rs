use super::{
    black_box,
    composite::{Program, Workload},
};
use std::time::Instant;
#[path = "../target/performance/analyze.rs"]
#[allow(dead_code)]
mod generated;

fn time<T>(label: &str, mut f: impl FnMut() -> T) {
    black_box(f());
    let mut times = [0.; 9];
    for t in &mut times {
        let start = Instant::now();
        let mut reps = 0;
        loop {
            black_box(f());
            reps += 1;
            if start.elapsed().as_millis() >= 15 {
                break;
            }
        }
        *t = start.elapsed().as_secs_f64() * 1e6 / reps as f64;
    }
    times.sort_by(f64::total_cmp);
    println!(
        "{label:22} {:10.3} [{:.3}, {:.3}] µs",
        times[4], times[1], times[7]
    );
}

// Both references have the same ordered real arithmetic. Inputs here are
// small enough that every integer intermediate fits. Keep the sort in the
// direct baseline; the hand-tuned variant uses a running largest-three list.
fn handwritten(xs: &[i64], direct: bool) -> String {
    let mut ys = xs.iter().copied().filter(|x| *x > 0).collect::<Vec<_>>();
    let count = ys.len();
    let sum = ys.iter().sum::<i64>();
    let mean = sum as f64 / count as f64;
    let variance = ys
        .iter()
        .map(|&x| {
            let d = x as f64 - mean;
            d * d
        })
        .sum::<f64>()
        / count as f64;
    let mut distance = 0;
    let largest = if direct {
        for &x in &ys {
            for &y in &ys {
                distance += (x - y) * (x - y);
            }
        }
        ys.sort_unstable_by(|a, b| b.cmp(a));
        [ys[0], ys[1], ys[2]]
    } else {
        distance = 2 * count as i64 * ys.iter().map(|x| x * x).sum::<i64>() - 2 * sum * sum;
        let mut best = [0; 3];
        for x in ys {
            if x > best[2] {
                best[2] = x;
                best.sort_unstable_by(|a, b| b.cmp(a));
            }
        }
        best
    };
    format!(
        "⟨count: {count}, mean: {mean}, variance: {variance}, distance: {distance}, largest: {largest:?}⟩"
    )
}

pub fn run() {
    let report = Program::parse(include_str!("../examples/analyze.tes")).unwrap();
    for n in [64, 4096, 65536] {
        let xs: Vec<i64> = (0..n).map(|i| i * 73 % 251 - 125).collect();
        let expected = handwritten(&xs, false);
        assert_eq!(generated::kernel(&xs).unwrap(), expected);
        assert_eq!(report.run(&xs).unwrap(), expected);
        println!("{n} input elements");
        if n <= 4096 {
            assert_eq!(handwritten(&xs, true), expected);
            time("direct Rust", || handwritten(black_box(&xs), true));
        }
        time("tuned Rust", || handwritten(black_box(&xs), false));
        time("graph", || report.run(black_box(&xs)).unwrap());
        time("native", || generated::kernel(black_box(&xs)).unwrap());
    }
    let xs: Vec<i64> = (0..65536).map(|i| i * 73 % 251 - 125).collect();
    let scalar = Program::parse("f(x) ← ⟨sum: sum x ∥ distance: ∑i,j (x[i]-x[j])²⟩").unwrap();
    let ranges = (0..128)
        .map(|i| i * 127..i * 127 + 32768)
        .collect::<Vec<_>>();
    assert_eq!(
        scalar.ranges(&xs, &ranges, 0),
        scalar.ranges(&xs, &ranges, 8 << 20)
    );
    for bytes in [0, 8 << 20] {
        time(&format!("128 ranges {bytes}"), || {
            scalar.ranges(black_box(&xs), &ranges, bytes).unwrap()
        });
        let ranked =
            Program::parse("f(x) ← ⟨largest: x → sort → reverse → take 3 ∥ energy: ∑i x[i]²⟩")
                .unwrap();
        let hints = Workload {
            reads: 1024,
            edits: 1024,
            bytes,
        };
        time(&format!("build {bytes}"), || {
            ranked.live(black_box(xs.clone()), hints)
        });
        let mut live = ranked.live(xs.clone(), hints);
        let mut step = 0usize;
        time(&format!("edit {bytes}"), || {
            step += 1;
            live.replace(step * 7919 % xs.len(), (step % 241) as i64)
                .unwrap()
        });
        let mut rebuilt = xs.clone();
        for i in 1..=step {
            rebuilt[i * 7919 % xs.len()] = (i % 241) as i64;
        }
        assert_eq!(live.values(), ranked.reference(&rebuilt));
    }
}
