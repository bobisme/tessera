use std::{collections::BTreeMap, hint::black_box, time::Instant};
#[path = "rust/1.rs"]
mod one;
#[path = "rust/3.rs"]
mod three;
#[path = "rust/2.rs"]
mod two;

fn expected(task: usize, xs: &[i64]) -> Vec<i64> {
    let mut counts = BTreeMap::new();
    for (i, &x) in xs.iter().enumerate() {
        counts.entry(x).or_insert((0, i)).0 += 1;
    }
    if task == 2 {
        let mut ranked: Vec<_> = counts.into_iter().collect();
        ranked.sort_by_key(|&(_, order)| order);
        return ranked.iter().take(5).map(|p| p.0).collect();
    }
    let all = counts
        .into_iter()
        .flat_map(|(x, (n, _))| std::iter::repeat_n(x, n));
    if task == 1 {
        let mut v: Vec<_> = all.filter(|x| *x > 0).take(4).collect();
        v.reverse();
        v
    } else {
        let mut v: Vec<_> = all.rev().take(7).collect();
        v.reverse();
        v
    }
}
fn main() {
    let mut seed = std::env::args().nth(1).unwrap().parse::<u64>().unwrap();
    let mut draw = || {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        seed >> 16
    };
    let inputs: Vec<_> = (0..=128)
        .map(|i| {
            let mut v = vec![i64::MAX, 4, 2, 1, 0, i64::MIN, -1];
            let n = if i == 128 { 8192 } else { 7 + i };
            v.resize_with(n, || (draw() % 101) as i64 - 50);
            for j in 1..n {
                v.swap(j, draw() as usize % (j + 1));
            }
            v
        })
        .collect();
    println!("task\tarm\tpassed\tmedian_ns");
    for (i, rust) in [
        one::solve as fn(&[i64]) -> Vec<i64>,
        two::solve,
        three::solve,
    ]
    .iter()
    .enumerate()
    {
        let task = i + 1;
        let answers: Vec<_> = inputs
            .iter()
            .map(|xs| format!("⟨result: {:?}⟩", expected(task, xs)))
            .collect();
        for arm in ["rust", "plain", "synth"] {
            let graph = if arm == "rust" {
                None
            } else {
                let path = if arm == "plain" {
                    format!("plain/{task}.tes")
                } else {
                    format!("{}/{task}.tes", std::env::args().nth(2).unwrap())
                };
                match std::fs::read_to_string(path)
                    .ok()
                    .and_then(|s| tessera::parse(&s).ok())
                {
                    Some(g) => Some(g),
                    None => {
                        println!("{task}\t{arm}\t0\tinvalid");
                        continue;
                    }
                }
            };
            let run = |xs: &[i64]| match &graph {
                None => format!("⟨result: {:?}⟩", rust(xs)),
                Some(g) => g.run(xs.to_vec(), false).unwrap_or_default(),
            };
            let passed = inputs[..128]
                .iter()
                .zip(&answers)
                .filter(|(x, y)| run(x) == **y)
                .count();
            if passed != 128 || run(&inputs[128]) != answers[128] {
                println!("{task}\t{arm}\t{passed}\tfailed");
                continue;
            }
            let mut samples = [0; 11];
            for t in &mut samples {
                let start = Instant::now();
                for _ in 0..25 {
                    black_box(run(black_box(&inputs[128])));
                }
                *t = start.elapsed().as_nanos() / 25;
            }
            samples.sort_unstable();
            println!("{task}\t{arm}\t{passed}\t{}", samples[5]);
        }
    }
}
