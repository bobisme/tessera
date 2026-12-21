use tessera::modules::{Capability, EffectBindings, EffectGrants, EffectProvider, Project};
struct Pure;

#[test]
fn borrowed_split_matches_nonoverlapping_utf8_boundaries() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("main.tes");
    // An empty needle retains every record, exposing leading, interior
    // and trailing empties as well as any misplaced boundary.
    std::fs::write(
        &file,
        include_str!("../examples/log-error.tes").replace("ERROR", ""),
    )
    .unwrap();
    let project = Project::load(&file).unwrap();
    let grants = EffectGrants::default();
    let mut pure = Pure;
    let mut bindings = EffectBindings::new(&mut pure, &grants, &grants, &grants);
    for entry in ["main", "count"] {
        let linked = project.link_entry(Some(entry), false).unwrap();
        let plan = linked.scalar_plan().unwrap();
        assert!(plan.explain().contains("borrowed records"));
        for (log, sep) in [
            ("aaaaaaa", "aa"),
            ("abababa", "aba"),
            ("abcabcab", "abc"),
            ("ZEEEEZEZEE", "EZ"),
            ("💡👩💡👨👨👨👨", "💡"),
            ("\r\n\rx\r\n\r\n", "\r\n"),
            ("λμλλλλλ", "λλ"),
            ("λμλ", "λ"),
            ("👩💡💡👨💡", "💡"),
            ("文文字文", "文"),
            ("", "💡"),
            ("a\0b\0", "\0"),
            ("💡λ💡λ💡", "💡λ"),
            ("x", ""),
            ("a", "aaaa"),
        ] {
            let raw = serde_json::to_string(&(log, sep)).unwrap();
            assert_eq!(
                plan.run(&raw, false, &mut bindings).unwrap(),
                plan.reference(&raw, false, &mut bindings).unwrap(),
                "{entry} {raw}"
            );
        }
    }
}

#[test]
fn two_runtime_queries_follow_their_own_scope_and_order() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("main.tes");
    let grants = EffectGrants::default();
    let mut pure = Pure;
    let mut bindings = EffectBindings::new(&mut pure, &grants, &grants, &grants);
    let rows = [
        "",
        "ERROR /health",
        "ERROR /api",
        "λ文",
        "λ",
        "λ文",
        "a\0b",
        "e\u{301}",
        "é",
        "",
    ];
    let log = rows.join("💡");
    let long = "x".repeat(8192);
    let a = "text.find(line, query) ≠ None()";
    let b = "text.find(line, omit) = None()";
    for (expr, order) in [
        (format!("{a} ∧ {b}"), "require then exclude"),
        (format!("{b} ∧ {a}"), "exclude then require"),
    ] {
        let mut source =
            include_str!("../examples/log-queries.tes").replace(&format!("{a} ∧ {b}"), &expr);
        source.push_str(&format!("\nflags(lines,queries,omissions) : Seq String × Seq String × Seq String → Seq (Seq (Seq Bool)) ← map(query ↦ map(omit ↦ map(line ↦ {expr}, lines), omissions), queries)\n"));
        std::fs::write(&file, &source).unwrap();
        let project = Project::load(&file).unwrap();
        for entry in ["main", "count", "flags"] {
            let linked = project.link_entry(Some(entry), false).unwrap();
            let plan = linked.scalar_plan().unwrap();
            let explain = plan.explain();
            assert!(
                explain.contains(&format!("two runtime queries; {order}")),
                "{entry} {expr}"
            );
            assert_eq!(explain.contains("borrowed records"), entry != "flags");
            assert_eq!(explain.contains("direct marker count"), entry == "count");
            let mut strict = linked.scalar_plan().unwrap();
            strict.require_verified_optimizations();
            assert!(!strict.explain().contains("two runtime queries"));
            if entry == "flags" {
                let raw =
                    serde_json::to_string(&(rows, ["λ", "", "ERROR"], ["文", "/health", "", "λ"]))
                        .unwrap();
                assert_eq!(
                    plan.run(&raw, false, &mut bindings).unwrap(),
                    plan.reference(&raw, false, &mut bindings).unwrap()
                );
                continue;
            }
            for (query, omit) in [
                ("ERROR", "/health"),
                ("λ", "文"),
                ("λ", "λ"),
                ("", "é"),
                ("a\0", "x"),
                ("λ", ""),
                (&long, ""),
                ("missing", &long),
                ("ERROR", "api"),
            ] {
                let raw = serde_json::to_string(&(&log, "💡", query, omit)).unwrap();
                let kept: Vec<_> = rows
                    .iter()
                    .filter(|s| s.contains(query) && !s.contains(omit))
                    .collect();
                let expected = plan.reference(&raw, false, &mut bindings).unwrap();
                assert_eq!(
                    expected.0,
                    if entry == "main" {
                        format!("⟨result: Ok({kept:?})⟩")
                    } else {
                        format!("⟨result: Ok({})⟩", kept.len())
                    }
                );
                assert_eq!(plan.run(&raw, false, &mut bindings).unwrap(), expected);
                assert_eq!(strict.run(&raw, false, &mut bindings).unwrap(), expected);
                assert_eq!(
                    plan.run(&raw, true, &mut bindings),
                    plan.reference(&raw, true, &mut bindings)
                );
            }
        }
        for altered in [
            expr.replace("line, omit", "line, line"),
            expr.replace("line, query", "line, line"),
            expr.replace(" ∧ ", " ∨ "),
            format!("{expr} ∧ line[99] = 'x'"),
        ] {
            std::fs::write(&file, source.replace(&expr, &altered)).unwrap();
            let linked = Project::load(&file).unwrap().link().unwrap();
            let plan = linked.scalar_plan().unwrap();
            assert!(!plan.explain().contains("two runtime queries"));
            for raw in [r#"["ab","\n","a","b"]"#, r#"["ac","\n","a","b"]"#] {
                let expected = plan.reference(raw, false, &mut bindings);
                assert_eq!(
                    expected.is_err(),
                    altered.contains("99") && raw.contains("ac")
                );
                assert_eq!(plan.run(raw, false, &mut bindings), expected);
            }
        }
    }
}

