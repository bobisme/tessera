use tessera::{Library, Specification, parse, specification, synthesize};
include!("support/contract.rs");

#[test]
#[ignore = "requires Lean 4.36.0"]
fn universal_frequency_receipt_across_quotas() {
    let fixture_top = contract!("../examples/specs/frequent-three.tes");
    let dir = tempfile::tempdir().unwrap();
    let mut cmd = std::process::Command::new(env!("CARGO_BIN_EXE_tessera"));
    cmd.args(["check", "--fresh", "--explain-reuse"]);
    for k in [3, 7, 17] {
        let s = synthesize(&fixture_top.replace('3', &k.to_string())).unwrap();
        let path = dir.path().join(format!("rank{k}.tes"));
        std::fs::write(&path, s.source).unwrap();
        cmd.arg(path);
    }
    let out = cmd.output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success(), "{text}");
    assert_eq!(
        text.matches("/ composed frequency proof, checked on revision 1")
            .count(),
        3,
        "{text}"
    );
    assert_eq!(text.matches("/ StableTop.correct,").count(), 2);
}

#[test]
fn learn_and_specialize_frequency_ranking() {
    let fixture_top = contract!("../examples/specs/frequent-three.tes");
    let mut corpus = vec![];
    for k in 2..=5 {
        for tail in ["sum", "product", "length"] {
            corpus.push(parse(&format!("requires input distinct-count ≥ {k}\nf(x) ← x → frequencies → keysByCount(desc) → take {k} → {tail}")).unwrap());
        }
    }
    let d = tessera::learn(&corpus).unwrap();
    let lib = d.library().unwrap();
    let sites = lib.contract_sites();
    assert_eq!(
        sites.len(),
        1,
        "{:?}",
        d.helpers.iter().map(|h| &h.source).collect::<Vec<_>>()
    );
    for k in [7, 17] {
        let header = fixture_top.replace('3', &k.to_string());
        let s = lib.synthesize(&header).unwrap();
        assert_eq!(s.source, lib.enumerate(&header).unwrap().source);
        assert_eq!(s.search.stages, 1);
        let concrete = s.graph.contract_sites();
        assert_eq!(concrete.len(), 2);
        assert!(
            concrete
                .iter()
                .all(|c| c.claim == sites[0].claim && c.quota == Some(k))
        );
    }
}

#[test]
fn typed_search_and_calls() {
    let fixture_top = contract!("../examples/specs/frequent-three.tes");
    let mut lib = Library::default();
    for (header, expected) in [
        (fixture_top.to_string(), "[9, 4, 1]"),
        (
            fixture_top
                .replace("most-", "least-")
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
    lib.add("popular", fixture_top).unwrap();
    let s = lib.synthesize(fixture_top).unwrap();
    assert_eq!(s.helpers, ["popular"]);
    assert_eq!(s.source, lib.enumerate(fixture_top).unwrap().source);
}

#[test]
fn cutoff_and_order_are_independent() {
    let fixture_top = contract!("../examples/specs/frequent-three.tes");
    let missing = fixture_top.replace("ensures result ties-by-first-occurrence", "");
    assert!(matches!(
        specification(&missing).unwrap(),
        Specification::Ambiguous { .. }
    ));
    assert!(synthesize(&fixture_top.replace("distinct-count", "length")).is_err());
    let s = synthesize(fixture_top).unwrap();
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
