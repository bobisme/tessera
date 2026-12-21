//! Full-call comparison, including JSON admission and output rendering.
mod bench_support;
#[path = "bench_support/filter.rs"]
mod filter;
use bench_support::Pure;
use std::hint::black_box;
use tessera::modules::{EffectBindings, EffectGrants, Project};

fn main() {
    let project = Project::load("examples/log-filter.tes").unwrap();
    let grants = EffectGrants::default();
    let finders = ["ERROR", "WARN", "FATAL"].map(memchr::memmem::Finder::new);
    println!("entry\tcase\tpath\tcalls\tbytes\tmedian_ns");
    for entry in ["main", "count", "scoped"] {
        let linked = project.link_entry(Some(entry), false).unwrap();
        let plan = linked.scalar_plan().unwrap();
        let mut plain = linked.scalar_plan().unwrap();
        plain.disable_data_optimizations();
        let explain = plan.explain();
        eprintln!(
            "{entry}: {}",
            explain
                .lines()
                .filter(|l| l.contains("ordered")
                    || l.contains("filter ")
                    || l.contains("selection pushed")
                    || l.contains("marker"))
                .collect::<Vec<_>>()
                .join(" ")
        );
        for (case, rows, rate) in [
            ("tiny", 3, 2),
            ("mixed", 1024, 9),
            ("none", 1024, 0),
            ("all", 1024, 1),
        ] {
            let lines: Vec<_> = (0..rows)
                .map(|i| {
                    let tag = if rate != 0 && i % rate == 0 {
                        ["WARN", "FATAL", "ERROR"][(i / rate) % 3]
                    } else {
                        "INFO"
                    };
                    format!(
                        "2026-12-21T12:{:02}:00Z {tag} request={i} GET /文/λ/{} 200",
                        i % 60,
                        "x".repeat(i * 47 % 151)
                    )
                })
                .collect();
            let raw = serde_json::to_string(&[lines]).unwrap();
            let run = |path: usize| {
                let raw = black_box(raw.as_str());
                if path == 2 {
                    let [rows]: [Vec<String>; 1] = serde_json::from_str(raw).unwrap();
                    let matches = rows
                        .iter()
                        .filter(|line| finders.iter().any(|f| f.find(line.as_bytes()).is_some()));
                    return if entry == "count" {
                        format!("⟨result: {}⟩", matches.count())
                    } else {
                        format!("⟨result: {:?}⟩", matches.collect::<Vec<_>>())
                    };
                }
                let mut pure = Pure;
                let mut bindings = EffectBindings::new(&mut pure, &grants, &grants, &grants);
                [&plain, &plan][path]
                    .run(raw, false, &mut bindings)
                    .unwrap()
                    .0
            };
            filter::measure(entry, case, run);
        }
    }
}