#[test]
fn runtime_inclusion_with_fixed_exclusion() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("main.tes");
    let grants = EffectGrants::default();
    let mut pure = Pure;
    let mut bindings = EffectBindings::new(&mut pure, &grants, &grants, &grants);
    let rows = [
        "",
        "ERROR /health",
        "ERROR /api",
        "/health",
        "ERROR /api",
        "λ文",
        "文λ",
        "é",
        "e\u{301}",
        "",
    ];
    let required = "text.find(line, query) ≠ None()";
    let forbidden = r#"text.find(line, "/health") = None()"#;
    for (expr, order) in [
        (format!("{required} ∧ {forbidden}"), "require then exclude"),
        (format!("{forbidden} ∧ {required}"), "exclude then require"),
    ] {
        let mut source = include_str!("../examples/log-query-clean.tes")
            .replace(&format!("{required} ∧ {forbidden}"), &expr);
        source.push_str(&format!("\nflags(lines,queries) : Seq String × Seq String → Seq (Seq Bool) ← map(query ↦ map(line ↦ {expr}, lines), queries)\n"));
        std::fs::write(&file, &source).unwrap();
        let project = Project::load(&file).unwrap();
        let long = "x".repeat(8192);
        let queries = ["ERROR", "λ", "/health", "", "e\u{301}", "é", &long, "ERROR"];
        for entry in ["flags", "main", "count"] {
            let linked = project.link_entry(Some(entry), false).unwrap();
            let plan = linked.scalar_plan().unwrap();
            let explain = plan.explain();
            assert!(
                explain.contains(&format!("query and literal; {order}")),
                "{entry} {expr}"
            );
            assert_eq!(explain.contains("borrowed records"), entry != "flags");
            assert_eq!(explain.contains("direct marker count"), entry == "count");
            let mut strict = linked.scalar_plan().unwrap();
            strict.require_verified_optimizations();
            assert!(!strict.explain().contains("query and literal"));
            let inputs = if entry == "flags" {
                vec![serde_json::to_string(&(rows, queries)).unwrap()]
            } else {
                queries
                    .iter()
                    .map(|q| serde_json::to_string(&(rows.join("💡"), "💡", q)).unwrap())
                    .collect()
            };
            for raw in inputs {
                let expected = plan.reference(&raw, false, &mut bindings).unwrap();
                assert_eq!(plan.run(&raw, false, &mut bindings).unwrap(), expected);
                assert_eq!(strict.run(&raw, false, &mut bindings).unwrap(), expected);
                assert_eq!(
                    plan.run(&raw, true, &mut bindings),
                    plan.reference(&raw, true, &mut bindings)
                );
            }
        }
        for altered in [
            expr.replace("line, query", "line, line"),
            expr.replace(" ∧ ", " ∨ "),
            expr.replace("≠", "="),
            format!("{expr} ∧ line[99] = 'x'"),
        ] {
            std::fs::write(&file, source.replace(&expr, &altered)).unwrap();
            let linked = Project::load(&file).unwrap().link().unwrap();
            let plan = linked.scalar_plan().unwrap();
            assert!(!plan.explain().contains("query and literal"));
            for raw in [
                r#"["ERROR /health","💡","ERROR"]"#,
                r#"["ERROR /api","💡","ERROR"]"#,
            ] {
                let expected = plan.reference(raw, false, &mut bindings);
                assert_eq!(
                    expected.is_err(),
                    altered.contains("99") && raw.contains("api")
                );
                assert_eq!(plan.run(raw, false, &mut bindings), expected);
            }
        }
    }
}

