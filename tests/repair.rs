use tessera::{Specification, parse, specification};
const PAIR: &str = include_str!("../examples/smallest-pair.spec");

#[test]
fn selection_is_independent_of_order() {
    for (body, kind) in [
        ("sort → take 2", "smallest"),
        ("sort → take 3 → take 2 → reverse", "smallest"),
        ("sort → reverse → take 2 → sort", "largest"),
        ("sort → reverse → take 3 → take 2", "largest"),
    ] {
        let clause = format!("ensures result {kind}-of input");
        let program = format!("f(x) ← x → {body}");
        let g = parse(&program).unwrap();
        assert!(g.suggest().unwrap().promises.contains(&clause), "{body}");
        let locked = parse(&format!("{clause}\n{program}")).unwrap();
        assert_eq!(locked.analyze().unresolved, 0);
        for inspect in [true, false] {
            locked
                .run(vec![i64::MIN, 3, 3, 4, i64::MAX], inspect)
                .unwrap();
        }
    }
    for body in [
        "positive → sort → take 2",
        "sort → take 3 → reverse → take 2",
        "take 2 → sort",
    ] {
        let g = parse(&format!(
            "ensures result smallest-of input\nf(x) ← x → {body}"
        ))
        .unwrap();
        assert!(g.analyze().to_string().contains("refuted:"), "{body}");
    }
}

#[test]
fn selection_needs_size_domain_and_order() {
    for kind in ["smallest", "largest"] {
        let header = format!("{PAIR}ensures result {kind}-of input\n");
        assert!(matches!(
            specification(&header).unwrap(),
            Specification::Complete(_)
        ));
        for missing in [
            "requires input length ≥ 2",
            "ensures result length = 2",
            "ensures result nondecreasing",
        ] {
            assert!(!matches!(
                specification(&header.replace(missing, "")).unwrap(),
                Specification::Complete(_)
            ));
        }
        for extra in ["distinct", "positive", "nonincreasing"] {
            assert!(!matches!(
                specification(&format!("{header}ensures result {extra}")).unwrap(),
                Specification::Complete(_)
            ));
        }
    }
}
