// Compiled into the generated program so both sides use the same rustc.
#[test]
fn timings() {
    use std::{hint::black_box, time::Instant};
    fn specialized(xs: &[i64]) -> Vec<i64> {
        // The input generator guarantees |x| <= 500.
        xs[8..]
            .windows(8)
            .map(|w| 2 * w.iter().sum::<i64>())
            .collect()
    }
    for n in [8192, 131072] {
        let xs: Vec<i64> = (0..n).map(|i| i * 7919 % 1001 - 500).collect();
        assert_eq!(shift_values(&xs).unwrap(), specialized(&xs));
        assert_eq!(kernel(&xs), checked(&xs));
        let mut times = [vec![], vec![], vec![], vec![], vec![]];
        for round in 0..11 {
            for j in 0..5 {
                let k = (round + j) % 5;
                let batch = if k < 2 { 64 } else { 2 };
                let start = Instant::now();
                for _ in 0..batch {
                    let x = black_box(&xs);
                    match k {
                        0 => {
                            black_box(shift_values(x).unwrap());
                        }
                        1 => {
                            black_box(specialized(x));
                        }
                        2 => {
                            black_box(kernel(x).unwrap());
                        }
                        3 => {
                            black_box(checked(x).unwrap());
                        }
                        _ => {
                            black_box(format!("⟨result: {:?}⟩", specialized(x)));
                        }
                    }
                }
                times[k].push(start.elapsed().as_nanos() / batch);
            }
        }
        println!(
            "{n} {:?}",
            times.map(|mut t| {
                t.sort_unstable();
                t[5]
            })
        );
    }
}