#[test]
fn ordered_literal_pair_preserves_both_orders_and_empty_needles() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("main.tes");
    let grants = EffectGrants::default();
    let mut pure = Pure;
    let mut bindings = EffectBindings::new(&mut pure, &grants, &grants, &grants);
    let rows = [
        "",
        "ERROR /health",
        "ERROR /api",
        "/health",
        "ERROR /api",
        "λ",
        "λ文",
        "文λ",
        "é",
        "e\u{301}",
        "",
    ];
    for (yes, no) in [
        ("ERROR", "/health"),
        ("λ", "λ文"),
        ("λ", "λ"),
        ("", "é"),
        ("λ", ""),
    ] {
        let a = format!(r#"text.find(line, "{yes}") ≠ None()"#);
        let b = format!(r#"text.find(line, "{no}") = None()"#);
        let flags = rows.map(|s| s.contains(yes) && !s.contains(no));
        let kept: Vec<_> = rows
            .iter()
            .zip(flags)
            .filter_map(|(s, keep)| keep.then_some(*s))
            .collect();
        for (expr, order) in [
            (format!("{a} ∧ {b}"), "require then exclude"),
            (format!("{b} ∧ {a}"), "exclude then require"),
        ] {
            let mut source = include_str!("../examples/log-actionable.tes").replace(
                r#"text.find(line, "ERROR") ≠ None() ∧ text.find(line, "/health") = None()"#,
                &expr,
            );
            source.push_str(&format!(
                "\nflags(lines) : Seq String → Seq Bool ← map(line ↦ {expr}, lines)\n"
            ));
            std::fs::write(&file, source).unwrap();
            let project = Project::load(&file).unwrap();
            for entry in ["flags", "main", "count"] {
                let linked = project.link_entry(Some(entry), false).unwrap();
                let plan = linked.scalar_plan().unwrap();
                let explain = plan.explain();
                assert!(explain.contains(order), "{entry} {expr}");
                assert_eq!(explain.contains("borrowed records"), entry != "flags");
                assert_eq!(explain.contains("direct marker count"), entry == "count");
                let raw = if entry == "flags" {
                    serde_json::to_string(&[rows]).unwrap()
                } else {
                    serde_json::to_string(&(rows.join("💡"), "💡")).unwrap()
                };
                let expected = plan.reference(&raw, false, &mut bindings).unwrap();
                let rendered = match entry {
                    "flags" => format!("⟨result: {flags:?}⟩"),
                    "main" => format!("⟨result: Ok({kept:?})⟩"),
                    _ => format!("⟨result: Ok({})⟩", kept.len()),
                };
                assert_eq!(expected.0, rendered);
                assert_eq!(plan.run(&raw, false, &mut bindings).unwrap(), expected);
                assert_eq!(
                    plan.run(&raw, true, &mut bindings),
                    plan.reference(&raw, true, &mut bindings)
                );
                let mut strict = linked.scalar_plan().unwrap();
                strict.require_verified_optimizations();
                assert!(!strict.explain().contains("ordered literal pair"));
                assert_eq!(strict.run(&raw, false, &mut bindings).unwrap(), expected);
            }
        }
    }
}

#[test]
fn shared_exclusion_complements_any_match() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("main.tes");
    let grants = EffectGrants::default();
    let mut pure = Pure;
    let mut bindings = EffectBindings::new(&mut pure, &grants, &grants, &grants);
    let rows = [
        "",
        "DEBUG",
        "TRACE",
        "WARN",
        "INFO",
        "WARN",
        "λ文",
        "λ",
        "e\u{301}",
        "DEBUGTRACE",
        "",
    ];
    for tags in [
        ["DEBUG", "TRACE", "INFO"],
        ["λ文", "λ", "e\u{301}"],
        ["DEBUG", "DEBUG", ""],
        ["", "TRACE", "INFO"],
    ] {
        let source = include_str!("../examples/log-noise.tes")
            .replace("DEBUG", tags[0])
            .replace("TRACE", tags[1])
            .replace("INFO", tags[2]);
        std::fs::write(&file, source).unwrap();
        let project = Project::load(&file).unwrap();
        for (entry, n, count) in [
            ("main", 2, false),
            ("count", 2, true),
            ("quiet", 3, false),
            ("quietCount", 3, true),
        ] {
            let linked = project.link_entry(Some(entry), false).unwrap();
            let plan = linked.scalar_plan().unwrap();
            let explain = plan.explain();
            assert!(
                explain.contains("shared literal search; exclude matches"),
                "{entry} {tags:?}"
            );
            assert!(explain.contains("borrowed records"));
            assert_eq!(explain.contains("direct marker count"), count);
            let kept: Vec<_> = rows
                .iter()
                .filter(|s| !tags[..n].iter().any(|tag| s.contains(tag)))
                .collect();
            let raw = serde_json::to_string(&(rows.join("💡"), "💡")).unwrap();
            let expected = plan.reference(&raw, false, &mut bindings).unwrap();
            assert_eq!(
                expected.0,
                if count {
                    format!("⟨result: Ok({})⟩", kept.len())
                } else {
                    format!("⟨result: Ok({kept:?})⟩")
                }
            );
            assert_eq!(plan.run(&raw, false, &mut bindings).unwrap(), expected);
            assert_eq!(
                plan.run(&raw, true, &mut bindings),
                plan.reference(&raw, true, &mut bindings)
            );
            let mut strict = linked.scalar_plan().unwrap();
            strict.require_verified_optimizations();
            assert!(!strict.explain().contains("shared literal search"));
            assert_eq!(strict.run(&raw, false, &mut bindings).unwrap(), expected);
        }
    }
}

