use tessera::indexed::{LawBook, Program};
const A: &str = include_str!("../performance/laws/book.json");
const B: &str = include_str!("../performance/composition/book-b.json");

#[test]
fn opening_fit_needs_an_unused_third_answer() {
    let book = LawBook::load(A).unwrap();
    let pairs = book.pairs();
    let e = pairs.experiment().unwrap();
    let mut calls = 0;
    let short = e
        .challenged(2, |_| {
            calls += 1;
            Ok(0)
        })
        .unwrap();
    assert_eq!(calls, 2);
    assert!(short.conjecture.is_none());
    assert_eq!(short.probes[1].remaining, Some(1));
    let zero = e.challenged(3, |_| Ok(0)).unwrap();
    assert!(zero.conjecture.is_some());
    let third = &zero.probes[2].input;
    assert!(short.probes.iter().all(|p| &p.input != third));
    let refuted = e.challenged(3, |x| Ok(i64::from(x == third))).unwrap();
    assert_eq!(refuted.probes[2].remaining, Some(0));
    assert!(refuted.conjecture.is_none());
    assert_eq!(
        e.challenged(3, |x| if x == third {
            Err("overflow".into())
        } else {
            Ok(0)
        })
        .unwrap_err(),
        "overflow"
    );
}

#[test]
fn recover_combinations_in_both_books() {
    let tasks = include_str!("../performance/composition/first.txt");
    for (n, json) in [A, B].into_iter().enumerate() {
        let book = LawBook::load(json).unwrap();
        let index = book.pairs();
        let experiment = index.experiment().unwrap();
        for line in tasks.lines().skip(n * 8).take(8) {
            let p = Program::parse(line).unwrap();
            let oracle = |xs: &[i64]| p.reference(xs).map(|v| v[0]);
            let mut seen = std::collections::HashSet::new();
            let r = experiment
                .active(6, |xs| {
                    assert!(seen.insert(xs.to_vec()));
                    oracle(xs)
                })
                .unwrap();
            assert!(r.probes.len() <= 6);
            assert_eq!(seen.len(), r.probes.len());
            assert_eq!(r.probes.last().unwrap().remaining, Some(1));
            assert!(r.conjecture.as_ref().unwrap().matches(&p));
            for budget in 0..r.probes.len() {
                let short = experiment.active(budget, oracle).unwrap();
                assert!(short.conjecture.is_none());
                assert_eq!(short.probes, r.probes[..budget]);
            }
            let control = experiment.fixed(322, oracle).unwrap();
            assert_eq!(control.probes[..2], r.probes[..2]);
            assert_eq!(control.conjecture, r.conjecture);
        }
    }
}

#[test]
fn invalid_books_and_oracles_are_not_evidence() {
    assert!(LawBook::default().pairs().experiment().is_err());
    let book = LawBook::load(B).unwrap();
    let pairs = book.pairs();
    let e = pairs.experiment().unwrap();
    assert_eq!(
        e.active(6, |_| Err("overflow".into())).unwrap_err(),
        "overflow"
    );
    let report = e.active(6, |_| Ok(0)).unwrap();
    assert_eq!(report.probes.len(), 2);
    assert_eq!(report.probes[1].remaining, Some(1));
    let p = Program::parse("f(x) ← ∑i,j (x[i]-x[j])²").unwrap();
    assert!(report.conjecture.unwrap().compile(&p).is_none());
    for v in [i64::MAX, i64::MIN] {
        assert_eq!(
            e.active(6, |_| Ok(v)).unwrap(),
            e.fixed(6, |_| Ok(v)).unwrap()
        );
    }
}
