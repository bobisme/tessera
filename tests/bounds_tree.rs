use tessera::bounds::{
    Answer, BoundsPlan, BoundsProgram, Difference,
    Slot::{self, *},
    Strategy,
};

fn rule(from: Slot, to: Slot, min: i64, max: i64) -> Difference {
    Difference { from, to, min, max }
}

#[test]
fn sibling_constraints_propagate_across_two_branches() {
    // 0 and 1 are siblings, as are 2 and 3. The two parents are linked.
    let rules = [
        rule(Output(4), Output(0), 1, 1),
        rule(Output(1), Output(4), -4, -2),
        rule(Output(5), Output(2), 3, 3),
        rule(Output(5), Output(3), 1, 5),
        rule(Output(4), Output(5), 2, 4),
        rule(Output(5), Output(4), -3, -1),
        rule(Input(0), Output(0), 0, 0),
        rule(Input(1), Output(3), 0, 0),
        rule(Input(0), Output(6), 1, 1),
    ];
    let plan = BoundsPlan::compile(2, 7, &rules).unwrap();
    assert_eq!(plan.strategy(), Strategy::Tree);
    assert_eq!(
        plan.run(&[11, 13]).unwrap(),
        Answer::Ambiguous {
            lower: vec![11, 12, 15, 13, 10, 12, 12],
            upper: vec![11, 14, 15, 13, 10, 12, 12],
            ask: 1,
        }
    );
    assert_eq!(plan.run(&[11, 19]).unwrap(), Answer::Impossible);
    let mut cyclic = rules.to_vec();
    cyclic.push(rule(Output(0), Output(2), 1, 6));
    assert_eq!(
        BoundsPlan::compile(2, 7, &cyclic).unwrap().strategy(),
        Strategy::Cyclic { chords: 1 }
    );
}

#[test]
fn every_parent_choice_for_seven_vertices_matches_closure() {
    // Parent of vertex i may be any vertex below i. Reverse half the
    // edges and use a permutation so discovery need not start at the root.
    let slot = |i| Output((i * 3 + 2) % 7);
    let mut strategies = [0; 2];
    for mut code in 0..720 {
        let mut rules = vec![];
        for i in 1..7 {
            let parent = code % i;
            code /= i;
            if i % 2 == 0 {
                rules.push(rule(slot(parent), slot(i), -1, 2));
            } else {
                rules.push(rule(slot(i), slot(parent), -3, 1));
            }
            rules.push(rule(slot(i), slot(parent), -2, 2));
        }
        rules.reverse();
        for i in 0..3 {
            rules.push(rule(Input(i), slot(i + 4), -1, 1));
        }
        let dense = BoundsProgram::compile(3, 7, &rules).unwrap();
        let plan = BoundsPlan::compile(3, 7, &rules).unwrap();
        match plan.strategy() {
            Strategy::Tree => strategies[0] += 1,
            Strategy::Scan => strategies[1] += 1,
            _ => panic!("acyclic constraints unexpectedly required cycle handling"),
        }
        for x in [
            [0, 0, 0],
            [-5, 1, 2],
            [1, 7, 15],
            [i64::MIN; 3],
            [i64::MAX; 3],
            [i64::MIN, 0, i64::MAX],
        ] {
            assert_eq!(plan.run(&x), dense.run(&x), "{rules:?} {x:?}");
        }
    }
    assert!(strategies.iter().all(|&count| count > 0));
}

#[test]
fn high_degree_and_repeated_edges_stay_sparse() {
    let n = 100_000;
    let mut rules: Vec<_> = (1..n).map(|i| rule(Output(0), Output(i), 0, 2)).collect();
    rules.extend((1..n).rev().map(|i| rule(Output(i), Output(0), -1, -1)));
    rules.push(rule(Input(0), Output(n - 1), 0, 0));
    let plan = BoundsPlan::compile(1, n, &rules).unwrap();
    assert_eq!(plan.strategy(), Strategy::Tree);
    let mut expected = vec![42; n];
    expected[0] = 41;
    assert_eq!(plan.run(&[42]).unwrap(), Answer::Unique(expected));
    assert_eq!(plan.run(&[i64::MIN]).unwrap(), Answer::Impossible);
}

#[test]
#[ignore = "requires Lean 4.36.0"]
fn prove_leaf_elimination() {
    let output = std::process::Command::new("lean")
        .args(["-DwarningAsError=true", "verification/BoundsTree.lean"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
}
