//! Use --runtime for a changing required query. --history uses pinned
//! task titles for runtime queries and commit subjects for literal pairs.
mod bench_support;
#[path = "bench_support/filter.rs"]
mod filter;
use bench_support::Pure;
use std::hint::black_box;
use tessera::modules::{EffectBindings, EffectGrants, Project};

fn main() {
    if std::env::args().any(|s| s == "--runtime") {
        bench::<true>()
    } else {
        bench::<false>()
    }
}

fn bench<const RUNTIME: bool>() {
    let history = std::env::args().any(|s| s == "--history");
    let (required, forbidden) = if history && RUNTIME {
        ("array", "native")
    } else if history {
        ("Add", "test")
    } else {
        ("ERROR", "/health")
    };
    let cases = if history && RUNTIME {
        let output = std::process::Command::new("git")
            .args(["show", "716414c2261f:.bones/events/2026-12.events"])
            .output()
            .unwrap();
        assert!(output.status.success());
        let events = String::from_utf8(output.stdout).unwrap();
        let titles: Vec<_> = events
            .lines()
            .filter_map(|line| {
                let (_, rest) = line.split_once("\titem.create\t")?;
                let data: serde_json::Value =
                    serde_json::from_str(rest.split('\t').nth(1).unwrap()).unwrap();
                Some(data["title"].as_str().unwrap().to_owned())
            })
            .collect();
        assert!(!titles.is_empty());
        eprintln!(
            "{} titles, {} required, {} kept",
            titles.len(),
            titles.iter().filter(|s| s.contains(required)).count(),
            titles
                .iter()
                .filter(|s| s.contains(required) && !s.contains(forbidden))
                .count()
        );
        vec![("titles", titles.join("\n"))]
    } else if history {
        let output = std::process::Command::new("git")
            .args(["log", "--format=%s", "27c381a16a79"])
            .output()
            .unwrap();
        assert!(output.status.success());
        let log = String::from_utf8(output.stdout).unwrap();
        assert_eq!(log.lines().count(), 462);
        vec![("history", log.trim_end_matches('\n').to_owned())]
    } else {
        ["tiny", "dense", "sparse", "blocked", "prefix"]
            .map(|case| {
                let n = if case == "tiny" { 2 } else { 512 };
                let log = (0..n)
                    .map(|i| {
                        let rare = i % 97 == 0;
                        let (tag, route) = match case {
                            "prefix" => ("ERROERROERROR", "/healt/healt"),
                            "blocked" if !rare => ("ERROR", "/health"),
                            "sparse" if !rare => ("INFO", "/文"),
                            "dense" if rare => ("ERROR", "/health"),
                            "tiny" if rare => ("INFO", "/health"),
                            _ => ("ERROR", "/文"),
                        };
                        format!("2026-12-21T14:15:16Z {tag} GET {route}/λ/{i} 500")
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                (case, log)
            })
            .to_vec()
    };
    let grants = EffectGrants::default();
    let [yes, no] = [required, forbidden].map(memchr::memmem::Finder::new);
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("main.tes");
    println!("entry\tcase\tpath\tcalls\tbytes\tmedian_ns");
    for reverse in [false, true] {
        let (source, a) = if RUNTIME {
            (
                include_str!("log-query-clean.tes"),
                "text.find(line, query) ≠ None()",
            )
        } else {
            (
                include_str!("log-actionable.tes"),
                r#"text.find(line, "ERROR") ≠ None()"#,
            )
        };
        let b = r#"text.find(line, "/health") = None()"#;
        let source = if reverse {
            source.replace(&format!("{a} ∧ {b}"), &format!("{b} ∧ {a}"))
        } else {
            source.to_owned()
        };
        std::fs::write(
            &file,
            source
                .replace("ERROR", required)
                .replace("/health", forbidden),
        )
        .unwrap();
        let project = Project::load(&file).unwrap();
        for entry in ["main", "count"] {
            let linked = project.link_entry(Some(entry), false).unwrap();
            let plan = linked.scalar_plan().unwrap();
            let mut plain = linked.scalar_plan().unwrap();
            plain.disable_data_optimizations();
            let label = if reverse {
                format!("{entry}-reverse")
            } else {
                entry.to_owned()
            };
            eprintln!(
                "{label}: mixed search: {}",
                plan.explain().contains(if RUNTIME {
                    "query and literal"
                } else {
                    "ordered literal pair"
                })
            );
            for (case, log) in &cases {
                let raw = if RUNTIME {
                    let q = if *case == "prefix" {
                        "ERROERROR"
                    } else {
                        required
                    };
                    serde_json::to_string(&(log, "\n", q)).unwrap()
                } else {
                    serde_json::to_string(&(log, "\n")).unwrap()
                };
                filter::measure(&label, case, |path| {
                    let raw = black_box(raw.as_str());
                    if path == 2 {
                        let (log, sep, q): (String, String, String) = if RUNTIME {
                            serde_json::from_str(raw).unwrap()
                        } else {
                            let (log, sep) = serde_json::from_str(raw).unwrap();
                            (log, sep, String::new())
                        };
                        let mut prepared = None;
                        let mut matches = |bytes: &[u8]| {
                            if RUNTIME {
                                bytes.len() >= q.len()
                                    && prepared
                                        .get_or_insert_with(|| memchr::memmem::Finder::new(&q))
                                        .find(bytes)
                                        .is_some()
                            } else {
                                yes.find(bytes).is_some()
                            }
                        };
                        assert!(!sep.is_empty());
                        let kept = log.split(&sep).filter(|s| {
                            let bytes = s.as_bytes();
                            #[allow(
                                clippy::if_same_then_else,
                                reason = "measure both short-circuit orders"
                            )]
                            if reverse {
                                no.find(bytes).is_none() && matches(bytes)
                            } else {
                                matches(bytes) && no.find(bytes).is_none()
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
