use tessera::modules::{Capability, EffectBindings, EffectGrants, EffectProvider, Project};

struct Pure;
impl EffectProvider for Pure {
    fn supports(&self, _: Capability) -> bool {
        false
    }
}

#[test]
fn gathers_match_source_including_first_error() {
    let linked = Project::load("examples/rune-gather.tes")
        .unwrap()
        .link()
        .unwrap();
    let plan = linked.scalar_plan().unwrap();
    assert!(plan.explain().contains("direct UTF-8 output"));
    let mut buffered = linked.scalar_plan().unwrap();
    buffered.materialize_gathered_runes();
    assert!(buffered.explain().contains("UTF-8 scalar cursor"));
    assert!(!buffered.explain().contains("direct UTF-8 output"));
    assert!(
        plan.explain().contains("UTF-8 scalar cursor"),
        "{}",
        plan.explain()
    );
    let mut strict = linked.scalar_plan().unwrap();
    strict.require_verified_optimizations();
    assert!(!strict.explain().contains("UTF-8 scalar cursor"));
    let grants = EffectGrants::default();
    let mut pure = Pure;
    let mut bindings = EffectBindings::new(&mut pure, &grants, &grants, &grants);
    for s in [String::new(), "a".repeat(129), "e\u{301}👩‍💻λ\0文".repeat(33)] {
        let n = s.chars().count() as i64;
        for positions in [
            vec![],
            (0..n).collect(),
            (0..n).rev().collect(),
            vec![n - 1; 80],
            (0..n).map(|i| i * 73 % n).collect(),
            vec![80, 2, 65, 0, 32, 31, 63, 64, 128, 0, n - 1, n, -1],
            vec![0, -1, n],
            vec![i64::MAX, -1],
            vec![0, i64::MIN, n],
        ] {
            let raw = serde_json::to_string(&(&s, &positions)).unwrap();
            let expected = plan.reference(&raw, false, &mut bindings);
            assert_eq!(plan.run(&raw, false, &mut bindings), expected, "{raw}");
            assert_eq!(buffered.run(&raw, false, &mut bindings), expected);
            assert_eq!(strict.run(&raw, false, &mut bindings), expected);
        }
    }
    let raw = r#"["aλ文",[2,1,1]]"#;
    assert_eq!(
        plan.run(raw, true, &mut bindings),
        plan.reference(raw, true, &mut bindings)
    );
}

#[test]
fn retained_runes_still_materialize() {
    let linked = Project::load("tests/fixtures/retained-runes.tes")
        .unwrap()
        .link()
        .unwrap();
    let plan = linked.scalar_plan().unwrap();
    assert!(plan.explain().contains("UTF-8 scalar cursor"));
    assert!(!plan.explain().contains("direct UTF-8 output"));
    let grants = EffectGrants::default();
    let mut pure = Pure;
    let mut bindings = EffectBindings::new(&mut pure, &grants, &grants, &grants);
    let raw = r#"["aλ文",[2,1,1]]"#;
    let result = plan.run(raw, false, &mut bindings).unwrap();
    assert_eq!(result, plan.reference(raw, false, &mut bindings).unwrap());
    assert!(result.0.contains("文λλ"));
}
