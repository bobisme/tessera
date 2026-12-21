//! One linked plan per entry. Both languages prepare the query inside the timed call.
mod bench_support;
#[path = "bench_support/filter.rs"]
mod filter;
use bench_support::Pure;
use memchr::memmem::Finder;
use std::hint::black_box;
use tessera::modules::{EffectBindings, EffectGrants, Project};

fn search(query: &str) -> impl FnMut(&str) -> bool + '_ {
    let mut finder = None;
    move |line| {
        line.len() >= query.len()
            && finder
                .get_or_insert_with(|| Finder::new(query))
                .find(line.as_bytes())
                .is_some()
    }
}

fn main() {
    let exclude = std::env::args().any(|arg| arg == "--exclude");
    let project = Project::load(if exclude {
        "examples/log-exclude.tes"
    } else {
        "examples/log-query.tes"
    })
    .unwrap();
    let grants = EffectGrants::default();
    println!("entry\tcase\tpath\tcalls\tbytes\tmedian_ns");
    for entry in ["flags", "main", "count"] {
        let linked = project.link_entry(Some(entry), false).unwrap();
        let plan = linked.scalar_plan().unwrap();
        let mut plain = linked.scalar_plan().unwrap();
        plain.disable_data_optimizations();
        eprintln!(
            "{entry}: {}",
            plan.explain()
                .lines()
                .filter(|l| l.contains("map ") || l.contains("marker"))
                .collect::<Vec<_>>()
                .join(" ")
        );
        for (case, query) in [
            ("tiny", "WARN".to_owned()),
            ("rare", "ERROR".to_owned()),
            ("unicode", "λ文".to_owned()),
            if exclude {
                ("common", "INFO".to_owned())
            } else {
                ("long", format!("{}b", "a".repeat(255)))
            },
            if exclude {
                ("absent", "DEBUG".to_owned())
            } else {
                ("oversize", "x".repeat(8192))
            },
        ] {
            let lines: Vec<_> = match case {
                "tiny" | "oversize" => vec!["ok".to_owned(), "WARN".into()],
                "long" => (0..512)
                    .map(|i| {
                        if i % 31 == 0 {
                            query.clone()
                        } else {
                            "a".repeat(300)
                        }
                    })
                    .collect(),
                _ => (0..512)
                    .map(|i| {
                        let tag = if i % 97 == 0 { "ERROR" } else { "INFO" };
                        let route = if i % 7 == 0 { "λ文" } else { "api" };
                        format!("2026-12-21T14:15:16Z {tag} GET /{route}/{i} 200")
                    })
                    .collect(),
            };
            let raw = if entry == "flags" {
                serde_json::to_string(&(lines, query)).unwrap()
            } else {
                serde_json::to_string(&(lines.join("\n"), "\n", query)).unwrap()
            };
            filter::measure(entry, case, |path| {
                let raw = black_box(raw.as_str());
                if path == 2 {
                    if entry == "flags" {
                        let (rows, q): (Vec<String>, String) = serde_json::from_str(raw).unwrap();
                        let mut contains = search(&q);
                        let flags: Vec<_> = rows.iter().map(|s| contains(s) != exclude).collect();
                        return format!("⟨result: {flags:?}⟩");
                    }
                    let (log, sep, q): (String, String, String) =
                        serde_json::from_str(raw).unwrap();
                    assert!(!sep.is_empty());
                    let mut contains = search(&q);
                    let hits = log.split(&sep).filter(|s| contains(s) != exclude);
                    return if entry == "count" {
                        format!("⟨result: Ok({})⟩", hits.count())
                    } else {
                        format!("⟨result: Ok({:?})⟩", hits.collect::<Vec<_>>())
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
