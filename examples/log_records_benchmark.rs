//! Count marker-bearing records from a single JSON string and a delimiter.
mod bench_support;
#[path = "bench_support/filter.rs"]
mod filter;
use bench_support::Pure;
use std::hint::black_box;
use tessera::modules::{EffectBindings, EffectGrants, Project};

fn main() {
    let linked = Project::load("examples/log-records.tes")
        .unwrap()
        .link()
        .unwrap();
    let plan = linked.scalar_plan().unwrap();
    let mut plain = linked.scalar_plan().unwrap();
    plain.disable_data_optimizations();
    let explain = plan.explain();
    assert!(explain.contains("direct marker count"), "{explain}");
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
    for (case, log, sep) in [
        ("tiny", "ok\nWARN".into(), "\n"),
        ("mixed", records.join("\n"), "\n"),
        ("unicode", records.join("💡λ"), "💡λ"),
        ("empty_records", "\n".repeat(2048), "\n"),
        ("dense", "ERROR WARN\r\n".repeat(1024), "\r\n"),
        ("single", "x".repeat(128 * 1024), "\n"),
    ] {
        let raw = serde_json::to_string(&(log, sep)).unwrap();
        filter::measure("records", case, |path| {
            let raw = black_box(raw.as_str());
            if path == 2 {
                let (log, sep): (String, String) = serde_json::from_str(raw).unwrap();
                assert!(!sep.is_empty());
                let count = log
                    .split(&sep)
                    .filter(|s| finders.iter().any(|f| f.find(s.as_bytes()).is_some()))
                    .count();
                return format!("⟨result: Ok({count})⟩");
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
