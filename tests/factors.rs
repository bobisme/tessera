use tessera::indexed::{Factor, LawBook, Program};

#[test]
fn infer_hidden_divisors_and_reuse_on_mixed_degrees() {
    for (training, middle) in [
        (include_str!("../performance/factors/a.txt"), -2),
        (include_str!("../performance/factors/b.txt"), 3),
    ] {
        let mut book = LawBook::default();
        for line in training.lines() {
            let p = Program::parse(line).unwrap();
            let law = LawBook::default()
                .discover(64, |xs| p.reference(xs).map(|v| v[0]))
                .unwrap()
                .conjecture
                .unwrap();
            assert!(book.common_factor().is_none());
            assert!(book.learn(&law, &p).unwrap());
        }
        let f = book.common_factor().unwrap();
        assert_eq!(f.coefficients(), [1, middle, 1]);
        let prefix = training
            .lines()
            .next()
            .unwrap()
            .split("*(x[i]²")
            .next()
            .unwrap();
        let p = Program::parse(&format!("{prefix}*(x[i]²*x[j]²-x[i]+x[j]²)")).unwrap();
        let read = |xs: &[i64]| p.reference(xs).map(|v| v[0]);
        for (factor, cost) in [(f, 11), (Factor::unit(), 18)] {
            assert!(
                factor
                    .discover(6, cost - 1, |_| panic!())
                    .unwrap()
                    .fit
                    .is_none()
            );
            let mut seen = std::collections::HashSet::new();
            let r = factor
                .discover(6, cost, |x| {
                    assert!(seen.insert(x.to_owned()));
                    read(x)
                })
                .unwrap();
            assert_eq!(r.observations, cost);
            assert_eq!(seen.len(), cost);
            assert!(r.fit.unwrap().law.matches(&p));
            assert_eq!(
                factor
                    .discover(6, cost, |_| Err("overflow".into()))
                    .unwrap_err(),
                "overflow"
            );
            assert!(
                factor
                    .discover(6, cost, |x| Ok(i64::from(x.len() > 2)))
                    .unwrap()
                    .fit
                    .is_none()
            );
        }
    }
}

#[test]
fn no_factor_from_duplicates_or_coprime_shapes() {
    for book in [
        "[1,[[[0,2,1],[1,1,-1]],[[0,2,2],[1,1,-2]]]]",
        "[1,[[[0,2,1],[1,1,-1]],[[0,2,1],[1,1,1]]]]",
    ] {
        assert!(LawBook::load(book).unwrap().common_factor().is_none());
    }
}
