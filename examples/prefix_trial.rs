//! Trial for notes/investigations/bn-1vko. Requires Lean 4.36.0 on PATH.
//! prefix_trial cases FILE | random FIRST_SEED | mutate FILE | time
use std::{hint::black_box, io::Write, process::Command, time::Instant};
use tessera::indexed::{InteractionLaw, PairCost, PrefixLaw};

fn lean(source: &str, file: &std::path::Path) -> (bool, f64) {
    std::fs::write(file, source).unwrap();
    let start = Instant::now();
    let out = Command::new("lean")
        .arg("-DwarningAsError=true")
        .arg(file)
        .output()
        .unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    // A failure anywhere but the pointwise identity is a harness error.
    if !out.status.success() {
        assert!(
            text.contains("`grind` failed") || text.contains("unsolved goals"),
            "{text}"
        );
    }
    let ok = out.status.success() && !text.contains("sorryAx");
    (ok, start.elapsed().as_secs_f64() * 1e3)
}

const ARRAYS: [&[i64]; 6] = [
    &[],
    &[4],
    &[7, -2, 7, 3],
    &[0, 0, 0, -1, 1],
    &[-60, 41, 5, 5, -5, 38, 0, 2, 1],
    &[500, 0, 1, -500, 3, 503, -40],
];

fn agrees(cost: &PairCost, law: &PrefixLaw) -> bool {
    ARRAYS.iter().all(|xs| {
        let direct: Option<Vec<i128>> = xs
            .iter()
            .map(|&x| {
                xs.iter()
                    .map(|&y| cost.eval(x, y).map(i128::from))
                    .sum::<Option<i128>>()
            })
            .collect();
        direct == law.rows(xs)
    })
}

/// One output row: found, lean, agrees, counts and times.
fn trial(cost: &PairCost, file: &std::path::Path) -> (String, bool) {
    let start = Instant::now();
    let found = PrefixLaw::discover(|x, y| cost.eval(x, y).ok_or("cost overflow".into()));
    let ms = start.elapsed().as_secs_f64() * 1e3;
    let search = match found {
        Ok(s) => s,
        Err(e) => return (format!("{e}\t-\t-\t-\t-\t-\t-\t{ms:.2}\t-"), false),
    };
    let Some(law) = search.law else {
        let n = search.observations;
        return (format!("none\t-\t-\t{n}\t-\t-\t-\t{ms:.2}\t-"), false);
    };
    let (ok, lean_ms) = lean(&law.lean(cost), file);
    let same = agrees(cost, &law);
    assert!(!ok || same, "Lean accepted a law that enumeration refutes");
    let row = format!(
        "found\t{}\t{same}\t{}\t{}\t{:?}\t{:?}\t{ms:.2}\t{lean_ms:.0}",
        if ok { "accepted" } else { "refused" },
        search.observations,
        search.window,
        law.cuts(),
        law.statistics()
    );
    (row, ok)
}

fn cases(path: &str) -> Vec<[String; 4]> {
    std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .skip(1)
        .map(|l| {
            let mut f = l.split('\t').map(str::to_owned);
            std::array::from_fn(|_| f.next().unwrap())
        })
        .collect()
}

struct Rng(u64);
impl Rng {
    fn below(&mut self, n: u64) -> u64 {
        // splitmix64
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        (z ^ (z >> 31)) % n
    }

    fn cost(&mut self, depth: u32) -> String {
        if depth == 0 || self.below(5) == 0 {
            return match self.below(5) {
                0 | 1 => "x".into(),
                2 | 3 => "y".into(),
                _ => (self.below(9) as i64 - 4).to_string(),
            };
        }
        let mut arg = || self.cost(depth - 1);
        let (a, b, c, d) = (arg(), arg(), arg(), arg());
        match self.below(7) {
            0 => format!("(+ {a} {b})"),
            1 => format!("(- {a} {b})"),
            2 => format!("(* {a} {b})"),
            3 => format!("(min {a} {b})"),
            4 => format!("(max {a} {b})"),
            5 => format!("(abs {a})"),
            _ => format!("(if (< {a} {b}) {c} {d})"),
        }
    }
}

