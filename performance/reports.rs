use super::{
    black_box,
    composite::{Program, Workload},
};
use std::time::Instant;
#[path = "../target/performance/analyze.rs"]
#[allow(dead_code)]
mod generated;
#[path = "../target/performance/held.rs"]
#[allow(dead_code)]
mod held;

fn holdout() {
    let mut seed = 0x5a17u64;
    for dist in ["sparse", "mixed", "dense", "ascending", "ties"] {
        let xs: Vec<i64> = (0..4099)
            .map(|i| {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                let r = (seed >> 54) as i64;
                match dist {
                    "sparse" => r - 980,
                    "mixed" => r - 512,
                    "dense" => r - 40,
                    "ascending" => i + 1,
                    _ => 7,
                }
            })
            .collect();
        println!("{dist}");
        let expected = handwritten(&xs, true);
        assert_eq!(generated::kernel(&xs).unwrap(), expected);
        assert_eq!(handwritten(&xs, false), expected);
        time("tuned Rust", || handwritten(black_box(&xs), false));
        #[cfg(all(
            target_arch = "x86_64",
            target_feature = "avx512f",
            target_feature = "avx512dq"
        ))]
        {
            assert_eq!(unsafe { expert(&xs) }, expected);
            time("expert Rust", || unsafe { expert(black_box(&xs)) });
        }
        time("native", || generated::kernel(black_box(&xs)).unwrap());
        let oracle = Program::parse(include_str!("../examples/peaks.tes"))
            .unwrap()
            .reference(&xs)
            .unwrap();
        assert_eq!(held::kernel(&xs).unwrap(), oracle);
        time("peaks generic", || held::checked(black_box(&xs)).unwrap());
        time("peaks fused", || held::kernel(black_box(&xs)).unwrap());
    }
}

fn time<T>(label: &str, mut f: impl FnMut() -> T) -> f64 {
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
    times[4]
}

// Independent reference: compact with AVX-512, accumulate vector moments,
// skip blocks whose maximum can't improve the current third place.
#[cfg(all(
    target_arch = "x86_64",
    target_feature = "avx512f",
    target_feature = "avx512dq"
))]
#[target_feature(enable = "avx512f,avx512dq")]
fn expert(xs: &[i64]) -> String {
    use std::arch::x86_64::*;
    let mut ys = Vec::<i64>::with_capacity(xs.len());
    let mut count = 0;
    let mut largest = [0i64; 3];
    let mut chunks = xs.chunks_exact(8);
    let zero = _mm512_setzero_si512();
    let mut total = zero;
    let mut energy = zero;
    for chunk in &mut chunks {
        // Full chunks only, and count never exceeds the processed length.
        let v = unsafe { _mm512_loadu_si512(chunk.as_ptr().cast()) };
        let keep = _mm512_cmpgt_epi64_mask(v, zero);
        unsafe { _mm512_mask_compressstoreu_epi64(ys.as_mut_ptr().add(count), keep, v) };
        count += keep.count_ones() as usize;
        let pos = _mm512_max_epi64(v, zero);
        total = _mm512_add_epi64(total, pos);
        energy = _mm512_add_epi64(energy, _mm512_mullo_epi64(pos, pos));
        if _mm512_cmpgt_epi64_mask(v, _mm512_set1_epi64(largest[2])) != 0 {
            for &x in chunk {
                if x > largest[2] {
                    largest[2] = x;
                    largest.sort_unstable_by(|a, b| b.cmp(a));
                }
            }
        }
    }
    // Exactly count values written by compressstore.
    unsafe { ys.set_len(count) }
    let mut sum = _mm512_reduce_add_epi64(total);
    let mut sq = _mm512_reduce_add_epi64(energy);
    for &x in chunks.remainder() {
        if x > 0 {
            ys.push(x);
            count += 1;
            sum += x;
            sq += x * x;
        }
        if x > largest[2] {
            largest[2] = x;
            largest.sort_unstable_by(|a, b| b.cmp(a));
        }
    }
    let mean = sum as f64 / count as f64;
    let variance = ys
        .iter()
        .map(|&x| {
            let d = x as f64 - mean;
            d * d
        })
        .sum::<f64>()
        / count as f64;
    let distance = 2 * (count as i64 * sq - sum * sum);
    format!(
        "⟨count: {count}, mean: {mean}, variance: {variance}, distance: {distance}, largest: {largest:?}⟩"
    )
}

fn variants(xs: &[i64]) -> [f64; 4] {
    let expected = handwritten(xs, false);
    let mut costs = [0.; 4];
    for (i, (name, f)) in [
        (
            "scalar",
            generated::candidate::<0> as fn(&[i64]) -> Option<String>,
        ),
        ("rescan", generated::candidate::<1>),
        ("packed32", generated::candidate::<2>),
        ("packed64", generated::candidate::<3>),
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(f(xs).unwrap(), expected);
        costs[i] = time(name, || f(black_box(xs)).unwrap());
    }
    costs
}

fn calibrate() {
    let mut rows = vec![];
    for n in [16, 32, 64, 128, 256, 512, 1024, 2048, 4096, 16384] {
        println!("calibrate {n}");
        let xs: Vec<i64> = (0..n).map(|i| i * 73 % 251 - 125).collect();
        rows.push((n, variants(&xs)));
    }
    // Minimize total relative regret over log-spaced training sizes.
    let mut best = (f64::INFINITY, 0, 0);
    for &(cut, _) in &rows {
        for mode in 0..4 {
            let score = rows
                .iter()
                .map(|&(n, c)| {
                    c[if n < cut { 0 } else { mode }] / c.into_iter().reduce(f64::min).unwrap()
                })
                .sum();
            if score < best.0 {
                best = (score, cut, mode);
            }
        }
    }
    println!("cost={} cut={} mode={}", best.0, best.1, best.2);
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
    if std::env::args().nth(2).as_deref() == Some("holdout") {
        return holdout();
    }
    if std::env::args().nth(2).as_deref() == Some("calibrate") {
        return calibrate();
    }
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
        assert_eq!(generated::checked(&xs).unwrap(), expected);
        time("generic native", || {
            generated::checked(black_box(&xs)).unwrap()
        });
        time("native", || generated::kernel(black_box(&xs)).unwrap());
        #[cfg(all(
            target_arch = "x86_64",
            target_feature = "avx512f",
            target_feature = "avx512dq"
        ))]
        {
            // Compiled only for targets with both required features.
            assert_eq!(unsafe { expert(&xs) }, expected);
            time("expert Rust", || unsafe { expert(black_box(&xs)) });
        }
        variants(&xs);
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
