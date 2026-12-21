//! Compare ordered character lookups, including admission and output formatting.
mod bench_support;
use bench_support::{BYTES, CALLS, ENABLED, Pure};
use std::{hint::black_box, sync::atomic::Ordering::Relaxed, time::Instant};
use tessera::modules::{EffectBindings, EffectGrants, Project};

fn rust(path: usize, raw: &str) -> String {
    let (text, positions): (String, Vec<i64>) = serde_json::from_str(raw).unwrap();
    let indexes = positions.into_iter().map(|i| usize::try_from(i).unwrap());
    let answer: String = match path {
        2 => {
            let (mut last, mut start) = (0, 0);
            indexes
                .map(|i| {
                    if i < last {
                        last = 0;
                        start = 0
                    }
                    let mut chars = text[start..].chars();
                    let c = chars.nth(i - last).unwrap();
                    last = i;
                    start = text.len() - chars.as_str().len() - c.len_utf8();
                    c
                })
                .collect()
        }
        3 => {
            let offsets: Vec<_> = text.char_indices().map(|(at, _)| at).collect();
            indexes
                .map(|i| text[offsets[i]..].chars().next().unwrap())
                .collect()
        }
        _ if text.is_ascii() => indexes.map(|i| char::from(text.as_bytes()[i])).collect(),
        _ => {
            let runes: Vec<_> = text.chars().collect();
            indexes.map(|i| runes[i]).collect()
        }
    };
    format!("⟨result: {answer:?}⟩")
}

fn main() {
    let linked = Project::load("examples/rune-gather.tes")
        .unwrap()
        .link()
        .unwrap();
    let plan = linked.scalar_plan().unwrap();
    let mut plain = linked.scalar_plan().unwrap();
    plain.disable_data_optimizations();
    assert!(plan.explain().contains("UTF-8 scalar cursor"));
    assert!(!plain.explain().contains("UTF-8 scalar cursor"));
    let grants = EffectGrants::default();
    let names = [
        "source",
        "adaptive",
        "rust_cursor",
        "rust_offsets",
        "rust_chars",
    ];
    println!("alphabet\tpattern\tscalars\tqueries\tpath\tcalls\tbytes\tmedian_ns");
    for (name, unit) in [("ascii", "abcd"), ("mixed", "aλ文💡")] {
        for (pattern, n) in [
            ("tiny", 8),
            ("ascending", 16384),
            ("repeat", 16384),
            ("random", 16384),
            ("sparse", 16384),
            ("prefix", 16384),
        ] {
            let text = unit.repeat(n / 4);
            let mut seed = 47u32;
            let positions: Vec<usize> = match pattern {
                "repeat" => vec![n - 1; n],
                "random" => (0..n)
                    .map(|_| {
                        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                        (seed >> 16) as usize % n
                    })
                    .collect(),
                "sparse" => vec![0, n - 1, n / 2],
                "prefix" => vec![0, 2, 1],
                _ => (0..n).collect(),
            };
            let raw = serde_json::to_string(&(&text, &positions)).unwrap();
            let run = |path: usize| {
                let raw = black_box(raw.as_str());
                if path >= 2 {
                    return rust(path, raw);
                }
                let mut pure = Pure;
                let mut bindings = EffectBindings::new(&mut pure, &grants, &grants, &grants);
                [&plain, &plan][path]
                    .run(raw, false, &mut bindings)
                    .unwrap()
                    .0
            };
            let expected = run(4);
            let mut batches = [1; 5];
            let mut times = names.map(|_| Vec::with_capacity(10));
            for (path, count) in batches.iter_mut().enumerate() {
                assert_eq!(run(path), expected);
                while *count < 32768 {
                    let start = Instant::now();
                    for _ in 0..*count {
                        black_box(run(path));
                    }
                    if start.elapsed().as_millis() >= 3 {
                        break;
                    }
                    *count *= 2;
                }
            }
            for round in 0..10 {
                for j in 0..5 {
                    let path = (round + j) % 5;
                    let start = Instant::now();
                    for _ in 0..batches[path] {
                        black_box(run(path));
                    }
                    times[path].push(start.elapsed().as_nanos() / batches[path] as u128);
                }
            }
            for (path, label) in names.iter().enumerate() {
                CALLS.store(0, Relaxed);
                BYTES.store(0, Relaxed);
                ENABLED.store(true, Relaxed);
                let answer = run(path);
                ENABLED.store(false, Relaxed);
                assert_eq!(answer, expected);
                times[path].sort_unstable();
                let ns = (times[path][4] + times[path][5]) / 2;
                println!(
                    "{name}\t{pattern}\t{n}\t{}\t{label}\t{}\t{}\t{ns}",
                    positions.len(),
                    CALLS.load(Relaxed),
                    BYTES.load(Relaxed)
                );
            }
        }
    }
}
