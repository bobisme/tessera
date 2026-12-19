//! Measure one-shot inference against reusable plans on one core.
use std::{hint::black_box, time::Instant};
use tessera::indexed::Program;

fn main() {
    let mut seed = std::env::args().nth(1).unwrap().parse::<u64>().unwrap();
    println!(
        "family\tshape\tn\treusable\tplan_ns\tauto_ns\treuse_ns\tflat_moments_ns\texisting_ns\tpowers_ns"
    );
    for (family, source) in [
        ("spread", "f(x) ← ∑i,j (x[i]-x[j])²"),
        ("eighth", include_str!("../performance/state/b/3.tes")),
    ] {
        let p = Program::parse(source).unwrap();
        let old = p.plan().unwrap();
        let moments = p.discover_windows(0).unwrap();
        for (shape, alphabet) in [
            ("dense", vec![-1, 0, 1]),
            ("stride", vec![-6, 0, 6]),
            ("sparse", vec![-7, 1, 4]),
            ("five", (-2..=2).collect()),
            ("wide", (-17..=17).collect()),
        ] {
            let lengths: &[usize] = if std::env::args().nth(2).as_deref() == Some("--long") {
                &[131072]
            } else {
                &[64, 4096]
            };
            for &n in lengths {
                let xs = (0..n)
                    .map(|_| {
                        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                        alphabet[(seed >> 32) as usize % alphabet.len()]
                    })
                    .collect::<Vec<_>>();
                let w = 15;
                let expected = xs
                    .windows(w)
                    .map(|x| p.reference(x).unwrap()[0])
                    .collect::<Vec<_>>();
                let start = Instant::now();
                let plan = p.infer_windows(&xs, w);
                let planning = start.elapsed().as_nanos();
                let label = plan
                    .as_ref()
                    .map_or("-".into(), |q| format!("{:?}", q.preferred()));
                let run = |i| {
                    let x = black_box(&xs);
                    match i {
                        0 => p.windows(x, w).unwrap(),
                        1 => plan.as_ref().unwrap().windows(x).unwrap(),
                        2 => moments.windows(x, w).unwrap(),
                        4 => p.plan().unwrap().power_windows(x, w).unwrap(),
                        _ => old.windows(x, w).unwrap().into_iter().flatten().collect(),
                    }
                };
                let mut times: [Vec<u128>; 5] = Default::default();
                for round in 0..11 {
                    for j in 0..5 {
                        let i = (round + j) % 5;
                        if i == 1 && plan.is_none() {
                            continue;
                        }
                        if round == 0 {
                            assert_eq!(run(i), expected);
                        }
                        let start = Instant::now();
                        for _ in 0..8 {
                            black_box(run(i));
                        }
                        times[i].push(start.elapsed().as_nanos() / 8);
                    }
                }
                print!("{family}\t{shape}\t{n}\t{label}\t{planning}");
                for mut t in times {
                    t.sort_unstable();
                    if t.is_empty() {
                        print!("\t-");
                    } else {
                        print!("\t{}", t[5]);
                    }
                }
                println!();
            }
        }
    }
}
