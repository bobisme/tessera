mod energy;
use std::{hint::black_box, time::Instant};

fn median(mut f: impl FnMut()) -> f64 {
    let mut times = [0.; 9];
    for t in &mut times {
        let now = Instant::now();
        let mut count = 0;
        while now.elapsed().as_millis() < 10 {
            for _ in 0..16 {
                f()
            }
            count += 16;
        }
        *t = now.elapsed().as_secs_f64() * 1e6 / count as f64;
    }
    times.sort_by(f64::total_cmp);
    times[4]
}
fn main() {
    let n = std::env::args().nth(1).unwrap().parse::<usize>().unwrap();
    let xs = (0..n)
        .map(|i| if i % 2 == 0 { 1f32 } else { -1. })
        .collect::<Vec<_>>();
    let native = || energy::kernel(black_box(&xs)).unwrap();
    let rust = || black_box(&xs).iter().fold(0f32, |s, x| s + x * x);
    assert_eq!(native(), format!("⟨result: {n}⟩"));
    assert_eq!(rust(), n as f32);
    println!(
        "{:.3}\t{:.3}",
        median(|| {
            black_box(rust());
        }),
        median(|| {
            black_box(native());
        })
    );
}
