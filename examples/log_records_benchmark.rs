//! Count marker-bearing records or return the matching lines with `--matches`.
mod bench_support;
#[path = "bench_support/filter.rs"]
mod filter;
use bench_support::Pure;
use std::hint::black_box;
use tessera::modules::{EffectBindings, EffectGrants, Project};

fn main() {
    let select = std::env::args().any(|arg| arg == "--matches");
    let linked = Project::load(if select {
        "examples/log-matches.tes"
    } else {
        "examples/log-records.tes"
    })
    .unwrap()
    .link()
    .unwrap();
    let plan = linked.scalar_plan().unwrap();
    let mut plain = linked.scalar_plan().unwrap();
    plain.disable_data_optimizations();
    let explain = plan.explain();
    assert!(
        explain.contains("marker filter; no mask buffer"),
        "{explain}"
    );
    assert_eq!(explain.contains("direct marker count"), !select);
    eprintln!("borrowed records: {}", explain.contains("borrowed records"));
    let grants = EffectGrants::default();
    let finders = ["WARN", "FATAL", "ERROR"].map(memchr::memmem::Finder::new);
    let records: Vec<_> = (0..1024)
        .map(|i| {
            let tag = match i % 17 {
                0 => "WARN",
                1 => "ERROR",
                2 => "FATAL",
                _ => "INFO",
            };
            format!(
                "2026-12-21T14:{:02}:00Z {tag} GET /文/λ/{i} \"{}\" 200",
                i % 60,
                "x".repeat(i * 31 % 143)
            )
        })
        .collect();
    println!("entry\tcase\tpath\tcalls\tbytes\tmedian_ns");
    let cases = if select {
        let batch = |rate: usize, sep: &str| {
            (0..1024)
                .map(|i| {
                    let tag = if rate != 0 && i % rate == 0 {
                        ["ERROR", "FATAL", "WARN"][(i / rate) % 3]
                    } else {
                        "INFO"
                    };
                    format!("{tag} /文/λ/{i} \"{}\" 200", "x".repeat(i * 37 % 153))
                })
                .collect::<Vec<_>>()
                .join(sep)
        };
        [
            ("tiny", "ok\nWARN".into(), "\n"),
            ("none", batch(0, "\n"), "\n"),
            ("rare", batch(101, "\n"), "\n"),
            ("mixed", batch(7, "\n"), "\n"),
            ("unicode", batch(7, "💡λ"), "💡λ"),
            ("all", batch(1, "\r\n"), "\r\n"),
        ]
    } else {
        [
            ("tiny", "ok\nWARN".into(), "\n"),
            ("mixed", records.join("\n"), "\n"),
            ("unicode", records.join("💡λ"), "💡λ"),
            ("empty_records", "\n".repeat(2048), "\n"),
            ("dense", "ERROR WARN\r\n".repeat(1024), "\r\n"),
            ("single", "x".repeat(128 * 1024), "\n"),
        ]
    };
    for (case, log, sep) in cases {
        let raw = serde_json::to_string(&(log, sep)).unwrap();
        filter::measure(if select { "matches" } else { "records" }, case, |path| {
            let raw = black_box(raw.as_str());
            if path == 2 {
                let (log, sep): (String, String) = serde_json::from_str(raw).unwrap();
                assert!(!sep.is_empty());
                let matches = log
                    .split(&sep)
                    .filter(|s| finders.iter().any(|f| f.find(s.as_bytes()).is_some()));
                return if select {
                    format!("⟨result: Ok({:?})⟩", matches.collect::<Vec<_>>())
                } else {
                    format!("⟨result: Ok({})⟩", matches.count())
                };
            }
            let mut pure = Pure;
            let mut bindings = EffectBindings::new(&mut pure, &grants, &grants, &grants);
            [&plain, &plan][path]
                .run(raw, false, &mut bindings)
                .unwrap()
                .0
        });
    }
}
