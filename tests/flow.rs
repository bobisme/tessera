use tessera::{parse, synthesize, verification::Claim};
include!("support/contract.rs");

#[test]
fn learned_filtered_templates_specialize_and_compose() {
    let fixture_spec = contract!("../examples/specs/positive-three.tes");
    let mut corpus = vec![];
    for k in [2, 3, 4, 5] {
        for tail in ["sum", "product", "length"] {
            corpus.push(parse(&format!("requires input positive-count ≥ {k}\nf(x) ← x → positive → sort → take {k} → {tail}")).unwrap());
        }
    }
    let d = tessera::learn(&corpus).unwrap();
    let h = &d.helpers[0];
    assert!(
        h.source.contains("requires input positive-count ≥ k"),
        "{}",
        h.source
    );
    assert!(h.source.contains("smallest-of positive-input"));
    let lib = d.library().unwrap();
    assert!(matches!(lib.contract_sites()[0].claim, Claim::Composed(_)));
    let s = lib.synthesize(&fixture_spec.replace('3', "7")).unwrap();
    assert!(
        s.source.ends_with("xs → learned1 → reverse"),
        "{}",
        s.source
    );
    assert_eq!(s.graph.contract_sites().len(), 2);
    assert!(s.graph.contract_sites().iter().all(|c| c.quota == Some(7)));
}

#[test]
fn positive_pool_contract_drives_search() {
    let fixture_spec = contract!("../examples/specs/positive-three.tes");
    let s = synthesize(fixture_spec).unwrap();
    assert!(s.source.ends_with("positive → sort → take(3) → reverse"));
    assert_eq!(
        s.graph.run(vec![-9, 0, 5, 3, 7, 3, 8], false).unwrap(),
        "⟨result: [5, 3, 3]⟩"
    );
    assert!(s.graph.run(vec![-9, 0, 5, 3], false).is_err());
    let proof = s.graph.plan(true);
    for step in [
        "Flow.start",
        "Flow.filter",
        "Flow.sort",
        "Flow.take",
        "Flow.reversePick",
    ] {
        assert!(proof.contains(step), "{proof}");
    }
    assert!(!proof.contains("selection_contract"));
    assert!(synthesize(&fixture_spec.replace("positive-count", "length")).is_err());
    for edit in [
        s.source.replace("positive-input", "input"),
        s.source.replace("positive-count", "length"),
        s.source.replace("smallest-of", "largest-of"),
        s.source.replace("nonincreasing", "nondecreasing"),
        s.source.replace("positive → ", ""),
        s.source.replace("take(3)", "take(2)"),
        s.source.replace("take(3)", "take(3) → take(3)"),
    ] {
        assert!(parse(&edit).unwrap().contract_sites().is_empty(), "{edit}");
    }
}

#[test]
fn recipe_keys_remember_the_chain_and_abstract_only_the_quota() {
    let fixture_spec = contract!("../examples/specs/positive-three.tes");
    let body = |ops: &str| format!("{fixture_spec}\nf(xs) ← xs → {ops}");
    let a = body("positive → sort → take 3 → reverse");
    let b = body("sort → positive → take 3 → reverse");
    let c = body("reverse → sort → positive → take 3 → sort → reverse");
    let claim = |s: &str| parse(s).unwrap().contract_sites()[0].claim;
    assert!(matches!(claim(&a), Claim::Composed(_)));
    assert_eq!(claim(&a), claim(&a.replace('3', "13")));
    assert_ne!(claim(&a), claim(&b));
    assert_ne!(claim(&b), claim(&c));
    assert!(parse(&c).unwrap().plan(true).contains("Flow.sortPick"));
}
