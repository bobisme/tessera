//! Two runtime queries, plus unchanged literal controls. --history reserves
//! task descriptions for a separate count comparison after implementation.
mod bench_support;
#[path = "bench_support/filter.rs"]
mod filter;
use bench_support::Pure;
use memchr::memmem::Finder;
use std::hint::black_box;
use tessera::modules::{EffectBindings, EffectGrants, Project};

fn lazy(q: &str) -> impl FnMut(&[u8]) -> bool + '_ {
    let mut finder = None;
    move |s| {
        s.len() >= q.len()
            && finder
                .get_or_insert_with(|| Finder::new(q))
                .find(s)
                .is_some()
    }
}

fn history() -> String {
    let output = std::process::Command::new("git")
        .args(["show", "b04a8c3868e2:.bones/events/2026-12.events"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let events = String::from_utf8(output.stdout).unwrap();
    let rows: Vec<_> = events
        .lines()
        .filter_map(|line| {
            let (_, rest) = line.split_once("\titem.create\t")?;
            let data: serde_json::Value = serde_json::from_str(rest.split('\t').nth(1)?).unwrap();
            Some(data["description"].as_str()?.replace('\n', " "))
        })
        .collect();
    assert!(!rows.is_empty());
    eprintln!(
        "{} descriptions, {} contain array, {} remain",
        rows.len(),
        rows.iter().filter(|s| s.contains("array")).count(),
        rows.iter()
            .filter(|s| s.contains("array") && !s.contains("native"))
            .count()
    );
    rows.join("\n")
}

fn main() {
    let held = std::env::args().any(|a| a == "--history").then(history);
    let grants = EffectGrants::default();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("main.tes");
    let batch = |dense: bool| {
        (0..512)
            .map(|i| {
                let route = if (i % 97 == 0) == dense {
                    "/health"
                } else {
                    "/文"
                };
                format!("ERROR GET {route}/λ/{i} 500")
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    let dense = batch(true);
    let sparse = batch(false);
    let long = "x".repeat(8192);
    let yes = Finder::new("ERROR");
    let no = Finder::new("/health");
    println!("entry\tcase\tpath\tcalls\tbytes\tmedian_ns");
    for (mode, source) in [
        ("dual", include_str!("log-queries.tes").to_owned()),
        (
            "reverse",
            include_str!("log-queries.tes").replace(
                "text.find(line, query) ≠ None() ∧ text.find(line, omit) = None()",
                "text.find(line, omit) = None() ∧ text.find(line, query) ≠ None()",
            ),
        ),
        ("literal", include_str!("log-actionable.tes").to_owned()),
    ] {
        let literal = mode == "literal";
        let reverse = mode == "reverse";
        std::fs::write(&file, source).unwrap();
        let project = Project::load(&file).unwrap();
        for entry in ["main", "count"] {
            if held.is_some() && (literal || entry == "main") {
                continue;
            }
            let linked = project.link_entry(Some(entry), false).unwrap();
            let plan = linked.scalar_plan().unwrap();
            let mut plain = linked.scalar_plan().unwrap();
            plain.disable_data_optimizations();
            eprintln!(
                "{mode}-{entry}: {}",
                plan.explain().lines().find(|l| l.contains("map ")).unwrap()
            );
            let cases = if let Some(log) = &held {
                vec![("history", log.as_str(), "array", "native")]
            } else {
                let mut cases = vec![
                    ("tiny", "INFO\nERROR", "ERROR", "/health"),
                    ("dense", &dense, "ERROR", "/health"),
                ];
                if !literal {
                    cases.push(("sparse", &sparse, "λ", "health"));
                    cases.push(if reverse {
                        ("skip", "ok\nok", &long, "ok")
                    } else {
                        ("skip", "ok\nok", "no", &long)
                    });
                }
                cases
            };
            for (case, log, a, b) in cases {
                let raw = if literal {
                    serde_json::to_string(&(log, "\n")).unwrap()
                } else {
                    serde_json::to_string(&(log, "\n", a, b)).unwrap()
                };
                filter::measure(&format!("{mode}-{entry}"), case, |path| {
                    let raw = black_box(raw.as_str());
                    if path == 2 {
                        let (log, sep, a, b): (String, String, String, String) = if literal {
                            let (log, sep) = serde_json::from_str(raw).unwrap();
                            (log, sep, String::new(), String::new())
                        } else {
                            serde_json::from_str(raw).unwrap()
                        };
                        assert!(!sep.is_empty());
                        let mut required = lazy(&a);
                        let mut omitted = lazy(&b);
                        let kept = log.split(&sep).filter(|line| {
                            let s = line.as_bytes();
                            #[expect(
                                clippy::if_same_then_else,
                                reason = "match the source order of lazy finder preparation"
                            )]
                            if literal {
                                yes.find(s).is_some() && no.find(s).is_none()
                            } else if reverse {
                                !omitted(s) && required(s)
                            } else {
                                required(s) && !omitted(s)
                            }
                        });
                        return if entry == "count" {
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
}
