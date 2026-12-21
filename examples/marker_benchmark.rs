//! Compare full calls and isolate the scan on already admitted lines.
mod bench_support;
#[path = "../src/composite/scalars/data_plan/markers/scan.rs"]
mod scan;
use bench_support::{BYTES, CALLS, ENABLED, Pure};
use std::{hint::black_box, sync::atomic::Ordering::Relaxed, time::Instant};
use tessera::modules::{EffectBindings, EffectGrants, Project};

fn main() {
    let linked = Project::load("examples/log-markers.tes")
        .unwrap()
        .link()
        .unwrap();
    let plan = linked.scalar_plan().unwrap();
    let mut source = linked.scalar_plan().unwrap();
    source.disable_data_optimizations();
    assert!(plan.explain().contains("shared literal search"));
    assert!(!source.explain().contains("shared literal search"));
    let grants = EffectGrants::default();
    let needles = ["ERROR", "WARN", "FATAL"];
    let markers = scan::Markers::new(&needles);
    let finders = needles.map(memchr::memmem::Finder::new);
    let classify = |lines: &[String], shared: bool| -> Vec<bool> {
        lines
            .iter()
            .map(|s| {
                if shared {
                    markers.contains(s.as_bytes())
                } else {
                    finders.iter().any(|f| f.find(s.as_bytes()).is_some())
                }
            })
            .collect()
    };
    let names = [
        "source",
        "optimized",
        "rust_separate",
        "rust_shared",
        "scan_separate",
        "scan_shared",
    ];
    println!("case\trows\tpath\tcalls\tbytes\tmedian_ns");
    for case in ["short", "early", "rare", "long", "common", "choices"] {
        let lines: Vec<String> = if case == "choices" {
            include_str!("../performance/frozen/specialize/choices.log")
                .lines()
                .map(str::to_owned)
                .collect()
        } else {
            (0..512)
                .map(|i| match case {
                    "short" => "ok".into(),
                    "early" => format!("ERROR request {i} failed"),
                    "common" => "EFW".repeat(100),
                    "long" => "abcdefghλ文".repeat(320),
                    _ => format!(
                        "2026-12-20T12:00:00Z INFO GET /v1/λ/{i} 200 {}",
                        if i % 97 == 0 { "WARN" } else { "" }
                    ),
                })
                .collect()
        };
        let raw = serde_json::to_string(&[&lines]).unwrap();
        let expected = classify(&lines, false);
        assert_eq!(expected, classify(&lines, true));
        let full = |path: usize| {
            let raw = black_box(raw.as_str());
            if path >= 2 {
                let [rows]: [Vec<String>; 1] = serde_json::from_str(raw).unwrap();
                return format!("⟨result: {:?}⟩", classify(&rows, path == 3));
            }
            let mut pure = Pure;
            let mut bindings = EffectBindings::new(&mut pure, &grants, &grants, &grants);
            [&source, &plan][path]
                .run(raw, false, &mut bindings)
                .unwrap()
                .0
        };
        for path in 0..4 {
            assert_eq!(full(path), format!("⟨result: {expected:?}⟩"))
        }
        let run = |path: usize| {
            if path >= 4 {
                black_box(classify(black_box(&lines), path == 5));
            } else {
                black_box(full(path));
            }
        };
        let mut counts = [1; 6];
        let mut samples = names.map(|_| Vec::with_capacity(12));
        let time = |path, count| {
            let start = Instant::now();
            for _ in 0..count {
                run(path)
            }
            start.elapsed().as_nanos()
        };
        for (path, count) in counts.iter_mut().enumerate() {
            while *count < 65536 && time(path, *count) < 3_000_000 {
                *count *= 2
            }
        }
        for round in 0..12 {
            for j in 0..names.len() {
                let path = (round + j) % names.len();
                samples[path].push(time(path, counts[path]) / counts[path] as u128);
            }
        }
        for (path, name) in names.iter().enumerate() {
            BYTES.store(0, Relaxed);
            CALLS.store(0, Relaxed);
            ENABLED.store(true, Relaxed);
            run(path);
            ENABLED.store(false, Relaxed);
            let times = &mut samples[path];
            times.sort_unstable();
            println!(
                "{case}\t{}\t{name}\t{}\t{}\t{}",
                lines.len(),
                CALLS.load(Relaxed),
                BYTES.load(Relaxed),
                (times[5] + times[6]) / 2
            );
        }
    }
}
