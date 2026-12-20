use tessera::bounds::{
    Answer, BoundsPlan, BoundsProgram, Difference,
    Slot::{self, *},
    Strategy, scan,
};

fn rule(from: Slot, to: Slot, min: i64, max: i64) -> Difference {
    Difference { from, to, min, max }
}

#[test]
fn arbitrary_windows_match_dense_closure() {
    assert_eq!(scan(&[], &[]).unwrap(), Answer::Unique(vec![]));
    assert!(scan(&[(0, 1)], &[(1, 1)]).is_err());
    let bands = [(-2, -1), (-2, 2), (0, 0), (1, 2), (2, 1)];
    for mut code in 0..bands.len().pow(5) {
        let [a, b, c, u, v] = std::array::from_fn(|_| {
            let r = bands[code % bands.len()];
            code /= bands.len();
            r
        });
        let windows = [a, b, c];
        let mut rules: Vec<_> = windows
            .iter()
            .enumerate()
            .map(|(i, &(lo, hi))| rule(Input(0), Output(i), lo, hi))
            .collect();
        rules.push(rule(Output(1), Output(2), v.0, v.1));
        rules.push(rule(Output(1), Output(0), -u.1, -u.0));
        let dense = BoundsProgram::compile(1, 3, &rules)
            .unwrap()
            .run(&[0])
            .unwrap();
        let plan = BoundsPlan::compile(1, 3, &rules).unwrap();
        assert_eq!(plan.strategy(), Strategy::Scan);
        assert_eq!(plan.run(&[0]).unwrap(), dense);
        assert_eq!(scan(&windows, &[u, v]).unwrap(), dense);
    }
}

#[test]
fn paths_use_original_indices_and_widen_reversed_steps() {
    let rules = [
        rule(Output(2), Output(0), i64::MIN, i64::MIN),
        rule(Output(1), Output(2), -3, 5),
        rule(Output(2), Output(1), 1, 2),
        rule(Output(0), Input(0), 0, 0),
        rule(Input(0), Input(1), 0, 1),
        rule(Output(1), Output(1), 0, 0),
        rule(Input(1), Output(3), -2, 3),
    ];
    let dense = BoundsProgram::compile(2, 5, &rules).unwrap();
    let plan = BoundsPlan::compile(2, 5, &rules).unwrap();
    assert_eq!(plan.strategy(), Strategy::Scan);
    for x in [
        [i64::MIN, i64::MIN],
        [-4, -3],
        [0, 1],
        [1, 3],
        [i64::MAX, i64::MIN],
    ] {
        assert_eq!(plan.run(&x), dense.run(&x));
    }
    assert!(plan.run(&[]).is_err());
    assert!(BoundsPlan::compile(1, 4, &rules).is_err());
}

#[test]
fn only_cycle_needs_an_extra_link() {
    for end in [0, 3] {
        let rules = [
            rule(Output(0), Output(1), 1, 2),
            rule(Output(1), Output(2), 1, 2),
            rule(
                if end == 0 { Output(2) } else { Output(1) },
                Output(end),
                1,
                2,
            ),
        ];
        let plan = BoundsPlan::compile(0, 4, &rules).unwrap();
        assert_eq!(
            plan.strategy(),
            if end == 0 {
                Strategy::Cyclic { chords: 1 }
            } else {
                Strategy::Tree
            }
        );
        assert_eq!(
            plan.run(&[]),
            BoundsProgram::compile(0, 4, &rules).unwrap().run(&[])
        );
    }
}

#[test]
fn long_chain_propagates_from_the_last_window() {
    let n = 100_000;
    let mut rules: Vec<_> = (1..n)
        .rev()
        .map(|i| rule(Output(i - 1), Output(i), 1, 1))
        .collect();
    rules.push(rule(Input(0), Output(n - 1), 0, 0));
    let plan = BoundsPlan::compile(1, n, &rules).unwrap();
    assert_eq!(plan.strategy(), Strategy::Scan);
    assert_eq!(
        plan.run(&[n as i64 - 1]).unwrap(),
        Answer::Unique((0..n as i64).collect())
    );
    assert_eq!(plan.run(&[i64::MIN]).unwrap(), Answer::Impossible);
}

#[test]
#[ignore = "requires Lean 4.36.0"]
fn prove_scan_for_arbitrary_lengths() {
    let result = std::process::Command::new("lean")
        .args(["-DwarningAsError=true", "verification/BoundsScan.lean"])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stdout)
    );
}
