use tessera::{Specification, parse, specification, synthesize};
include!("support/contract.rs");

#[test]
fn distance_matches_checked_pairs_at_the_limits() {
    let graph = synthesize(contract!("../examples/specs/distance.tes"))
        .unwrap()
        .graph;
    let check = |xs: Vec<i64>| {
        let fields = |inspect| graph.run_output(xs.clone(), inspect).ok().map(|r| r.fields);
        assert_eq!(fields(false), fields(true), "{xs:?}");
    };
    let bank = [
        i64::MIN,
        i64::MIN + 1,
        -3_037_000_500,
        -1,
        0,
        1,
        2_147_483_647,
        2_147_483_648,
        i64::MAX - 1,
        i64::MAX,
    ];
    for x in bank {
        for y in bank {
            for z in bank {
                check(vec![x, y, z]);
            }
        }
    }
    for xs in [
        vec![],
        vec![i64::MAX],
        vec![i64::MIN; 32],
        vec![0, 2_147_483_647],
        vec![0, 2_147_483_648],
    ] {
        check(xs);
    }
    assert_eq!(
        graph.run(vec![i64::MAX - 2, i64::MAX], false).unwrap(),
        "⟨distance: 8⟩"
    );
    assert!(graph.run(vec![0, 2_147_483_648], false).is_err());
    assert_eq!(
        graph.run(vec![i64::MIN; 100_000], false).unwrap(),
        "⟨distance: 0⟩"
    );
    assert!(parse("ensures result pair-distance-of input\nf(x) ← ∑i,j (x[i] + x[j])²").is_err());
}

#[test]
fn equations_resolve_forward_dependencies_without_reordering_fields() {
    let header = contract!("../examples/specs/relations.tes");
    let s = synthesize(header).unwrap();
    assert!(s.source.starts_with(header));
    let merged = s.graph.proposals(1).unwrap().pop().unwrap();
    assert!(merged.source.starts_with(header));
    let explicit=synthesize("requires input nonempty\nensures average mean-of input\nensures count count-of input\nensures total sum-of input\nensures energy sum-of-squares-of input\nensures spread population-variance-of input").unwrap();
    assert_eq!(
        s.graph.contract_request().unwrap(),
        explicit.graph.contract_request().unwrap()
    );
    assert_eq!(
        merged.graph.run(vec![1, 2, 3, 4, 5], false).unwrap(),
        "⟨average: 3, count: 5, total: 15, energy: 55, spread: 2⟩"
    );
    let changed = parse(
        &s.source
            .replace("total = sum input", "total = product input"),
    );
    assert!(changed.is_err());
    let alias = synthesize("ensures a = b\nensures b = c\nensures c = sum input").unwrap();
    assert_eq!(
        alias.graph.run(vec![1, 2], false).unwrap(),
        "⟨a: 3, b: 3, c: 3⟩"
    );
}

#[test]
fn equations_reject_unjustified_numeric_assumptions() {
    let header = contract!("../examples/specs/relations.tes");
    for (equation, reason) in [
        ("average × count = total", "0.9999999999999999"),
        ("average = count ÷ total", "sum ÷ length"),
        ("average = other", "unknown field"),
        ("average = spread", "cyclic"),
        ("average = energy", "centered"),
    ] {
        let invalid = header.replace("average = total ÷ count", equation);
        assert!(specification(&invalid).unwrap_err().contains(reason));
        assert!(synthesize(&invalid).is_err());
    }
}

#[test]
fn scalar_declarations_and_formula_checks() {
    let fixture_report = contract!("../examples/specs/report.tes");
    let s = synthesize(fixture_report).unwrap();
    assert!(s.source.starts_with(fixture_report));
    assert_eq!(
        specification(fixture_report).unwrap(),
        Specification::Report
    );
    assert_eq!(specification(&s.source).unwrap(), Specification::Report);
    assert!(s.graph.selection_request().is_err());
    assert_eq!(s.graph.analyze().unresolved, 0);
    assert_eq!(
        s.graph.run(vec![1, 2, 3, 4, 5], false).unwrap(),
        "⟨count: 5, total: 15, product: 120, energy: 55, mean: 3, variance: 2⟩"
    );
    assert!(s.graph.run(vec![], false).is_err());
    let wrong = parse("ensures result sum-of input\nf(xs) ← product xs").unwrap();
    assert_eq!(wrong.analyze().unresolved, 1);
    assert!(wrong.run(vec![2, 3], false).is_err());
    assert!(
        wrong
            .preserve(&synthesize("ensures result product-of input").unwrap().graph)
            .is_err()
    );
    for invalid in [
        "ensures result mean-of input",
        "ensures result population-variance-of input",
        "ensures a sum-of input\nensures a count-of input",
        "ensures a product-of input\nensures b length = 2",
        "requires input positive\nensures result count-of input",
        "ensures a sum-of input\nf(xs) ← sum xs",
    ] {
        assert!(synthesize(invalid).is_err(), "{invalid}");
    }
}

#[test]
fn ordered_integer_failures_and_identities() {
    for (formula, identity, input) in [
        ("sum", 0, vec![i64::MAX, 1, -1]),
        ("product", 1, vec![i64::MIN, -1, 0]),
        ("sum-of-squares", 0, vec![3_037_000_500]),
        ("sum-of-squares", 0, vec![3_037_000_499, 3_037_000_499]),
    ] {
        let g = synthesize(&format!("ensures result {formula}-of input"))
            .unwrap()
            .graph;
        assert_eq!(
            g.run(vec![], false).unwrap(),
            format!("⟨result: {identity}⟩")
        );
        for inspect in [false, true] {
            assert!(
                g.run(input.clone(), inspect)
                    .unwrap_err()
                    .contains("overflow")
            );
        }
    }
}

#[test]
fn ordered_population_statistics() {
    let g=synthesize("requires input length ≥ 1\nensures μ mean-of input\nensures v population-variance-of input").unwrap().graph;
    for xs in [
        vec![-2, 3, 5],
        vec![0],
        vec![i64::MIN, i64::MAX],
        vec![9_007_199_254_740_993, 1, -4],
    ] {
        let m = xs.iter().sum::<i64>() as f64 / xs.len() as f64;
        let v = xs
            .iter()
            .map(|&x| {
                let d = x as f64 - m;
                d * d
            })
            .sum::<f64>()
            / xs.len() as f64;
        assert_eq!(g.run(xs, false).unwrap(), format!("⟨μ: {m}, v: {v}⟩"));
    }
    assert!(g.run(vec![i64::MAX, 1, -1], false).is_err());
}
