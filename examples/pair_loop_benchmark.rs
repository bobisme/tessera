//! Ordinary quadratic folds: source loop, planned, and two Rust versions.
//! Protocol: notes/investigations/bn-29n3/protocol.md
use std::{hint::black_box, time::Instant};
use tessera::modules::{Capability, EffectBindings, EffectGrants, EffectProvider, Project};

struct Pure;
impl EffectProvider for Pure {
    fn supports(&self, _: Capability) -> bool {
        false
    }
}

fn render(rows: Option<Vec<i64>>) -> String {
    let rows: Vec<_> = rows.unwrap().iter().map(i64::to_string).collect();
    format!("⟨result: [{}]⟩", rows.join(", "))
}

fn parse(raw: &str) -> Vec<i64> {
    let [xs]: [Vec<i64>; 1] = serde_json::from_str(raw).unwrap();
    xs
}

fn add(rows: impl Iterator<Item = Option<i64>>) -> Option<i64> {
    let mut total = 0i64;
    for row in rows {
        total = total.checked_add(row?)?;
    }
    Some(total)
}

/// The same checked loop as the Tessera source.
fn direct(entry: &str, raw: &str) -> String {
    let xs = parse(raw);
    let distance = |x: i64, y: i64| {
        if x < y {
            y.checked_sub(x)
        } else {
            x.checked_sub(y)
        }
    };
    let cost = |x: i64, y: i64| match entry {
        "distances" => distance(x, y),
        "main" if y < x => distance(x, y)?.checked_mul(distance(x, y)?),
        "main" => 3i64.checked_mul(distance(x, y)?),
        "rank" => Some(i64::from(y < x)),
        "crossing" => x
            .checked_abs()?
            .checked_mul(y.checked_abs()?)?
            .checked_add(distance(x, y)?),
        _ => Some(if y.checked_mul(y)? < x { y } else { 0 }),
    };
    render(
        xs.iter()
            .map(|&x| add(xs.iter().map(|&y| cost(x, y))))
            .collect(),
    )
}

/// Hand-written sorted prefix sums for absolute distance.
fn sorted(raw: &str) -> String {
    let xs = parse(raw);
    let mut ys = xs.clone();
    ys.sort_unstable();
    let mut sums = vec![0i64];
    for y in &ys {
        sums.push(sums[sums.len() - 1].checked_add(*y).unwrap());
    }
    let n = ys.len();
    render(
        xs.iter()
            .map(|&x| {
                let k = ys.partition_point(|&y| y < x);
                let below = x.checked_mul(k as i64)?.checked_sub(sums[k])?;
                let above = sums[n].checked_sub(sums[k])?;
                let above = above.checked_sub(x.checked_mul((n - k) as i64)?)?;
                below.checked_add(above)
            })
            .collect(),
    )
}

fn numbers(n: u64, width: u64) -> Vec<i64> {
    let mut state = n;
    (0..n)
        .map(|_| {
            state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut z = state;
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            ((z ^ (z >> 31)) % (2 * width + 1)) as i64 - width as i64
        })
        .collect()
}

fn timestamps() -> Vec<i64> {
    let out = std::process::Command::new("git")
        .args(["show", "0541a5cb:.bones/events/2026-12.events"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    let mut times: Vec<_> = text
        .lines()
        .filter_map(|l| l.split('\t').next()?.parse().ok())
        .collect();
    times.reverse();
    times.truncate(4096);
    times
}

fn main() {
    let project = Project::load("examples/pair-loops.tes").unwrap();
    let grants = EffectGrants::default();
    println!("entry\tcase\tn\tsource_ns\tplanned_ns\trust_loop_ns\trust_sorted_ns");
    let mut cases = Vec::new();
    for entry in ["distances", "main", "rank", "crossing", "quadratic"] {
        for n in [2, 8, 16, 64, 512, 4096] {
            cases.push((entry, "random", numbers(n, 10_000)));
        }
    }
    cases.push(("distances", "timestamps", timestamps()));
    // One distant value. Its square fits, but the bound assumes every value
    // in the range is that far away.
    let mut wide = numbers(64, 10_000);
    wide[0] = -1_200_000_000;
    cases.push(("main", "declined", wide));
    for (entry, case, xs) in cases {
        let raw = serde_json::to_string(&[&xs]).unwrap();
        let linked = project.link_entry(Some(entry), false).unwrap();
        let planned = linked.scalar_plan().unwrap();
        let mut source = linked.scalar_plan().unwrap();
        source.disable_data_optimizations();
        let run = |path: usize| match path {
            2 => direct(entry, &raw),
            3 => sorted(&raw),
            _ => {
                let mut pure = Pure;
                let mut bindings = EffectBindings::new(&mut pure, &grants, &grants, &grants);
                let plan = if path == 0 { &source } else { &planned };
                plan.run(&raw, false, &mut bindings).unwrap().0
            }
        };
        let paths = if entry == "distances" { 4 } else { 3 };
        let expected = run(2);
        let mut counts = vec![1u32; paths];
        for (path, count) in counts.iter_mut().enumerate() {
            assert_eq!(run(path), expected, "{entry} {case}");
            loop {
                let start = Instant::now();
                for _ in 0..*count {
                    black_box(run(path));
                }
                if start.elapsed().as_micros() > 2_000 || *count > 1 << 16 {
                    break;
                }
                *count *= 2;
            }
        }
        // The source loop takes seconds at 4,096 values.
        let rounds = if xs.len() > 1000 { 3 } else { 15 };
        let mut times = vec![Vec::new(); paths];
        for round in 0..rounds {
            for j in 0..paths {
                let path = (round + j) % paths;
                let start = Instant::now();
                for _ in 0..counts[path] {
                    black_box(run(path));
                }
                times[path].push(start.elapsed().as_nanos() / u128::from(counts[path]));
            }
        }
        let mut row = format!("{entry}\t{case}\t{}", xs.len());
        for t in &mut times {
            t.sort_unstable();
            row += &format!("\t{}", t[rounds / 2]);
        }
        println!("{row}{}", if paths == 3 { "\t-" } else { "" });
    }
}
