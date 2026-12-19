use tessera::indexed::{Factor, LawBook, Program};

#[test]
fn shared_budget_replays_the_frozen_trial_and_allows_general_fallback() {
    let load = |text| LawBook::load(text).unwrap().common_factor().unwrap();
    let a = load(include_str!("../performance/factors/a.json"));
    let b = load(include_str!("../performance/factors/b.json"));
    let unit = Factor::unit();
    let sources = include_str!("../performance/factors/first.txt")
        .lines()
        .map(|s| Program::parse(s).unwrap())
        .collect::<Vec<_>>();
    let mut checked = 0;
    for row in include_str!("../performance/factors/first.tsv")
        .lines()
        .skip(1)
    {
        let fields = row.split('\t').collect::<Vec<_>>();
        let factors = match fields[1] {
            "A" => &[&a][..],
            "B" => &[&b],
            "AB" => &[&a, &b],
            "BA" => &[&b, &a],
            "unit" => &[&unit],
            _ => continue,
        };
        let p = &sources[fields[0].parse::<usize>().unwrap() - 1];
        let budget = fields[2].parse().unwrap();
        let mut seen = std::collections::HashSet::new();
        let r = Factor::discover_any(factors, 6, budget, |xs| {
            assert!(seen.insert(xs.to_vec()));
            p.reference(xs).map(|v| v[0])
        })
        .unwrap();
        assert_eq!(r.observations, seen.len());
        assert_eq!(r.observations.to_string(), fields[3]);
        assert_eq!(r.fit.is_some(), fields[5] == "pass");
        if let Some(fit) = r.fit {
            assert_eq!(fit.law.formula(), fields[7]);
            assert!(fit.law.matches(p));
        }
        checked += 1;
    }
    assert_eq!(checked, 270);
    for (i, p) in sources.iter().enumerate() {
        let r = Factor::discover_any(&[&a, &b, &unit], 6, 24, |xs| p.reference(xs).map(|v| v[0]))
            .unwrap();
        let fit = r.fit.unwrap();
        assert!(fit.law.matches(p));
        assert_eq!(fit.factor(), [&a, &b, &unit][i / 6]);
        assert!(fit.quotient().count() > 0);
        assert!(r.observations <= 24);
    }
}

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
