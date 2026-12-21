use tessera::modules::{Capability, EffectBindings, EffectGrants, EffectProvider, Project};
struct Pure;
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
