use tessera::{Library, parse};

const FAMILY: &str = "requires input length ≥ k
ensures result length = k
ensures result smallest-of input
ensures result nondecreasing

smallest(k, xs) ← xs → sort → take k";

#[test]
fn discovery_pools_only_matching_safe_uses() {
    let mut corpus = vec![];
    for k in 2..=5 {
        for _ in 0..2 {
            corpus.push(
                parse(&format!(
                    "requires input length ≥ {k}\nf(x) ← x → sort → take {k}"
                ))
                .unwrap(),
            );
        }
        corpus.push(parse(&format!("f(x) ← x → sort → take {k}")).unwrap());
        corpus.push(
            parse(&format!(
                "requires input length ≥ {k}\nf(x) ← x → reverse → take {k}"
            ))
            .unwrap(),
        );
    }
    assert!(tessera::learn(&corpus).unwrap().helpers.is_empty());
    for k in 2..=5 {
        corpus.push(
            parse(&format!(
                "requires input length ≥ {k}\nf(x) ← x → sort → take {k}"
            ))
            .unwrap(),
        );
    }
    let d = tessera::learn(&corpus).unwrap();
    assert_eq!(d.helpers.len(), 1);
    let h = &d.helpers[0];
    assert_eq!(h.quotas, [2, 3, 4, 5]);
    assert_eq!((h.uses, h.cost, h.saved), (12, 10, 2));
    assert_eq!(h.source, FAMILY.replace("smallest(", "learned1("));
    let s = d
        .library()
        .unwrap()
        .synthesize(include_str!("../examples/smallest-seven.spec"))
        .unwrap();
    assert_eq!(s.helpers, ["learned1"]);
    assert!(s.source.contains("learned1(xs) ← xs → sort → take 7"));
}

#[test]
fn binds_only_from_target_and_rechecks() {
    let mut lib = Library::default();
    lib.add("low", FAMILY).unwrap();
    for k in [7, 13, 0, 1, 17] {
        let goal = include_str!("../examples/smallest-three.spec").replace('3', &k.to_string());
        let s = lib.synthesize(&goal).unwrap();
        if k > 0 {
            assert_eq!(s.helpers, ["low"]);
            assert!(
                s.source
                    .contains(&format!("low(xs) ← xs → sort → take {k}"))
            );
            assert!(s.graph.run(vec![1; k - 1], false).is_err());
        }
        assert!(parse(&s.source).unwrap().run(vec![1; k], false).is_ok());
    }
    let s = lib
        .synthesize("ensures result permutation-of input\nensures result nondecreasing")
        .unwrap();
    assert!(s.helpers.is_empty());
}

#[test]
fn rejects_mismatched_parameters_and_false_contracts() {
    for bad in [
        FAMILY.replace("take k", "take 2"),
        FAMILY.replace("≥ k", "≥ 2"),
        FAMILY.replace("= k", "= 2"),
        FAMILY.replace("smallest-of", "largest-of"),
        FAMILY.replace("take k", "take k → take k"),
    ] {
        assert!(Library::default().add("bad", &bad).is_err(), "{bad}");
    }
}
