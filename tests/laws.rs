use tessera::indexed::{LawBook, Program};

#[test]
fn learned_pairs_compose_but_never_certify_themselves() {
    let book = LawBook::load(include_str!("../performance/laws/book.json")).unwrap();
    let index = book.pairs();
    let p = Program::parse("f(x) ← ∑i,j (x[i]²-x[j]²)²-x[i]*x[j]").unwrap();
    let oracle = |xs: &[i64]| p.reference(xs).map(|v| v[0]);
    assert!(
        book.discover_structured(6, oracle)
            .unwrap()
            .conjecture
            .is_none()
    );
    let r = index.discover(6, oracle).unwrap();
    let [(a, i), (b, j)] = r.composition.unwrap();
    assert_eq!(r.observations, 6);
    let law = r.conjecture.unwrap();
    assert!(law.matches(&p));
    let xs = [7, 3, -1, 5];
    assert_eq!(
        law.predict(&xs).unwrap(),
        i128::from(a) * index.pattern(i).unwrap().predict(&xs).unwrap()
            + i128::from(b) * index.pattern(j).unwrap().predict(&xs).unwrap()
    );
    let unrelated = Program::parse("f(x) ← ∑i,j x[i]+x[j]").unwrap();
    assert!(law.compile(&unrelated).is_none());
    for n in 0..=16 {
        assert!(index.discover(n, oracle).unwrap().observations <= n);
    }
}
#[test]
fn symmetric_slice_recovers_all_degrees() {
    let book = LawBook::load(include_str!("../performance/laws/book.json")).unwrap();
    assert_eq!(book.homogeneous_support(), (5, 6));
    for d in 1..=10 {
        for i in 0..=d / 2 {
            let mut factors = vec!["x[i]"; i];
            factors.extend(vec!["x[j]"; d - i]);
            let p = Program::parse(&format!("f(x) ← ∑i,j {}", factors.join("*"))).unwrap();
            let mut seen = std::collections::HashSet::new();
            let r = book
                .discover_structured(16, |x| {
                    assert!(seen.insert(x.to_vec()));
                    p.reference(x).map(|v| v[0])
                })
                .unwrap();
            assert_eq!(r.homogeneous_degree, Some(d));
            assert_eq!(r.observations, seen.len());
            assert!(r.observations <= 12);
            assert!(r.conjecture.unwrap().matches(&p));
        }
    }
}

#[test]
fn mixed_degrees_fall_back_and_reuse_observations() {
    let book = LawBook::load(include_str!("../performance/laws/book.json")).unwrap();
    let p = Program::parse("f(x) ← ∑i,j (x[i]²+x[j])²").unwrap();
    for n in 0..=64 {
        let r = book
            .discover_structured(n, |x| p.reference(x).map(|v| v[0]))
            .unwrap();
        assert!(r.observations <= n);
        assert_eq!(r.homogeneous_degree, None);
        if n == 64 {
            assert!(r.conjecture.unwrap().matches(&p));
        }
    }
    assert_eq!(
        book.discover_structured(16, |_| Err("oracle error".into()))
            .err()
            .unwrap(),
        "oracle error"
    );
}

