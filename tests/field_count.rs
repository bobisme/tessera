use tessera::modules::{Capability, EffectBindings, EffectGrants, EffectProvider, Project};
struct Pure;
impl EffectProvider for Pure {
    fn supports(&self, _: Capability) -> bool {
        false
    }
}

#[test]
fn fused_fields_preserve_results_errors_and_inspection() {
    let linked = Project::load("examples/field-count.tes")
        .unwrap()
        .link()
        .unwrap();
    let plan = linked.scalar_plan().unwrap();
    assert!(
        plan.explain().contains("fused split/trim/filter count"),
        "{}",
        plan.explain()
    );
    let mut strict = linked.scalar_plan().unwrap();
    strict.require_verified_optimizations();
    assert!(!strict.explain().contains("fused split"));
    let grants = EffectGrants::default();
    let mut pure = Pure;
    let mut bindings = EffectBindings::new(&mut pure, &grants, &grants, &grants);
    for s in [
        "",
        ",,",
        "a, b , ,c,",
        "\u{85},\u{3000},\u{a0},\u{200b},\u{feff}",
        "aaaaa",
        "😀💡💡e\u{301}💡",
        "a\0b",
        "a\r\n\r\nb",
    ] {
        for sep in ["", ",", "aa", "💡", "\u{301}", "\0", "\r\n"] {
            let raw = serde_json::to_string(&(s, sep)).unwrap();
            let expected = plan.reference(&raw, false, &mut bindings);
            assert_eq!(plan.run(&raw, false, &mut bindings), expected);
            assert_eq!(strict.run(&raw, false, &mut bindings), expected);
            let result = plan.run_entry(&raw, false, &mut bindings);
            if sep.is_empty() {
                assert!(result.unwrap_err().to_string().contains("EmptyNeedle"));
            } else {
                assert_eq!(
                    result.unwrap().0,
                    format!(
                        "⟨result: Ok({})⟩",
                        s.split(sep).filter(|x| !x.trim().is_empty()).count()
                    )
                );
            }
        }
    }
    let raw = r#"["a, b",","]"#;
    assert_eq!(
        plan.run(raw, true, &mut bindings),
        plan.reference(raw, true, &mut bindings)
    );
}

#[test]
fn retained_fields_force_materialization() {
    let linked = Project::load("tests/fixtures/field-count-retained.tes")
        .unwrap()
        .link()
        .unwrap();
    let plan = linked.scalar_plan().unwrap();
    assert!(!plan.explain().contains("fused split"));
    let grants = EffectGrants::default();
    let mut pure = Pure;
    let mut bindings = EffectBindings::new(&mut pure, &grants, &grants, &grants);
    let raw = r#"["a, , b",","]"#;
    let actual = plan.run(raw, false, &mut bindings).unwrap();
    assert_eq!(actual, plan.reference(raw, false, &mut bindings).unwrap());
    assert!(actual.0.contains(r#"["a", " ", " b"]"#));
}
