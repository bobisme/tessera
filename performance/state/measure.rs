use std::{hint::black_box, time::Instant};
use tessera::indexed::Program;
mod cold;
mod hand;
mod long;
mod warm;
fn main() {
    let p = Program::parse(include_str!("task.tes")).unwrap();
    let plan = p.plan().unwrap();
    let mut seed = std::env::args().nth(1).unwrap().parse::<u64>().unwrap();
    let xs = (0..4096)
        .map(|_| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            ((seed >> 32) % 7) as i64 - 3
        })
        .collect::<Vec<_>>();
    let w = 23;
    let expected = xs
        .windows(w)
        .map(|x| p.reference(x).unwrap()[0])
        .collect::<Vec<_>>();
    let names = ["rust", "existing", "cold", "warm", "long"];
    let run = |k: usize| {
        let x = black_box(&xs);
        match k {
            0 => Some(hand::solve(x, w)),
            1 => Some(plan.windows(x, w).unwrap().into_iter().flatten().collect()),
            2 => cold::sliding(x, w),
            3 => warm::sliding(x, w),
            _ => long::sliding(x, w),
        }
    };
    let mut times: [Vec<u128>; 5] = Default::default();
    let checks = std::array::from_fn::<_, 5, _>(|k| match run(k) {
        None => "guard",
        Some(v) if v == expected => "pass",
        _ => "wrong",
    });
    for round in 0..11 {
        for j in 0..5 {
            let k = (round + j) % 5;
            if checks[k] != "pass" {
                continue;
            }
            let start = Instant::now();
            for _ in 0..16 {
                black_box(run(k));
            }
            times[k].push(start.elapsed().as_nanos() / 16);
        }
    }
    println!("arm\tcheck\tns");
    for (i, t) in times.iter_mut().enumerate() {
        t.sort_unstable();
        println!(
            "{}\t{}\t{}",
            names[i],
            checks[i],
            t.get(5).map_or("-".into(), ToString::to_string)
        );
    }
}