#[test]
fn exclusion_keeps_exactly_the_nonmatching_rows() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("main.tes");
    let grants = EffectGrants::default();
    let mut pure = Pure;
    let mut bindings = EffectBindings::new(&mut pure, &grants, &grants, &grants);
    let rows = ["", "λ文", "e\u{301}", "é", "ERROR", "ERROR", "a", ""];
    for query in ["", "λ文", "é", "ERROR", "longer than any line"] {
        for literal in [false, true] {
            let source = if literal {
                include_str!("../examples/log-error.tes")
                    .replace("ERROR", query)
                    .replace("≠ None()", "= None()")
            } else {
                include_str!("../examples/log-exclude.tes").to_owned()
            };
            std::fs::write(&file, source).unwrap();
            let project = Project::load(&file).unwrap();
            let flags = rows.map(|s| !s.contains(query));
            let kept: Vec<_> = rows
                .iter()
                .zip(flags)
                .filter_map(|(s, keep)| keep.then_some(*s))
                .collect();
            for entry in ["flags", "main", "count"] {
                let linked = project.link_entry(Some(entry), false).unwrap();
                let plan = linked.scalar_plan().unwrap();
                assert!(plan.explain().contains("exclude matches"));
                assert_eq!(
                    plan.explain().contains("borrowed records"),
                    entry != "flags"
                );
                assert_eq!(
                    plan.explain().contains("direct marker count"),
                    entry == "count"
                );
                let mut args = if entry == "flags" {
                    vec![serde_json::json!(rows)]
                } else {
                    vec![serde_json::json!(rows.join("💡")), serde_json::json!("💡")]
                };
                if !literal {
                    args.push(serde_json::json!(query));
                }
                let raw = serde_json::to_string(&args).unwrap();
                let expected = plan.reference(&raw, false, &mut bindings).unwrap();
                assert_eq!(plan.run(&raw, false, &mut bindings).unwrap(), expected);
                match entry {
                    "flags" => assert_eq!(expected.0, format!("⟨result: {flags:?}⟩")),
                    "count" => assert_eq!(expected.0, format!("⟨result: Ok({})⟩", kept.len())),
                    _ => assert_eq!(expected.0, format!("⟨result: Ok({kept:?})⟩")),
                }
                let mut strict = linked.scalar_plan().unwrap();
                strict.require_verified_optimizations();
                assert!(!strict.explain().contains("exclude matches"));
                assert_eq!(strict.run(&raw, false, &mut bindings).unwrap(), expected);
            }
        }
    }
}

