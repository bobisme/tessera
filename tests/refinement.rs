use tessera::{Specification, parse, refinement::refine, specification};
include!("support/contract.rs");

#[test]
fn one_example_separates_four_implementations() {
    let fixture_pair = contract!("../examples/specs/smallest-pair.tes");
    let header = fixture_pair.replace("ensures result nondecreasing", "");
    let r = refine(&header, &[]).unwrap();
    assert_eq!(r.generated, 4);
    let q = r.question.unwrap();
    assert_eq!(q.answers.len(), 4);
    assert_eq!(q.input.len(), 3);
    for (ys, ids) in q.answers {
        let a = &r.alternatives[ids[0]];
        assert_eq!(a.additions.len(), 2);
        assert!(a.spec.starts_with(header.trim_end()));
        assert!(a.additions.iter().all(|s| s.starts_with("ensures result ")));
        for line in &a.additions {
            assert!(!matches!(
                specification(&format!("{header}\n{line}")).unwrap(),
                Specification::Complete(_)
            ));
        }
        let g = parse(&a.program.source).unwrap();
        for inspect in [true, false] {
            assert_eq!(
                g.run_output(q.input.clone(), inspect).unwrap().fields[0].1,
                format!("{ys:?}")
            );
        }
        let narrowed = refine(&header, &[(q.input.clone(), ys)]).unwrap();
        assert_eq!(narrowed.alternatives.len(), 1);
        assert_eq!(narrowed.alternatives[0].spec, a.spec);
        assert!(narrowed.question.is_none());
        assert!(matches!(narrowed.original, Specification::Ambiguous { .. }));
    }
}

#[test]
fn filter_multiple_examples_without_overriding_declarations() {
    let fixture_pair = contract!("../examples/specs/smallest-pair.tes");
    let weak = fixture_pair.replace("ensures result nondecreasing", "");
    let first = (vec![1, 2], vec![1, 2]);
    let second = (vec![3, 1, 2], vec![2, 3]);
    let r = refine(&weak, std::slice::from_ref(&first)).unwrap();
    assert_eq!(r.alternatives.len(), 2);
    assert_ne!(r.question.unwrap().input, first.0);
    let r = refine(&weak, &[first.clone(), second]).unwrap();
    assert_eq!(r.alternatives.len(), 1);
    assert!(r.alternatives[0].spec.contains("largest-of input"));
    assert!(refine(fixture_pair, &[(vec![1], vec![1, 1])]).is_err());
    assert!(refine(fixture_pair, &[(vec![1, 2], vec![2, 1])]).is_err());
    assert!(refine(&weak, &[first, (vec![1, 2], vec![2, 1])]).is_err());
    let r = refine(fixture_pair, &[(vec![1, 2, 3], vec![1, 3])]).unwrap();
    assert_eq!(r.generated, 2);
    assert!(r.alternatives.is_empty());
}

#[test]
fn domain_boundaries_and_ranking_families() {
    for header in [
        "ensures result permutation-of input",
        "requires input length ≥ 7\nensures result length = 7\nensures result nondecreasing",
        "requires input positive-count ≥ 3\nensures result length = 3\nensures result smallest-of positive-input",
        "requires input distinct-count ≥ 7\nensures result length = 7\nensures result ties-by-first-occurrence",
    ] {
        let r = refine(header, &[]).unwrap();
        assert_eq!(r.generated, 2, "{header}");
        let q = r.question.unwrap();
        assert_eq!(q.answers.len(), 2);
    }
}

#[test]
fn never_invent_domain_or_claim_bounded_completeness() {
    let fixture_pair = contract!("../examples/specs/smallest-pair.tes");
    for header in [
        fixture_pair.replace("requires input length ≥ 2", ""),
        "ensures result length = 999".into(),
        "ensures result length = 0\nensures result nonempty".into(),
        contract!("../examples/specs/positive-three.tes").into(),
    ] {
        let r = refine(&header, &[]).unwrap();
        assert_eq!(r.generated, 0, "{header}");
        assert!(r.question.is_none());
    }
    assert!(refine("f(x) ← x", &[]).is_err());
}
