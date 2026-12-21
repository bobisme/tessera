use tessera::modules::{Capability, EffectBindings, EffectGrants, EffectProvider, Project};
struct Pure;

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