#[test]
fn runtime_query_is_local_to_each_invocation() {
    let project = Project::load("examples/log-query.tes").unwrap();
    let grants = EffectGrants::default();
    let mut pure = Pure;
    let mut bindings = EffectBindings::new(&mut pure, &grants, &grants, &grants);
    let rows = [
        "",
        "λ文",
        "WARN",
        "ERROR",
        "WARN",
        "a\0λ文",
        "👩‍💻",
        "e\u{301}",
        "é",
        "",
    ];
    for entry in ["main", "count", "flags"] {
        let linked = project.link_entry(Some(entry), false).unwrap();
        let plan = linked.scalar_plan().unwrap();
        let explain = plan.explain();
        assert!(explain.contains("prepared query per map"), "{explain}");
        assert_eq!(explain.contains("borrowed records"), entry != "flags");
        assert_eq!(explain.contains("direct marker count"), entry == "count");
        let mut strict = linked.scalar_plan().unwrap();
        strict.require_verified_optimizations();
        assert!(!strict.explain().contains("prepared query per map"));
        let oversized = "x".repeat(8192);
        for q in [
            oversized.as_str(),
            "WARN",
            "λ文",
            "",
            "a\0",
            "👩‍💻",
            "e\u{301}",
            "é",
            "ERROR",
            "WARN",
        ] {
            let raw = if entry == "flags" {
                serde_json::to_string(&(rows, q)).unwrap()
            } else {
                serde_json::to_string(&(rows.join("💡"), "💡", q)).unwrap()
            };
            let expected = plan.reference(&raw, false, &mut bindings).unwrap();
            assert_eq!(plan.run(&raw, false, &mut bindings).unwrap(), expected);
            assert_eq!(strict.run(&raw, false, &mut bindings).unwrap(), expected);
            if entry == "count" {
                let n = rows.iter().filter(|s| s.contains(q)).count();
                assert_eq!(expected.0, format!("⟨result: Ok({n})⟩"));
            }
        }
        let raw = if entry == "flags" {
            r#"[[],"x"]"#
        } else {
            r#"["ERROR","","x"]"#
        };
        assert_eq!(
            plan.run(raw, false, &mut bindings),
            plan.reference(raw, false, &mut bindings)
        );
        assert_eq!(
            plan.run(raw, true, &mut bindings),
            plan.reference(raw, true, &mut bindings)
        );
    }
}

#[test]
fn captured_queries_follow_outer_rows_and_preserve_lazy_errors() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("main.tes");
    let grants = EffectGrants::default();
    let mut pure = Pure;
    let mut bindings = EffectBindings::new(&mut pure, &grants, &grants, &grants);
    for (query, tail, eligible) in [
        ("q", "", true),
        ("line", "", false),
        ("q", " ∨ line[100] = 'x'", false),
    ] {
        std::fs::write(&file,format!("use std.text as text\nmain(lines, queries) : Seq String × Seq String → Seq (Seq Bool) ←\n  map(q ↦ map(line ↦ text.find(line, {query}) ≠ None(){tail}, lines), queries)\n")).unwrap();
        let linked = Project::load(&file).unwrap().link().unwrap();
        let plan = linked.scalar_plan().unwrap();
        assert_eq!(plan.explain().contains("prepared query per map"), eligible);
        for raw in [
            r#"[["a","b","λ"],["a","b","","λ","a"]]"#,
            r#"[["a"],["a"]]"#,
        ] {
            let expected = plan.reference(raw, false, &mut bindings);
            assert_eq!(expected.is_err(), !tail.is_empty() && raw.contains('b'));
            assert_eq!(plan.run(raw, false, &mut bindings), expected);
        }
    }
}

#[test]
fn single_literal_presence_reuses_map_filter_and_count() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("main.tes");
    let grants = EffectGrants::default();
    let mut pure = Pure;
    let mut bindings = EffectBindings::new(&mut pure, &grants, &grants, &grants);
    let rows = [
        "",
        "a",
        "λ文",
        "WARN",
        "ERROR",
        "ERROR",
        "ERROERROR",
        "a\0λ文",
        "👩‍💻",
        "e\u{301}",
        "é",
        "",
    ];
    for needle in ["ERROR", "", "λ文", "👩‍💻", "e\u{301}"] {
        std::fs::write(
            &file,
            include_str!("../examples/log-error.tes").replace("ERROR", needle),
        )
        .unwrap();
        let project = Project::load(&file).unwrap();
        for entry in ["flags", "main", "count"] {
            let linked = project.link_entry(Some(entry), false).unwrap();
            let plan = linked.scalar_plan().unwrap();
            let explain = plan.explain();
            assert!(
                explain.contains("prepared literal search"),
                "{entry}: {needle}"
            );
            assert_eq!(explain.contains("borrowed records"), entry != "flags");
            assert_eq!(explain.contains("direct marker count"), entry == "count");
            let mut strict = linked.scalar_plan().unwrap();
            strict.require_verified_optimizations();
            assert!(!strict.explain().contains("prepared literal search"));
            let inputs = if entry == "flags" {
                vec![serde_json::to_string(&[rows]).unwrap(), "[[]]".into()]
            } else {
                ["\n", "💡", ""]
                    .map(|sep| serde_json::to_string(&(rows.join(sep), sep)).unwrap())
                    .to_vec()
            };
            for raw in inputs {
                let expected = plan.reference(&raw, false, &mut bindings).unwrap();
                assert_eq!(plan.run(&raw, false, &mut bindings).unwrap(), expected);
                assert_eq!(strict.run(&raw, false, &mut bindings).unwrap(), expected);
                assert_eq!(
                    plan.run(&raw, true, &mut bindings),
                    plan.reference(&raw, true, &mut bindings)
                );
            }
        }
    }
}

