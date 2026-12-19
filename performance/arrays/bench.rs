mod direct;
mod native;
use std::{hint::black_box, time::Instant};

#[cfg(real)]
type Scalar = f64;
#[cfg(not(real))]
type Scalar = i64;
fn rust(xs: &[Scalar], m: usize, k: usize, n: usize) -> String {
    let (a, b) = xs.split_at(m * k);
    let mut result = vec![Scalar::default(); m * n];
    for (row, out) in a.chunks_exact(k).zip(result.chunks_exact_mut(n)) {
        for (&x, right) in row.iter().zip(b.chunks_exact(n)) {
            for (z, &y) in out.iter_mut().zip(right) {
                *z += x * y;
            }
        }
    }
    format!("⟨result: {}⟩", result.iter().sum::<Scalar>())
}
fn main() {
    for (m, k, n) in [
        (8, 8, 8),
        (32, 32, 32),
        (48, 127, 64),
        (128, 128, 128),
        (192, 128, 256),
        // Held out until after choosing the tile and fallback schedules.
        (65, 97, 79),
        (80, 95, 112),
    ] {
        let dims = format!("m={m},k={k},n={n}");
        let xs = (0..m * k + k * n)
            .map(|i| {
                let x = ((i * 137 + 5) % 61) as i64 - 30;
                #[cfg(real)]
                {
                    x as f64 / 7.
                }
                #[cfg(not(real))]
                {
                    x
                }
            })
            .collect::<Vec<_>>();
        let run = |j| match j {
            0 => rust(black_box(&xs), black_box(m), black_box(k), black_box(n)),
            1 => native::kernel_dims(black_box(&xs), black_box(&dims)).unwrap(),
            _ => direct::kernel_dims(black_box(&xs), black_box(&dims)).unwrap(),
        };
        assert_eq!(run(0), run(1));
        assert_eq!(run(0), run(2));
        let mut times = [[0.; 9]; 3];
        for i in 0..9 {
            for j in 0..3 {
                let id = (j + i) % 3;
                let now = Instant::now();
                let mut count = 0;
                while now.elapsed().as_millis() < 10 {
                    black_box(run(id));
                    count += 1;
                }
                times[id][i] = now.elapsed().as_secs_f64() * 1e6 / count as f64;
            }
        }
        let [r, t, d] = times.map(|mut a| {
            a.sort_by(f64::total_cmp);
            a[4]
        });
        println!("{m}x{k}x{n}\t{r:.3}\t{t:.3}\t{d:.3}\t{:.3}", t / r);
    }
}
