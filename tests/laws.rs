use tessera::indexed::{LawBook, Program};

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
