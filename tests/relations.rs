use tessera::{Safety, parse};

include!("support/program.rs");

#[test]
fn each_half_of_sorting_excludes_a_different_bug() {
    let fixture = example("sort.tes");
    let fixture = fixture.as_str();
    let clauses = parse("f(x) ← sort(x)").unwrap().suggest().unwrap().promises;
    assert_eq!(
        clauses,
        [
            "ensures result permutation-of input",
            "ensures result nondecreasing"
        ]
    );
    let g = parse(fixture).unwrap();
    assert_eq!(g.analyze().safety, Safety::Safe);
    assert!(g.suggest().unwrap().promises.is_empty());
    for (edit, missing) in [
        ("reverse", "nondecreasing"),
        ("positive → sort", "permutation-of input"),
    ] {
        let broken = parse(&fixture.replace("→ sort", &format!("→ {edit}"))).unwrap();
        let a = broken.analyze();
        assert_eq!(a.unresolved, 1);
        assert!(
            a.contracts
                .iter()
                .any(|s| s.starts_with("refuted:") && s.contains(missing))
        );
        assert!(broken.suggest().is_err());
    }
    let deleted = parse(&fixture.replace("ensures result permutation-of input", "")).unwrap();
    assert!(
        deleted
            .compare(&g, None)
            .unwrap_err()
            .contains("missing reference promise")
    );
}

#[test]
fn relations_respect_type_and_provenance() {
    for relation in ["permutation-of input", "submultiset-of input"] {
        for source in ["f ← sum", "f(x) ← x / length(x)", "f ← frequencies"] {
            assert!(parse(&format!("ensures result {relation}\n{source}")).is_err());
        }
        assert!(parse(&format!("requires input {relation}\nf ← sort")).is_err());
        let changed = parse(&format!("ensures result {relation}\nf(x) ← x - x")).unwrap();
        for inspect in [false, true] {
            assert!(
                changed
                    .run(vec![0, 0, 1], inspect)
                    .unwrap_err()
                    .contains(relation)
            );
        }
    }
    for (requires, body) in [
        ("distinct", "x → frequencies → keysByCount(desc)"),
        ("length = 2", "x → sort → take 2"),
        ("positive", "x → reverse → positive"),
    ] {
        let source = format!(
            "requires input {requires}\nensures result permutation-of input\nf(x) ← {body}"
        );
        let g = parse(&source).unwrap();
        assert_eq!(g.analyze().safety, Safety::Safe, "{source}");
        assert!(g.run(vec![2, 1], false).is_ok());
    }
    let g =
        parse("ensures result permutation-of input\nf(x) ← x → frequencies → keysByCount(desc)")
            .unwrap();
    assert!(g.run(vec![1, 1, 2], false).is_err());
    assert_eq!(g.analyze().unresolved, 1);
}
