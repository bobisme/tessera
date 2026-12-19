//! Train on fixed workloads or score a frozen model on new readings.
use std::{env, fs, hint::black_box, time::Instant};
use tessera::indexed::{Program, WindowCosts, WindowStrategy};

fn main() {
    let args = env::args().collect::<Vec<_>>();
    let train = args[1] == "train";
    assert!(train || args[1] == "score");
    let mut model = if train {
        WindowCosts::default()
    } else {
        WindowCosts::load(&fs::read_to_string(&args[2]).unwrap()).unwrap()
    };
    let mut seed = if train {
        42
    } else {
        args[3].parse::<u64>().unwrap()
    };
    let mut draw = |n: u64| {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        (seed >> 32) % n
    };
    println!(
        "degree\tshape\tn\twidth\tpowers\thistogram\tlookup\theuristic\tlearned\tchoice\tpredicted_ns"
    );
    for degree in if train { [2, 4, 8] } else { [4, 6, 8] } {
        let term = vec!["(x[i]-x[j])²"; degree / 2].join("*");
        let p = Program::parse(&format!("f(x) ← ∑i,j {term}")).unwrap();
        for (shape, a) in [
            ("dense", vec![-1, 0, 1]),
            ("stride", vec![-4, 0, 4]),
            ("sparse", vec![-5, 1, 3]),
            ("five", (-2..=2).collect()),
            ("seven", (-3..=3).collect()),
        ] {
            for scale in [256, 4096, 131072] {
                for &base in if train { &[9, 17][..] } else { &[0][..] } {
                    let n = if train {
                        scale
                    } else {
                        scale * 3 / 4 + draw((scale / 2) as u64) as usize
                    };
                    let w = if train { base } else { 10 + draw(7) as usize };
                    let xs = (0..n)
                        .map(|_| a[draw(a.len() as u64) as usize])
                        .collect::<Vec<i64>>();
                    let expected = xs
                        .windows(w)
                        .map(|x| p.reference(x).unwrap()[0])
                        .collect::<Vec<_>>();
                    let run = |i: usize| {
                        let x = black_box(&xs);
                        match i {
                            3 => p.windows(x, w),
                            4 => model.windows(&p, x, w),
                            _ => p.strategy_windows(x, w, WindowStrategy::ALL[i]),
                        }
                        .unwrap()
                    };
                    let arms = if train { 3 } else { 5 };
                    let batch = if n < 1000 {
                        32
                    } else if n < 10000 {
                        8
                    } else {
                        2
                    };
                    let mut samples: [Vec<u64>; 5] = Default::default();
                    for round in 0..9 {
                        for j in 0..arms {
                            let i = (round + j) % arms;
                            if round == 0 {
                                assert_eq!(run(i), expected);
                            }
                            let start = Instant::now();
                            for _ in 0..batch {
                                black_box(run(i));
                            }
                            samples[i].push((start.elapsed().as_nanos() / batch) as u64);
                        }
                    }
                    let t = samples.map(|mut s| {
                        s.sort_unstable();
                        s.get(4).copied().unwrap_or_default()
                    });
                    print!("{degree}\t{shape}\t{n}\t{w}\t{}\t{}\t{}", t[0], t[1], t[2]);
                    if train {
                        model.observe(&p, &xs, w, [t[0], t[1], t[2]]).unwrap();
                        println!("\t-\t-\t-\t-");
                    } else {
                        let pred = model.predict(&p, &xs, w).unwrap();
                        println!(
                            "\t{}\t{}\t{:?}\t{pred:?}",
                            t[3],
                            t[4],
                            model.select(&p.plan().unwrap(), &xs, w)
                        );
                    }
                }
            }
        }
    }
    if train {
        fs::write(&args[2], model.save()).unwrap();
    }
}
