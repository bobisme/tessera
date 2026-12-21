//! Compare repeated calls and a tiny call that rebuilds the scalar plan.
mod bench_support;
#[path = "bench_support/filter.rs"]
mod filter;
use bench_support::Pure;
use std::hint::black_box;
use tessera::modules::{EffectBindings, EffectGrants, Project};

fn main() {
    let project = Project::load("examples/log-error.tes").unwrap();
    let grants = EffectGrants::default();
    let prepare = || memchr::memmem::Finder::new(black_box("ERROR")).into_owned();
    let finder = prepare();
    println!("entry\tcase\tpath\tcalls\tbytes\tmedian_ns");
    for entry in ["flags", "main", "count"] {
        let linked = project.link_entry(Some(entry), false).unwrap();
        let plan = linked.scalar_plan().unwrap();
        let mut plain = linked.scalar_plan().unwrap();
        plain.disable_data_optimizations();
        eprintln!(
            "{entry}: prepared literal: {}",
            plan.explain().contains("prepared literal")
        );
        for case in ["replan", "tiny", "rare", "prefix", "all"] {
            let lines: Vec<_> = match case {
                "tiny" | "replan" => vec!["ok".into(), "ERROR".into()],
                "prefix" => vec!["ERRO".repeat(64); 512],
                _ => (0..512)
                    .map(|i| {
                        let tag = if case == "all" || i % 97 == 0 {
                            "ERROR"
                        } else {
                            "INFO"
                        };
                        format!("2026-12-21T14:15:16Z {tag} GET /文/λ/{i} 200")
                    })
                    .collect(),
            };
            let raw = if entry == "flags" {
                serde_json::to_string(&[lines]).unwrap()
            } else {
                serde_json::to_string(&(lines.join("\n"), "\n")).unwrap()
            };
            filter::measure(entry, case, |path| {
                let raw = black_box(raw.as_str());
                if path == 2 {
                    let fresh = (case == "replan").then(prepare);
                    let search = fresh.as_ref().unwrap_or(&finder);
                    if entry == "flags" {
                        let [rows]: [Vec<String>; 1] = serde_json::from_str(raw).unwrap();
                        let flags: Vec<_> = rows
                            .iter()
                            .map(|s| search.find(s.as_bytes()).is_some())
                            .collect();
                        return format!("⟨result: {flags:?}⟩");
                    }
                    let (log, sep): (String, String) = serde_json::from_str(raw).unwrap();
                    assert!(!sep.is_empty());
                    let hits = log
                        .split(&sep)
                        .filter(|s| search.find(s.as_bytes()).is_some());
                    return if entry == "count" {
                        format!("⟨result: Ok({})⟩", hits.count())
                    } else {
                        format!("⟨result: Ok({:?})⟩", hits.collect::<Vec<_>>())
                    };
                }
                let mut pure = Pure;
                let mut bindings = EffectBindings::new(&mut pure, &grants, &grants, &grants);
                let fresh = (case == "replan").then(|| {
                    let mut p = linked.scalar_plan().unwrap();
                    if path == 0 {
                        p.disable_data_optimizations()
                    }
                    p
                });
                fresh
                    .as_ref()
                    .unwrap_or([&plain, &plan][path])
                    .run(raw, false, &mut bindings)
                    .unwrap()
                    .0
            });
        }
    }
}
