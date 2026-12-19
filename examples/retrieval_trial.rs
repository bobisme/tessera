//! CPU-pinned differential timing harness; see performance/retrieval.
use std::{env, fs, hint::black_box, time::Instant};
use tessera::indexed::{LawBook, Program};

fn main() -> Result<(), String> {
    let args = env::args().collect::<Vec<_>>();
    let tasks = fs::read_to_string(&args[1]).unwrap();
    let mut seed = args[2].parse::<u64>().unwrap();
    let mut draw = |limit: usize| {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        (seed >> 32) as usize % limit
    };
    let stress = serde_json::to_string(&(
        1,
        (1..=40)
            .map(|c| vec![(0, 2, 1), (1, 1, -c)])
            .collect::<Vec<_>>(),
    ))
    .unwrap();
    println!("book\tpatterns\tcase\tpath\tobservations\texhaustive_ns\tindexed_ns\tparts");
    for (id, json) in [
        ("A", include_str!("../performance/laws/book.json")),
        ("B", include_str!("../performance/composition/book-b.json")),
        ("stress", stress.as_str()),
    ] {
        let book = LawBook::load(json)?;
        let start = Instant::now();
        let index = book.pairs();
        let n = index.patterns();
        eprintln!("{id}\t{n}\t{}", start.elapsed().as_nanos());
        let large = id == "stress";
        let programs = if large {
            vec![None; 24]
        } else {
            tasks
                .lines()
                .map(|s| Program::parse(s).map(Some))
                .collect::<Result<Vec<_>, _>>()?
        };
        for (case, program) in programs.iter().enumerate() {
            let (a, b) = (draw(n), draw(n));
            let run = |indexed: bool| {
                let oracle = |xs: &[i64]| {
                    if let Some(p) = program {
                        return p.reference(xs).map(|v| v[0]);
                    }
                    let value = |i| index.pattern(i).unwrap().predict(xs).unwrap();
                    let score = match case % 4 {
                        0 => 3 * value(a) - 2 * value(b),
                        1 => 257 * value(a) + value(b),
                        2 => 257 * (value(a) + value(b)),
                        _ => xs.iter().map(|&x| (x as i128).pow(3)).sum(),
                    };
                    Ok(i64::try_from(score).unwrap())
                };
                if indexed {
                    index.discover(16, oracle)
                } else {
                    index.discover_exhaustive(16, oracle)
                }
            };
            let original = run(false)?;
            let found = run(true)?;
            assert_eq!(found, original, "{id} {case}");
            let path = if let Some(law) = &found.conjecture {
                if program.as_ref().is_some_and(|p| !law.matches(p)) {
                    "mismatch"
                } else if found.composition.is_some() {
                    "pair"
                } else {
                    "fallback"
                }
            } else {
                "none"
            };
            let mut times = [vec![], vec![]];
            let batch = if large { 1 } else { 32 };
            for round in 0..11 {
                for j in 0..2 {
                    let i = (round + j) % 2;
                    let start = Instant::now();
                    for _ in 0..batch {
                        black_box(run(i == 1)?);
                    }
                    times[i].push(start.elapsed().as_nanos() / batch);
                }
            }
            let [old, new] = times.map(|mut t| {
                t.sort_unstable();
                t[5]
            });
            let parts = found
                .composition
                .map_or("-".to_owned(), |[(u, i), (v, j)]| {
                    format!("{u}*{i},{v}*{j}")
                });
            println!(
                "{id}\t{n}\t{}\t{path}\t{}\t{old}\t{new}\t{parts}",
                case + 1,
                found.observations
            );
        }
    }
    Ok(())
}
