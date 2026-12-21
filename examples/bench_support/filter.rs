use crate::bench_support::{BYTES, CALLS, ENABLED};
use std::{hint::black_box, sync::atomic::Ordering::Relaxed, time::Instant};
pub fn measure(entry: &str, case: &str, run: impl Fn(usize) -> String) {
    let expected = run(2);
    let names = ["source", "planned", "rust"];
    let mut samples = names.map(|_| Vec::with_capacity(12));
    let time = |path, n| {
        let start = Instant::now();
        for _ in 0..n {
            black_box(run(path));
        }
        start.elapsed().as_nanos()
    };
    let mut counts = [1; 3];
    for (path, n) in counts.iter_mut().enumerate() {
        assert_eq!(run(path), expected);
        while *n < 65536 && time(path, *n) < 3_000_000 {
            *n *= 2
        }
    }
    for round in 0..12 {
        for j in 0..3 {
            let path = (round + j) % 3;
            samples[path].push(time(path, counts[path]) / counts[path] as u128);
        }
    }
    for (path, name) in names.iter().enumerate() {
        BYTES.store(0, Relaxed);
        CALLS.store(0, Relaxed);
        ENABLED.store(true, Relaxed);
        let result = run(path);
        ENABLED.store(false, Relaxed);
        assert_eq!(result, expected);
        let times = &mut samples[path];
        times.sort_unstable();
        println!(
            "{entry}\t{case}\t{name}\t{}\t{}\t{}",
            CALLS.load(Relaxed),
            BYTES.load(Relaxed),
            (times[5] + times[6]) / 2
        );
    }
}
