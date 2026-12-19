use tessera::{Library, Specification, parse, specification, synthesize};
const TOP: &str = include_str!("../examples/frequent-three.spec");

#[test]
fn typed_search_and_calls() {
    let mut lib = Library::default();
    for (header, expected) in [
        (TOP.to_string(), "[9, 4, 1]"),
        (
            TOP.replace("most-", "least-")
                .replace("nonincreasing", "nondecreasing"),
            "[1, 2, 9]",
        ),
    ] {
        let s = lib.synthesize(&header).unwrap();
        assert_eq!(s.source, lib.enumerate(&header).unwrap().source);
        assert_eq!(s.search.stages, 3);
        assert!(s.search.transitions > 0);
        assert_eq!(
            s.graph.run(vec![9, 4, 1, 2, 4, 9], false).unwrap(),
            format!("⟨result: {expected}⟩")
        );
        assert!(s.graph.run(vec![9, 9, 4, 4], false).is_err());
    }
    lib.add("popular", TOP).unwrap();
    let s = lib.synthesize(TOP).unwrap();
    assert_eq!(s.helpers, ["popular"]);
    assert_eq!(s.source, lib.enumerate(TOP).unwrap().source);
}

#[test]
fn cutoff_and_order_are_independent() {
    let missing = TOP.replace("ensures result ties-by-first-occurrence", "");
    assert!(matches!(
        specification(&missing).unwrap(),
        Specification::Ambiguous { .. }
    ));
    assert!(synthesize(&TOP.replace("distinct-count", "length")).is_err());
    let s = synthesize(TOP).unwrap();
    for edit in [
        s.source.replace("desc)", "asc)"),
        s.source.replace("→ frequencies", "→ reverse → frequencies"),
        s.source.replace("→ take", "→ reverse → take"),
    ] {
        let g = parse(&edit).unwrap();
        assert!(g.analyze().unresolved > 0);
        assert!(g.run(vec![9, 4, 1, 2, 4, 9], false).is_err());
        assert!(g.contract_sites().is_empty());
    }
}
