use std::{hint::black_box, time::Instant};
type Kernel = fn(&[i64]) -> Option<String>;
fn race(file: &str, candidates: &[Kernel]) {
    let raw = std::fs::read(file).unwrap();
    let xs = raw
        .chunks_exact(8)
        .map(|s| i64::from_le_bytes(s.try_into().unwrap()))
        .collect::<Vec<_>>();
    let expected = candidates[0](&xs).expect("training input fails checked execution");
    for &f in candidates {
        assert_eq!(
            f(&xs).as_ref(),
            Some(&expected),
            "candidate mismatch for {file}"
        );
    }
    let mut runs = vec![[0u128; 7]; candidates.len()];
    for round in 0..7 {
        for offset in 0..candidates.len() {
            let id = (round + offset) % candidates.len();
            let f = candidates[id];
            let start = Instant::now();
            let mut count = 0;
            loop {
                for _ in 0..16 {
                    black_box(f(black_box(&xs)));
                }
                count += 16;
                let elapsed = start.elapsed().as_nanos();
                if elapsed >= 1_000_000 {
                    runs[id][round] = elapsed * 1000 / count;
                    break;
                }
            }
        }
    }
    for times in &mut runs {
        times.sort_unstable();
    }
    let best = (0..runs.len()).min_by_key(|&i| runs[i][3]).unwrap();
    println!("{best}");
}
