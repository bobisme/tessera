fn main() {
    use std::{hint::black_box, time::Instant};
    let xs = std::env::args()
        .skip(1)
        .map(|x| x.parse::<i64>().unwrap())
        .collect::<Vec<_>>();
    let expected = std::io::read_to_string(std::io::stdin())
        .unwrap()
        .split_whitespace()
        .map(|x| x.parse::<i64>().unwrap())
        .collect::<Vec<_>>();
    let mut times = vec![vec![]; RUNS.len()];
    for (_, f) in RUNS {
        assert_eq!(f(&xs, W).unwrap(), expected);
    }
    for round in 0..11 {
        for j in 0..RUNS.len() {
            let i = (round + j) % RUNS.len();
            let start = Instant::now();
            for _ in 0..16 {
                black_box(RUNS[i].1(black_box(&xs), W).unwrap());
            }
            times[i].push(start.elapsed().as_nanos() / 16);
        }
    }
    for (i, t) in times.iter_mut().enumerate() {
        t.sort_unstable();
        println!("{} {}", RUNS[i].0, t[5]);
    }
}