#[test]
fn single_literal_leaves_spans_and_fallible_branches_alone() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("main.tes");
    let grants = EffectGrants::default();
    let mut pure = Pure;
    let mut bindings = EffectBindings::new(&mut pure, &grants, &grants, &grants);
    for (kind, expr) in [
        ("Seq (Option Span)", r#"text.find(line, "ERROR")"#),
        (
            "Seq Bool",
            r#"text.find(line, "ERROR") = None() ∧ text.find(line, "m") ≠ None() ∧ line[99] = 'x'"#,
        ),
        (
            "Seq Bool",
            r#"text.find(line, "ERROR") ≠ None() ∧ text.find(line, "X") = None() ∧ text.find(line, "Y") = None()"#,
        ),
        (
            "Seq Bool",
            r#"text.find(line, "ERROR") = None() ∨ text.find(line, "X") = None()"#,
        ),
        (
            "Seq Bool",
            r#"text.find(line, "ERROR") = None() ∧ text.find(line, "X") = None() ∧ line[99] = 'x'"#,
        ),
        (
            "Seq Bool",
            r#"text.find(line, "ERROR") ≠ None() ∨ line[99] = 'x'"#,
        ),
        (
            "Seq Bool",
            r#"text.find(line, "ERROR") = None() ∧ line[99] = 'x'"#,
        ),
        (
            "Seq Bool",
            r#"text.find(line, "ERROR") = None() ∨ text.find(line, "X") ≠ None()"#,
        ),
        (
            "Seq Bool",
            r#"text.find(line, "ERROR") ≠ None() ∨ text.find(line, "X") = None()"#,
        ),
    ] {
        std::fs::write(&file,format!("use std.text as text\nuse std.bytes (Span)\nmain(lines) : Seq String → {kind} ← map(line ↦ {expr}, lines)\n")).unwrap();
        let linked = Project::load(&file).unwrap().link().unwrap();
        let plan = linked.scalar_plan().unwrap();
        assert!(!plan.explain().contains("prepared literal search"));
        assert!(!plan.explain().contains("shared literal search"));
        assert!(!plan.explain().contains("ordered literal pair"));
        for raw in [r#"[["λERROR"]]"#, r#"[["λERROR","miss"]]"#] {
            let expected = plan.reference(raw, false, &mut bindings);
            assert_eq!(
                expected.is_err(),
                expr.contains("99") && raw.contains("miss")
            );
            assert_eq!(plan.run(raw, false, &mut bindings), expected);
        }
    }
}

#[test]
fn borrowed_filter_copies_only_selected_records_in_order() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("main.tes");
    let example = include_str!("../examples/log-matches.tes");
    let pair = example.replace(
        "Result (Seq String) Error",
        "Result (Seq String, Seq String) Error",
    );
    let shared_input = pair.replace(
        "Ok(filter(keep, lines))",
        "Ok((filter(keep, lines), lines))",
    );
    let shared_output = pair.replace(
        "Ok(filter(keep, lines))",
        "selected ← filter(keep, lines)\n  Ok((selected, selected))",
    );
    for (program, borrowed) in [
        (example.to_owned(), true),
        (example.replace("ERROR", ""), true),
        (example.replace("ERROR", "λ文"), true),
        (shared_input, false),
        (shared_output, true),
    ] {
        std::fs::write(&file, &program).unwrap();
        let linked = Project::load(&file).unwrap().link().unwrap();
        let plan = linked.scalar_plan().unwrap();
        assert_eq!(
            plan.explain().contains("borrowed records"),
            borrowed,
            "{program}"
        );
        assert!(!plan.explain().contains("direct marker count"));
        let mut strict = linked.scalar_plan().unwrap();
        strict.require_verified_optimizations();
        assert!(!strict.explain().contains("borrowed records"));
        let grants = EffectGrants::default();
        let mut pure = Pure;
        let mut bindings = EffectBindings::new(&mut pure, &grants, &grants, &grants);
        for (log, sep) in [
            ("", "\n"),
            ("ERROR", ""),
            ("\n\nWARN\n\n", "\n"),
            ("WARN\nskip\nFATAL\nWARN\nERROR", "\n"),
            ("ERR\nOR\nWA\nRN\nFA\nTAL", "\n"),
            ("λ💡文💡λ文💡WARN💡", "💡"),
            ("aaERRORaaaaaFATALaa", "aa"),
            ("\"WARN\"\r\nFATAL\\\r\nWARN\0\r\n", "\r\n"),
        ] {
            let raw = serde_json::to_string(&(log, sep)).unwrap();
            let expected = plan.reference(&raw, false, &mut bindings).unwrap();
            assert_eq!(plan.run(&raw, false, &mut bindings).unwrap(), expected);
            assert_eq!(strict.run(&raw, false, &mut bindings).unwrap(), expected);
            if sep.is_empty() {
                assert!(expected.0.contains("EmptyNeedle"));
            }
            if program == example && log.starts_with("WARN\nskip") {
                assert_eq!(
                    expected.0,
                    r#"⟨result: Ok(["WARN", "FATAL", "WARN", "ERROR"])⟩"#
                );
            }
        }
        let raw = r#"["WARN\nskip\nFATAL","\n"]"#;
        assert_eq!(
            plan.run(raw, true, &mut bindings),
            plan.reference(raw, true, &mut bindings)
        );
    }
}

