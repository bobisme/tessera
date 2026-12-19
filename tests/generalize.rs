use tessera::{Library, parse};

const FAMILY: &str = "requires input length ≥ k
ensures result length = k
ensures result smallest-of input
ensures result nondecreasing

smallest(k, xs) ← xs → sort → take k";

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