#[test]
fn matching_all_probes_does_not_authorize_execution() {
    // Two oracles can agree on every discovery query yet differ elsewhere.
    let p = Program::parse("f(x) ← ∑i,j x[i]*x[j]").unwrap();
    let law = LawBook::default()
        .discover(64, |x| Ok(i64::from(x.contains(&99))))
        .unwrap()
        .conjecture
        .unwrap();
    assert_eq!(law.predict(&[99]), Some(0));
    assert!(law.compile(&p).is_none());
    assert!(LawBook::default().learn(&law, &p).is_err());
}
#[test]
fn generalize_only_after_checking() {
    let a = Program::parse("f(x) ← ∑i,j (x[i]-x[j])²").unwrap();
    let b = Program::parse("f(x) ← ∑i,j x[i]*x[j]*(x[i]²-x[j]²)²").unwrap();
    let mut book = LawBook::default();
    let discover =
        |b: &LawBook, p: &Program, n| b.discover(n, |x| p.reference(x).map(|v| v[0])).unwrap();
    let law = discover(&book, &a, 64).conjecture.unwrap();
    assert!(book.learn(&law, &b).is_err());
    assert!(discover(&book, &b, 6).conjecture.is_none());
    assert!(book.learn(&law, &a).unwrap());
    let book = LawBook::load(&book.save()).unwrap();
    let r = discover(&book, &b, 6);
    assert!(r.transferred);
    let transferred = r.conjecture.unwrap();
    let q = transferred.compile(&b).unwrap();
    assert!(transferred.compile(&a).is_none());
    assert_eq!(
        q.windows(&[0, 1, 2, 3], 3).unwrap()[0],
        b.reference(&[0, 1, 2]).unwrap()
    );
    assert!(
        q.windows(&[0, 1, 2, i64::MAX], 3)
            .unwrap_err()
            .starts_with("window 1:")
    );
    assert!(LawBook::load("[1,[[[0,100,2]]]]").is_err());
}

#[test]
#[ignore = "requires Lean"]
fn proof_from_properties_and_rejection() {
    let p = Program::parse("f(x) ← ∑i,j x[i]²-x[i]*x[j]").unwrap();
    let law = LawBook::default()
        .discover(64, |x| p.reference(x).map(|v| v[0]))
        .unwrap()
        .conjecture
        .unwrap();
    let other = Program::parse("f(x) ← ∑i,j (x[i]-x[j])²").unwrap();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("Proof.lean");
    for (src, ok) in [
        (law.lean_spread(), true),
        (law.lean(&p).unwrap(), true),
        (law.lean(&other).unwrap(), false),
    ] {
        std::fs::write(&file, src).unwrap();
        let out = std::process::Command::new("lean")
            .arg("-DwarningAsError=true")
            .arg(&file)
            .output()
            .unwrap();
        assert_eq!(
            out.status.success(),
            ok,
            "{}",
            String::from_utf8_lossy(&out.stdout)
        );
    }
}

#[test]
fn observations_recover_interactions() {
    for src in [
        "f(x) ← ∑i,j (x[i]-x[j])²",
        "f(x) ← ∑i,j x[i]²*x[j]+x[j]",
        "f(x) ← ∑i,j x[i]-x[j]",
        include_str!("../performance/state/b/3.tes"),
    ] {
        let p = Program::parse(src).unwrap();
        let r = LawBook::default()
            .discover(64, |x| p.reference(x).map(|v| v[0]))
            .unwrap();
        let law = r.conjecture.unwrap();
        assert!(law.matches(&p), "{}", law.formula());
        assert_eq!(
            law.predict(&[4, 2, -1]),
            Some(p.reference(&[4, 2, -1]).unwrap()[0] as i128)
        );
    }
}

#[test]
fn behavioral_observations_and_ambiguity() {
    // Translation, quadratic scaling, zero on constants and [0,1]↦1
    // admit both scores. Pairwise additivity rules out the second one.
    let spread = |x: &[i64]| {
        x.iter()
            .enumerate()
            .map(|(i, a)| x[..i].iter().map(|b| (a - b).pow(2)).sum::<i64>())
            .sum::<i64>()
    };
    let other = |x: &[i64]| spread(x) * (x.len() as i64 - 1);
    assert_eq!(spread(&[0, 1]), other(&[0, 1]));
    assert_ne!(spread(&[0, 0, 1]), other(&[0, 0, 1]));
    let r = LawBook::default().discover(64, |x| Ok(spread(x))).unwrap();
    assert_eq!(r.conjecture.unwrap().formula(), "1·S0·S2 + -1·S1·S1");
    let r = LawBook::default().discover(64, |x| Ok(other(x))).unwrap();
    assert!(r.conjecture.is_none() && r.witness.is_some());
    for budget in 0..10 {
        let r = LawBook::default()
            .discover(budget, |x| Ok(spread(x)))
            .unwrap();
        assert!(r.observations <= budget);
    }
}
