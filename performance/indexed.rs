//! Build using the exported examples/moments.tes kernel (see indexed notes).
include!(env!("MOMENTS_RS"));
use std::{hint::black_box, time::Instant};

#[inline(never)]
fn direct(xs: &[i64]) -> [i64; 3] {
    let (mut a, mut b, mut c) = (0, 0, 0);
    for &x in xs {
        a += x * x;
        for &y in xs {
            b += (x - y) * (x - y);
            c += x * y;
        }
    }
    [a, b, c]
}

fn time(mut f: impl FnMut() -> [i64; 3]) -> f64 {
    let mut samples = [0.; 9];
    for t in &mut samples {
        let start = Instant::now();
        let mut reps = 0;
        loop {
            black_box(f());
            reps += 1;
            if start.elapsed().as_millis() >= 15 {
                break;
            }
        }
        *t = start.elapsed().as_secs_f64() * 1e9 / reps as f64;
    }
    samples.sort_by(f64::total_cmp);
    samples[4]
}
fn main() {
    for n in [16, 256, 4096] {
        let xs: Vec<i64> = (0..n).map(|i| i * 73 % 255 - 127).collect();
        assert_eq!(kernel(&xs), Some(direct(&xs)));
        let slow = time(|| direct(black_box(&xs)));
        let fast = time(|| kernel(black_box(&xs)).unwrap());
        println!(
            "{n} elements: direct {slow:.1} ns, generated {fast:.1} ns, {:.1}x",
            slow / fast
        );
    }
}