#[test]
fn borrowed_records_preserve_split_semantics() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("main.tes");
    let example = include_str!("../examples/log-records.tes");
    let shared = example.replace(
        "Ok(length(filter(keep, lines)))",
        "Ok(length(filter(keep, lines)) + length(lines))",
    );
    for (program, marker, retained) in [
        (example.to_owned(), "ERROR", false),
        (example.replace("ERROR", ""), "", false),
        (example.replace("ERROR", "λ文"), "λ文", false),
        (shared, "ERROR", true),
    ] {
        std::fs::write(&file, program).unwrap();
        let linked = Project::load(&file).unwrap().link().unwrap();
        let plan = linked.scalar_plan().unwrap();
        assert_eq!(plan.explain().contains("borrowed records"), !retained);
        let mut strict = linked.scalar_plan().unwrap();
        strict.require_verified_optimizations();
        assert!(!strict.explain().contains("borrowed records"));
        let grants = EffectGrants::default();
        let mut pure = Pure;
        let mut bindings = EffectBindings::new(&mut pure, &grants, &grants, &grants);
        for (text, sep) in [
            ("", "\n"),
            ("WARN", ""),
            ("", "\u{0}"),
            ("\n\nWARN\n\n", "\n"),
            ("ERR\nOR\nFA\nTAL\nWA\nRN", "\n"),
            ("ERROR", "R"),
            ("λ💡文💡λ文💡WARN💡", "💡"),
            ("aaERRORaaaaaFATALaa", "aa"),
            ("\"λ文\"\r\nWARN\\\r\nFATAL\r\n", "\r\n"),
            ("WARN\0WARN\0", "\0"),
        ] {
            let raw = serde_json::to_string(&(text, sep)).unwrap();
            let expected = plan.reference(&raw, false, &mut bindings).unwrap();
            assert_eq!(plan.run(&raw, false, &mut bindings).unwrap(), expected);
            assert_eq!(strict.run(&raw, false, &mut bindings).unwrap(), expected);
            if sep.is_empty() {
                assert!(expected.0.contains("EmptyNeedle"));
            } else {
                let count: usize = text
                    .split(sep)
                    .map(|s| {
                        usize::from([marker, "WARN", "FATAL"].iter().any(|m| s.contains(m)))
                            + usize::from(retained)
                    })
                    .sum();
                assert_eq!(expected.0, format!("⟨result: Ok({count})⟩"));
            }
        }
        let raw = r#"["WARN\nλ文\n","\n"]"#;
        assert_eq!(
            plan.run(raw, true, &mut bindings),
            plan.reference(raw, true, &mut bindings)
        );
    }
}

