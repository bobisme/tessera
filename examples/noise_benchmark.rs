//! Compare prepared two- and three-literal exclusions on a reused plan.
mod bench_support;
#[path = "bench_support/filter.rs"]
mod filter;
use bench_support::Pure;
use std::hint::black_box;
use tessera::modules::{EffectBindings, EffectGrants, Project};

fn main() {
    let project = Project::load("examples/log-noise.tes").unwrap();
    let grants = EffectGrants::default();
    let tags = ["DEBUG", "TRACE", "INFO"];
    let prepared = tags.map(memchr::memmem::Finder::new);
    println!("entry\tcase\tpath\tcalls\tbytes\tmedian_ns");
    for (entry, n, count) in [
        ("main", 2, false),
        ("count", 2, true),
        ("quiet", 3, false),
        ("quietCount", 3, true),
    ] {
        let linked = project.link_entry(Some(entry), false).unwrap();
        let plan = linked.scalar_plan().unwrap();
        let mut plain = linked.scalar_plan().unwrap();
        plain.disable_data_optimizations();
        eprintln!(
            "{entry}: shared exclusion: {}",
            plan.explain()
                .contains("shared literal search; exclude matches")
        );
        let finders = &prepared[..n];
        for case in ["tiny", "dense", "sparse", "prefix"] {
            let rows = if case == "tiny" { 2 } else { 512 };
            let log = (0..rows)
                .map(|i| {
                    if case == "prefix" {
                        return "DEBUT TRAC INF".repeat(12);
                    }
                    let noise = match case {
                        "tiny" => i == 0,
                        "dense" => i % 97 == 0,
                        _ => i % 97 != 0,
                    };
                    let tag = if noise { tags[i % n] } else { "WARN" };
                    format!("2026-12-21T14:15:16Z {tag} GET /文/λ/{i} 200")
                })
                .collect::<Vec<_>>()
                .join("\n");
            let raw = serde_json::to_string(&(log, "\n")).unwrap();
            filter::measure(entry, case, |path| {
                let raw = black_box(raw.as_str());
                if path == 2 {
                    let (log, sep): (String, String) = serde_json::from_str(raw).unwrap();
                    assert!(!sep.is_empty());
                    let kept = log
                        .split(&sep)
                        .filter(|s| finders.iter().all(|f| f.find(s.as_bytes()).is_none()));
                    return if count {
                        format!("⟨result: Ok({})⟩", kept.count())
                    } else {
                        format!("⟨result: Ok({:?})⟩", kept.collect::<Vec<_>>())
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
}
