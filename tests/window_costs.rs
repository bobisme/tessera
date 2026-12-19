use tessera::indexed::{Program, WindowCosts, WindowStrategy};

#[test]
fn measured_costs_transfer_without_transferring_guards() {
    let p = Program::parse("f(x) ← ∑i,j (x[i]-x[j])²").unwrap();
    let xs = (0..100).map(|i| i % 3 - 1).collect::<Vec<_>>();
    let mut costs = WindowCosts::default();
    assert!(costs.predict(&p, &xs, 3).is_none());
    for (i, choice) in WindowStrategy::ALL.into_iter().enumerate() {
        let mut times = [100; 3];
        times[i] = 50;
        costs.observe(&p, &xs, 3, times).unwrap();
        let loaded = WindowCosts::load(&costs.save()).unwrap();
        let mut other = xs.clone();
        other.push(4);
        let selected = WindowCosts::choose(loaded.predict(&p, &other, 3).unwrap());
        assert_eq!(selected, choice);
        assert_eq!(loaded.select(&p.plan().unwrap(), &other, 3), choice);
        assert_eq!(
            loaded.select(&p.plan().unwrap(), &other[..20], 3),
            WindowStrategy::Powers
        );
        assert_eq!(loaded.windows(&p, &other, 3), p.windows(&other, 3));
        other.push(i64::MAX);
        let err = loaded.windows(&p, &other, 3).unwrap_err();
        assert_eq!(
            err,
            format!("window 99: {}", p.reference(&other[99..]).unwrap_err())
        );
        assert_eq!(loaded.windows(&p, &other, 0), p.windows(&other, 0));
    }
    assert_eq!(WindowCosts::choose([100, 91, 98]), WindowStrategy::Powers);
    assert!(WindowCosts::load("[1,[[[2,2,3,0,0,3],[1,1,1]]]]").is_err());
    assert!(WindowCosts::load("[2,[]]").is_err());
}

#[test]
fn unsupported_features_fall_back() {
    let p = Program::parse("f(x) ← ∑i,j x[i]*x[j]").unwrap();
    let costs = WindowCosts::default();
    for x in [vec![], (0..80).collect(), vec![i64::MIN, 0, 1]] {
        for w in [0, 1, 3, 81] {
            assert_eq!(costs.windows(&p, &x, w), p.windows(&x, w));
        }
    }
}
