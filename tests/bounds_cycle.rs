use tessera::bounds::{
    Answer, BoundsPlan, BoundsProgram, Difference,
    Slot::{self, *},
    Strategy,
};

fn rule(from: Slot, to: Slot, min: i64, max: i64) -> Difference {
    Difference { from, to, min, max }
}

#[test]
fn sparse_cycles_match_dense_closure() {
    let bands = [(-3, -1), (-2, 2), (0, 0), (1, 3)];
    let edges = [(0, 1), (2, 1), (2, 3), (3, 0), (0, 2)];
    for mut code in 0..4usize.pow(5) {
        let mut rules = vec![
            rule(Input(0), Output(1), -1, 1),
            rule(Output(3), Input(1), -2, 2),
        ];
        for (a, b) in edges {
            let (lo, hi) = bands[code % 4];
            code /= 4;
            rules.push(rule(Output(a), Output(b), lo, hi));
        }
        // Include reversed parallel links and an isolated vertex.
        rules.push(rule(Output(1), Output(2), -2, 1));
        rules.push(rule(Output(3), Output(2), -2, 2));
        let plan = BoundsPlan::compile(2, 5, &rules).unwrap();
        assert_eq!(plan.strategy(), Strategy::Cyclic { chords: 2 });
        let dense = BoundsProgram::compile(2, 5, &rules).unwrap();
        for x in [
            [0, 0],
            [2, -1],
            [i64::MAX; 2],
            [i64::MIN; 2],
            [i64::MAX, i64::MIN],
        ] {
            assert_eq!(plan.run(&x), dense.run(&x), "{rules:?} {x:?}");
        }
    }
}

#[test]
fn large_ring_and_inconsistent_unanchored_cycle() {
    let n = 100_000;
    let mut rules: Vec<_> = (1..n)
        .map(|i| rule(Output(i - 1), Output(i), 1, 1))
        .collect();
    rules.push(rule(Output(0), Output(n - 1), n as i64 - 1, n as i64 - 1));
    rules.push(rule(Input(0), Output(0), 0, 0));
    let plan = BoundsPlan::compile(1, n, &rules).unwrap();
    assert_eq!(plan.strategy(), Strategy::Cyclic { chords: 1 });
    assert_eq!(
        plan.run(&[0]).unwrap(),
        Answer::Unique((0..n as i64).collect())
    );
    assert_eq!(plan.run(&[i64::MAX]).unwrap(), Answer::Impossible);
    rules.pop();
    // One unit of contradiction per lap. Waiting for an empty interval
    // alone could take almost 2^64 iterations.
    *rules.last_mut().unwrap() = rule(Output(0), Output(n - 1), n as i64, n as i64);
    assert_eq!(
        BoundsPlan::compile(0, n, &rules).unwrap().run(&[]).unwrap(),
        Answer::Impossible
    );
}

#[test]
fn reverse_order_chords_need_multiple_passes() {
    // A loose spanning star; the tight links between leaves carry the
    // value from low to high index. The stack visits the highest leaf
    // first, so each chord pass can reach just one more leaf.
    let mut rules: Vec<_> = (1..9)
        .map(|i| rule(Output(0), Output(i), -100, 100))
        .collect();
    for i in 1..8 {
        rules.push(rule(Output(i), Output(i + 1), 1, 1));
    }
    rules.push(rule(Input(0), Output(1), 0, 0));
    let plan = BoundsPlan::compile(1, 9, &rules).unwrap();
    assert_eq!(plan.strategy(), Strategy::Cyclic { chords: 7 });
    let dense = BoundsProgram::compile(1, 9, &rules).unwrap();
    assert_eq!(plan.run(&[1]), dense.run(&[1]));
    let Answer::Ambiguous { lower, upper, .. } = plan.run(&[1]).unwrap() else {
        panic!()
    };
    assert_eq!(&lower[1..], &[1, 2, 3, 4, 5, 6, 7, 8]);
    assert_eq!(&lower[1..], &upper[1..]);
}

#[test]
fn independent_rings_and_a_free_output() {
    let count = 10_000;
    let mut rules = vec![];
    for i in (0..3 * count).step_by(3) {
        rules.extend([
            rule(Input(0), Output(i), 0, 0),
            rule(Output(i), Output(i + 1), 0, 1),
            rule(Output(i), Output(i + 2), 0, 1),
            rule(Output(i + 1), Output(i + 2), 1, 1),
        ]);
    }
    let plan = BoundsPlan::compile(1, 3 * count + 1, &rules).unwrap();
    assert_eq!(plan.strategy(), Strategy::Cyclic { chords: count });
    let Answer::Ambiguous { lower, upper, ask } = plan.run(&[7]).unwrap() else {
        panic!()
    };
    assert_eq!(ask, 3 * count);
    assert_eq!(lower[..ask], [7, 7, 8].repeat(count));
    assert_eq!(lower[..ask], upper[..ask]);
}

#[test]
fn complete_graph_retains_dense_backend() {
    let mut rules = vec![];
    for i in 0..12 {
        for j in 0..i {
            rules.push(rule(Output(i), Output(j), -2, 2));
        }
    }
    let plan = BoundsPlan::compile(0, 12, &rules).unwrap();
    assert_eq!(plan.strategy(), Strategy::Closure);
    assert_eq!(
        plan.run(&[]).unwrap(),
        Answer::Ambiguous {
            lower: vec![i64::MIN; 12],
            upper: vec![i64::MAX; 12],
            ask: 0
        }
    );
}

#[test]
#[ignore = "requires Lean 4.36.0"]
fn prove_cycle_bound() {
    let result = std::process::Command::new("lean")
        .args(["-DwarningAsError=true", "verification/BoundsCycle.lean"])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stdout)
    );
}
