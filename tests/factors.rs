use tessera::indexed::{Factor, FactorIndex, LawBook, Program};

#[test]
fn one_grid_serves_both_families_and_general_fallback() {
    let load = |s| LawBook::load(s).unwrap().common_factor().unwrap();
    let a = load(include_str!("../performance/factors/a.json"));
    let b = load(include_str!("../performance/factors/b.json"));
    let unit = Factor::unit();
    let index = FactorIndex::shared(&[&a, &b, &unit], 6).unwrap();
    let mut opening = None;
    for (i, source) in include_str!("../performance/factors/first.txt")
        .lines()
        .enumerate()
    {
        let p = Program::parse(source).unwrap();
        let cost = if i < 12 { 11 } else { 18 };
        for policy in 0..3 {
            let mut trace = vec![];
            let oracle = |xs: &[i64]| {
                assert!(!trace.contains(&xs.to_vec()));
                trace.push(xs.to_vec());
                p.reference(xs).map(|v| v[0])
            };
            let result = match policy {
                0 => index.discover(cost, oracle),
                1 => index.fixed(cost, oracle),
                _ => index.adaptive(cost, oracle),
            }
            .unwrap();
            assert_eq!(result.observations, cost);
            assert_eq!(trace.len(), cost);
            assert_eq!(
                opening.get_or_insert_with(|| trace[..9].to_vec()),
                &trace[..9]
            );
            assert!(result.fit.unwrap().law.matches(&p));
        }
    }
    for budget in 0..=18 {
        let r = index.adaptive(budget, |_| Ok(0)).unwrap();
        assert!(r.observations <= budget);
        assert_eq!(r.fit.is_some(), budget >= 11);
    }
    assert_eq!(
        index.adaptive(11, |_| Err("stop".into())).unwrap_err(),
        "stop"
    );
}

#[test]
fn learned_order_is_advisory_and_opening_is_charged_once() {
    let load = |s| LawBook::load(s).unwrap().common_factor().unwrap();
    let a = load(include_str!("../performance/factors/a.json"));
    let b = load(include_str!("../performance/factors/b.json"));
    let unit = Factor::unit();
    let index = FactorIndex::new(&[&a, &b, &unit], 6).unwrap();
    let mut router = index.router();
    let p = Program::parse(
        include_str!("../performance/factors/b.txt")
            .lines()
            .next()
            .unwrap(),
    )
    .unwrap();
    assert!(router.learn(&p).unwrap());
    assert!(!router.learn(&p).unwrap());
    assert_eq!(router.ranking().next(), Some((&b, 1)));
    assert_eq!(
        router.discover(24, |_| Err("oracle".into())).unwrap_err(),
        "oracle"
    );
    for line in include_str!("../performance/groups/first.txt").lines() {
        let p = Program::parse(line).unwrap();
        for budget in [0, 10, 11, 12, 16, 24] {
            let mut seen = std::collections::HashSet::new();
            let result = router
                .discover(budget, |xs| {
                    assert!(seen.insert(xs.to_owned()));
                    p.reference(xs).map(|v| v[0])
                })
                .unwrap();
            assert_eq!(result.observations, seen.len());
            assert!(result.observations <= budget);
            if budget == 24 {
                assert!(result.fit.is_some());
            }
            if let Some(fit) = result.fit {
                assert!(fit.law.matches(&p));
            }
        }
    }
}

#[test]
fn reused_systems_preserve_budget_errors_and_query_order() {
    let a = LawBook::load(include_str!("../performance/factors/a.json"))
        .unwrap()
        .common_factor()
        .unwrap();
    let b = LawBook::load(include_str!("../performance/factors/b.json"))
        .unwrap()
        .common_factor()
        .unwrap();
    let unit = Factor::unit();
    let factors = [&a, &b, &unit];
    assert!(FactorIndex::new(&factors, 1).is_err());
    assert!(FactorIndex::new(&factors, 11).is_err());
    let index = FactorIndex::new(&factors, 6).unwrap();
    for (case, source) in include_str!("../performance/groups/first.txt")
        .lines()
        .enumerate()
    {
        let p = Program::parse(source).unwrap();
        for budget in [0, 10, 11, 12, 13, 16, 18, 24] {
            for fail in [None, Some(case % 18)] {
                let run = |prepared: bool| {
                    let mut trace = vec![];
                    let oracle = |xs: &[i64]| {
                        trace.push(xs.to_vec());
                        if Some(trace.len() - 1) == fail {
                            return Err("oracle failure".into());
                        }
                        p.reference(xs).map(|v| v[0])
                    };
                    let r = if prepared {
                        index.discover(budget, oracle)
                    } else {
                        Factor::discover_any(&factors, 6, budget, oracle)
                    };
                    (trace, r)
                };
                assert_eq!(run(false), run(true));
            }
        }
    }
    for degree in 0..=10 {
        let index = FactorIndex::new(&[&unit], degree).unwrap();
        let r = index
            .discover(64, |xs| {
                Ok(xs.iter().map(|x| x.pow(degree as u32)).sum::<i64>() * xs.len() as i64)
            })
            .unwrap();
        assert!(r.fit.is_some(), "degree {degree}");
    }
}

#[test]
fn overlapping_families_ignore_order_and_proportional_duplicates() {
    let entries = [
        "[[0,4,1],[1,3,-2],[2,2,1]]",
        "[[0,6,1],[1,5,-2],[2,4,1]]",
        "[[0,4,1],[1,3,3],[2,2,1]]",
        "[[0,6,1],[1,5,3],[2,4,1]]",
        "[[0,4,-2],[1,3,4],[2,2,-2]]",
        "[[0,0,1],[0,1,1]]",
    ];
    let load = |s: &[&str]| LawBook::load(&format!("[1,[{}]]", s.join(","))).unwrap();
    let book = load(&entries);
    assert!(book.common_factor().is_none());
    let groups = book.factor_families();
    assert_eq!(groups.len(), 4);
    assert_eq!(groups[0].factor.coefficients(), [1, 0, 0, 0, 1]);
    for (c, ids) in [(-2, [0, 1]), (3, [2, 3]), (0, [0, 2])] {
        assert_eq!(
            groups
                .iter()
                .find(|g| g.factor.coefficients() == [1, c, 1])
                .unwrap()
                .members,
            ids
        );
    }
    let mut reversed = entries;
    reversed.reverse();
    let other = load(&reversed).factor_families();
    assert!(
        groups
            .iter()
            .map(|g| &g.factor)
            .eq(other.iter().map(|g| &g.factor))
    );
}

#[test]
fn mixed_components_must_all_share_the_factor() {
    // (x-y)^2 times (1 + xy), (x-y)^2, and a distractor with a
    // constant component that rules out any positive-degree divisor.
    let b = LawBook::load(
        "[1,[[[0,2,1],[1,1,-1],[1,3,1],[2,2,-1]],[[0,2,1],[1,1,-1]],[[0,0,1],[0,2,1],[1,1,-1]]]]",
    )
    .unwrap();
    let groups = b.factor_families();
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].members, [0, 1]);
    assert_eq!(groups[0].factor.coefficients(), [1, -2, 1]);
}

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