fn timing() {
    // Median of 15 batches; every path returns per-element absolute distance.
    let cost = PairCost::parse("(abs (- x y))").unwrap();
    let law = PrefixLaw::discover(|x, y| cost.eval(x, y).ok_or("overflow".into()))
        .unwrap()
        .law
        .unwrap();
    let template = InteractionLaw::Stable
        .synthesize(&[(0, 1)])
        .unwrap()
        .unwrap();
    let direct = |xs: &[i64]| -> Vec<i128> {
        xs.iter()
            .map(|&x| xs.iter().map(|&y| i128::from(x.abs_diff(y))).sum::<i128>())
            .collect()
    };
    println!("n\tfound_ns\ttemplate_ns\tdirect_ns");
    for n in [16, 64, 256, 1024, 4096] {
        let mut rng = Rng(n);
        let xs: Vec<_> = (0..n).map(|_| rng.below(20001) as i64 - 10000).collect();
        let paths: [&dyn Fn() -> Vec<i128>; 3] = [
            &|| {
                law.contributions(InteractionLaw::Stable, black_box(&xs))
                    .unwrap()
            },
            &|| template.contributions(black_box(&xs)).unwrap(),
            &|| direct(black_box(&xs)),
        ];
        let expected = paths[2]();
        assert!(paths.iter().all(|p| p() == expected));
        let mut times = [const { Vec::new() }; 3];
        let repeats = (40_000 / (n * n)).max(2);
        for round in 0..15 {
            for i in 0..3 {
                let i = (i + round) % 3;
                let start = Instant::now();
                for _ in 0..repeats {
                    black_box(paths[i]());
                }
                times[i].push(start.elapsed().as_nanos() as u64 / repeats);
            }
        }
        let median = times.map(|mut t| {
            t.sort_unstable();
            t[7]
        });
        println!("{n}\t{}\t{}\t{}", median[0], median[1], median[2]);
    }
}

fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("Trial.lean");
    let columns =
        "law\tlean\tenumeration\tobservations\twindow\tcuts\tstatistics\tsearch_ms\tlean_ms";
    match args[0].as_str() {
        "cases" => {
            println!("split\tname\texpect\tmet\t{columns}");
            for [split, name, expect, source] in cases(&args[1]) {
                let (row, ok) = trial(&PairCost::parse(&source).unwrap(), &file);
                let met = match expect.as_str() {
                    "solve" => ok,
                    "abstain" => row.starts_with("none"),
                    _ => !ok,
                };
                println!("{split}\t{name}\t{expect}\t{met}\t{row}");
            }
        }
        "random" => {
            println!("seed\t{columns}\tcost");
            let first: u64 = args[1].parse().unwrap();
            for seed in first..first + 100 {
                let source = Rng(seed).cost(3);
                let (row, _) = trial(&PairCost::parse(&source).unwrap(), &file);
                println!("{seed}\t{row}\t{source}");
                std::io::stdout().flush().unwrap();
            }
        }
        "mutate" => {
            println!("name\tcut\tmoved\tvalues_change\tlean");
            for [_, name, expect, source] in cases(&args[1]) {
                if expect != "solve" {
                    continue;
                }
                let cost = PairCost::parse(&source).unwrap();
                let law = PrefixLaw::discover(|x, y| cost.eval(x, y).ok_or("overflow".into()))
                    .unwrap()
                    .law;
                let Some(law) = law else { continue };
                for (i, &(a, b)) in law.cuts().iter().enumerate() {
                    for moved in [(a, b + 1), (a, b - 1), (a + 1, b)] {
                        let wrong = law.clone().with_cut(i, moved);
                        let changed = (-60..=60).any(|x| {
                            (-60..=60).any(|y| cost.eval(x, y).map(i128::from) != wrong.value(x, y))
                        });
                        let (ok, _) = lean(&wrong.lean(&cost), &file);
                        assert!(!(ok && changed), "accepted a wrong partition");
                        println!(
                            "{name}\t{a}x{b:+}\t{}x{:+}\t{changed}\t{ok}",
                            moved.0, moved.1
                        );
                    }
                }
            }
        }
        "time" => timing(),
        other => panic!("unknown mode {other}"),
    }
}