#[test]
fn marker_selection_preserves_order_sharing_and_errors() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("main.tes");
    let example = include_str!("../examples/log-filter.tes");
    let prefix = example.split("\ncount(").next().unwrap();
    let shared_mask = prefix
        .replace("→ Seq String", "→ (Seq String, Seq Bool)")
        .replace("filter(keep, lines)", "(filter(keep, lines), keep)");
    let shared_rows = prefix
        .replace("→ Seq String", "→ (Int, Seq String)")
        .replace(
            "filter(keep, lines)",
            "chosen ← filter(keep, lines)\n  (length(chosen), chosen)",
        );
    let foreign = prefix.replace("filter(keep, lines)", r#"filter(keep, ["other"])"#);
    let fallible = prefix.replace("text.find(line, \"FATAL\") ≠ None()", "line[1000] = 'a'");
    for (src, entry, filter, count, search) in [
        (example, "main", true, false, true),
        (example, "count", true, true, true),
        (example, "scoped", true, false, true),
        (&shared_mask, "main", false, false, true),
        (&shared_rows, "main", true, false, true),
        (&foreign, "main", false, false, true),
        (&fallible, "main", false, false, false),
    ] {
        std::fs::write(&file, src).unwrap();
        let linked = Project::load(&file)
            .unwrap()
            .link_entry(Some(entry), false)
            .unwrap();
        let plan = linked.scalar_plan().unwrap();
        let explain = plan.explain();
        assert_eq!(
            explain.contains("shared literal search"),
            search,
            "{entry}: {src}"
        );
        assert_eq!(explain.contains("no mask buffer"), filter, "{entry}: {src}");
        assert_eq!(
            explain.contains("direct marker count"),
            count,
            "{entry}: {src}"
        );
        let mut strict = linked.scalar_plan().unwrap();
        strict.require_verified_optimizations();
        assert!(!strict.explain().contains("no mask buffer"));
        let grants = EffectGrants::default();
        let mut pure = Pure;
        let mut bindings = EffectBindings::new(&mut pure, &grants, &grants, &grants);
        for raw in [
            r#"[[]]"#,
            r#"[["ERROR"]]"#,
            r#"[["λ",""]]"#,
            r#"[["文WARN","ERROR","文WARN","FATAL","👩‍💻","WARNERROR","x\u0000WARN"]]"#,
        ] {
            let expected = plan.reference(raw, false, &mut bindings);
            if src == example {
                assert!(expected.is_ok());
            }
            assert_eq!(plan.run(raw, false, &mut bindings), expected);
            assert_eq!(strict.run(raw, false, &mut bindings), expected);
        }
        let raw = r#"[["ERROR","WARN"]]"#;
        assert_eq!(
            plan.run(raw, true, &mut bindings),
            plan.reference(raw, true, &mut bindings)
        );
    }
}
impl EffectProvider for Pure {
    fn supports(&self, _: Capability) -> bool {
        false
    }
}

#[test]
fn marker_maps_match_source() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("main.tes");
    let source = include_str!("../examples/log-markers.tes");
    for (program, eligible) in [
        (source.to_owned(), true),
        (source.replace("ERROR", "").replace("WARN", "λ"), true),
        (
            source
                .replace("ERROR", "👩‍💻")
                .replace("WARN", "👩")
                .replace("FATAL", "👩"),
            true,
        ),
        (
            source
                .replace(" ∨ text.find(line, \"FATAL\") ≠ None()", "")
                .replace("ERROR", "aaaab")
                .replace("WARN", "文"),
            true,
        ),
        (source.replace(" ∨ ", " ∧ "), false),
        (
            source.replace("text.find(line, \"WARN\")", "text.find(\"WARN\", line)"),
            false,
        ),
        (
            source.replace("text.find(line, \"FATAL\") ≠ None()", "line[1000] = 'a'"),
            false,
        ),
    ] {
        std::fs::write(&file, &program).unwrap();
        let linked = Project::load(&file).unwrap().link().unwrap();
        let plan = linked.scalar_plan().unwrap();
        assert_eq!(
            plan.explain().contains("shared literal search"),
            eligible,
            "{program}"
        );
        let mut strict = linked.scalar_plan().unwrap();
        strict.require_verified_optimizations();
        assert!(!strict.explain().contains("shared literal search"));
        let grants = EffectGrants::default();
        let mut pure = Pure;
        let mut bindings = EffectBindings::new(&mut pure, &grants, &grants, &grants);
        for raw in [
            r#"[[]]"#,
            r#"[["ERROR","WARN"]]"#,
            r#"[["","a","λERROR","文","👩‍💻","aaaaaaaaab","EEEEEEEERROR","WWWWWARN","FATAL","e\u0301","a\u0000WARN"]]"#,
        ] {
            let expected = plan.reference(raw, false, &mut bindings);
            assert_eq!(plan.run(raw, false, &mut bindings), expected);
            assert_eq!(strict.run(raw, false, &mut bindings), expected);
        }
        let raw = r#"[["ERROR","WARN"]]"#;
        assert_eq!(
            plan.run(raw, true, &mut bindings),
            plan.reference(raw, true, &mut bindings)
        );
    }
}
