mod direct;
mod native;
use std::{hint::black_box, time::Instant};

fn rust(x: &[f64], t: usize, d: usize) -> String {
    let (q, rest) = x.split_at(t * d);
    let (k, v) = rest.split_at(t * d);
    let mut result = vec![0.; t * d];
    let mut scores = vec![0.; t];
    let scale = (d as f64).sqrt();
    for (query, out) in q.chunks_exact(d).zip(result.chunks_exact_mut(d)) {
        let mut max = f64::NEG_INFINITY;
        for (s, key) in scores.iter_mut().zip(k.chunks_exact(d)) {
            *s = query.iter().zip(key).fold(0., |p, (x, y)| p + x * y) / scale;
            max = max.max(*s);
        }
        let mut z = 0.;
        for s in &mut scores {
            *s = (*s - max).exp();
            z += *s;
        }
        for (&s, row) in scores.iter().zip(v.chunks_exact(d)) {
            let p = s / z;
            for (a, y) in out.iter_mut().zip(row) {
                *a += p * y;
            }
        }
    }
    format!("⟨result: {}⟩", result.iter().sum::<f64>())
}
fn main() {
    for (t, d) in [(8, 8), (32, 64), (127, 31), (256, 64), (512, 64)] {
        let x = (0..3 * t * d)
            .map(|i| ((i * 137 + 5) % 61) as f64 / 17. - 1.75)
            .collect::<Vec<_>>();
        let dims = format!("t={t},d={d}");
        let run = |i| match i {
            0 => rust(black_box(&x), black_box(t), black_box(d)),
            1 => native::kernel_dims(black_box(&x), black_box(&dims)).unwrap(),
            _ => direct::kernel_dims(black_box(&x), black_box(&dims)).unwrap(),
        };
        assert_eq!(run(0), run(1));
        assert_eq!(run(0), run(2));
        let mut times = [[0.; 9]; 3];
        for i in 0..9 {
            for j in 0..3 {
                let id = (i + j) % 3;
                let now = Instant::now();
                let mut count = 0;
                while now.elapsed().as_millis() < 10 {
                    black_box(run(id));
                    count += 1;
                }
                times[id][i] = now.elapsed().as_secs_f64() * 1e6 / count as f64;
            }
        }
        let [r, n, a] = times.map(|mut v| {
            v.sort_by(f64::total_cmp);
            v[4]
        });
        println!("{t}x{d}\t{r:.3}\t{n:.3}\t{a:.3}\t{:.3}", n / r);
    }
}
