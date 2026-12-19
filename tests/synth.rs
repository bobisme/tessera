use tessera::{Safety, parse, synthesize};

const THREE: &str = include_str!("../examples/smallest-three.spec");

#[test]
fn shortest_guard_free_programs() {
    for (header, body) in [
        (THREE.to_owned(), "xs → sort → take 3"),
        (
            THREE.replace("nondecreasing", "nonincreasing"),
            "xs → sort → take 3 → reverse",
        ),
        (
            THREE.replace("smallest", "largest"),
            "xs → sort → reverse → take 3 → reverse",
        ),
        (
            THREE
                .replace("smallest", "largest")
                .replace("nondecreasing", "nonincreasing"),
            "xs → sort → reverse → take 3",
        ),
        (
            format!("requires input nondecreasing\n{THREE}"),
            "xs → take 3",
        ),
        ("ensures result length = 0".into(), "xs → take 0"),
        (
            "ensures result permutation-of input\nensures result nonincreasing".into(),
            "xs → sort → reverse",
        ),
        (
            "requires input length = 1\nensures result permutation-of input".into(),
            "xs",
        ),
    ] {
        let s = synthesize(&header).unwrap();
        assert_eq!(s.source, format!("{}\n\nf(xs) ← {body}", header.trim_end()));
        assert_eq!(parse(&s.source).unwrap().analyze().safety, Safety::Safe);
    }
    let s = synthesize(THREE).unwrap();
    assert!(s.graph.plan(false).contains("StableTop.smallest_correct"));
    assert_eq!(
        s.graph.run(vec![9, 1, 4, 1, -3], false).unwrap(),
        "⟨result: [-3, 1, 1]⟩"
    );
    assert!(
        s.graph
            .run(vec![1, 2], false)
            .unwrap_err()
            .contains("requires input")
    );
}

#[test]
fn refuses_to_guess_or_change_the_domain() {
    for (source, reason) in [
        (include_str!("../examples/smallest-pair.spec"), "Ambiguous"),
        (
            "ensures result length = 4\nensures result submultiset-of input",
            "No valid output",
        ),
        (
            "requires input length = 999\nensures result permutation-of input",
            "inconclusive",
        ),
        (
            "requires input length = 0\nrequires input nonempty",
            "Empty input domain",
        ),
        (include_str!("../examples/sort.tes"), "standalone"),
    ] {
        assert!(
            synthesize(source).err().unwrap().contains(reason),
            "{source}"
        );
    }
}
