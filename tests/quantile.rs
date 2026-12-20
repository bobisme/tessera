use tessera::{Specification, parse, refinement, repair, specification, synthesize};
include!("support/contract.rs");

#[test]
fn ambiguous_inconsistent_and_underdetermined() {
    let fixture_median = contract!("../examples/specs/median.tes");
    assert!(matches!(
        specification(fixture_median).unwrap(),
        Specification::Ambiguous { .. }
    ));
    assert!(synthesize(fixture_median).is_err());
    let (_, repairs) = repair(fixture_median).unwrap();
    assert_eq!(repairs.len(), 2);
    let impossible = format!(
        "{fixture_median}{}\n{}",
        repairs[0].additions[0], repairs[1].additions[0]
    );
    assert!(matches!(
        specification(&impossible).unwrap(),
        Specification::NoOutput { .. }
    ));
    assert!(synthesize(&impossible).is_err());
    for clause in fixture_median.lines() {
        let incomplete = fixture_median.replace(clause, "");
        assert!(synthesize(&incomplete).is_err());
    }
    assert!(refinement::refine(fixture_median, &[(vec![0, 1], vec![5])]).is_err());
    assert!(
        refinement::refine(fixture_median, &[(vec![1, 1], vec![1])])
            .unwrap()
            .question
            .is_some()
    );
    let lower = refinement::refine(fixture_median, &[(vec![1, 2], vec![1])]).unwrap();
    let src = &lower.alternatives[0].program.source;
    let wrong = parse(&src.replace("lower", "upper")).unwrap();
    assert!(wrong.analyze().unresolved > 0);
    assert!(wrong.run(vec![1, 2], false).is_err());
    assert!(parse(&src.replace("1/2", "2/2")).is_err());
    assert!(parse(&src.replace("1/2", "1/10")).is_err());
}

#[test]
fn every_fraction_matches_independent_property_oracle() {
    for q in 2..=9 {
        for p in 1..q {
            let spec = format!(
                "requires input nonempty\nensures result ∈ input\nensures {q} × count(input < result) ≤ {p} × length(input)\nensures {q} × count(input > result) ≤ {} × length(input)",
                q - p
            );
            let r = refinement::refine(&spec, &[]).unwrap();
            assert_eq!(r.alternatives.len(), 2);
            for (upper, a) in [false, true].into_iter().zip(r.alternatives) {
                let g = a.program.graph;
                assert!(g.run(vec![], false).is_err());
                for n in 1..=2 * q + 1 {
                    let xs = (0..n)
                        .map(|i| ((i * 7 + 3) % 11) as i64 - 5)
                        .collect::<Vec<_>>();
                    let candidates = xs
                        .iter()
                        .filter(|&&y| {
                            let lo = xs.iter().filter(|&&x| x < y).count();
                            let hi = xs.iter().filter(|&&x| x > y).count();
                            q * lo + usize::from(!upper) <= p * n
                                && q * hi + usize::from(upper) <= (q - p) * n
                        })
                        .collect::<std::collections::BTreeSet<_>>();
                    assert_eq!(candidates.len(), 1);
                    for inspect in [false, true] {
                        let got = g.run_output(xs.clone(), inspect).unwrap();
                        assert_eq!(got.fields[0].1, candidates.first().unwrap().to_string());
                    }
                }
            }
        }
    }
}
