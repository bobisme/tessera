use tessera::bounds::{
    Answer, BoundsPlan, BoundsProgram, Conflict, Difference, Limit,
    Slot::{self, *},
    Strategy,
};

fn rule(from: Slot, to: Slot, min: i64, max: i64) -> Difference {
    Difference { from, to, min, max }
}

fn schedule() -> BoundsPlan {
    BoundsPlan::compile(
        2,
        3,
        &[
            rule(Input(0), Output(0), 0, 0),
            rule(Output(0), Output(1), 1, 3),
            rule(Output(1), Output(2), 1, 3),
            rule(Output(0), Output(2), 2, 4),
            rule(Input(1), Output(2), 0, 0),
        ],
    )
    .unwrap()
}

#[test]
fn replay_uses_live_inputs_and_original_rule_sides() {
    let p = schedule();
    let x = [10, 15];
    let core = p.explain(&x).unwrap().unwrap().irreducible(&p, &x).unwrap();
    assert_eq!(core.rule_indices(), [0, 3, 4]);
    assert_eq!(core.verify(&p, &x), Ok(-1));
    assert_eq!(core.verify(&p, &[10, 17]), Ok(-3));
    assert!(core.verify(&p, &[10, 14]).is_err());
    assert!(core.verify(&p, &[]).is_err());
    assert_eq!(p.explain(&[10, 14]).unwrap(), None);
    assert_eq!(p.explain(&[10, 12]).unwrap(), None);
    for cycle in [
        vec![],
        vec![Limit::Maximum(usize::MAX)],
        vec![Limit::I64Min(3)],
        vec![Limit::Maximum(0), Limit::Minimum(0)],
        vec![Limit::Minimum(4), Limit::Maximum(3)],
        vec![Limit::Maximum(3)],
    ] {
        let bad = Conflict { cycle };
        assert!(bad.verify(&p, &x).is_err());
        assert!(bad.lean(&p, &x).is_err());
    }
}

#[test]
fn integer_limits_and_parallel_edges_are_explicit() {
    for (v, step, limit) in [
        (i64::MIN, -1, Limit::I64Min(0)),
        (i64::MAX, 1, Limit::I64Max(0)),
    ] {
        let p = BoundsPlan::compile(1, 1, &[rule(Input(0), Output(0), step, step)]).unwrap();
        let c = p.explain(&[v]).unwrap().unwrap();
        assert!(c.cycle.contains(&limit));
        assert_eq!(c.verify(&p, &[v]), Ok(-1));
    }
    let p = BoundsPlan::compile(
        0,
        2,
        &[
            rule(Output(0), Output(1), -20, 20),
            rule(Output(0), Output(1), 1, 3),
            rule(Output(1), Output(0), -7, -4),
        ],
    )
    .unwrap();
    let c = p.explain(&[]).unwrap().unwrap();
    assert_eq!(c.rule_indices(), [1, 2]);
    assert_eq!(c.verify(&p, &[]), Ok(-1));
}

#[test]
fn minimization_discards_redundant_rules_even_with_integer_limits() {
    let p = BoundsPlan::compile(
        1,
        2,
        &[
            rule(Input(0), Output(0), 1, 2),
            rule(Output(0), Output(1), 1, 2),
            rule(Output(1), Input(0), 0, 1),
        ],
    )
    .unwrap();
    let x = [i64::MAX];
    let long = Conflict {
        cycle: vec![Limit::Minimum(2), Limit::Minimum(1), Limit::Minimum(0)],
    };
    assert_eq!(long.verify(&p, &x), Ok(-2));
    let core = long.irreducible(&p, &x).unwrap();
    assert!(core.rule_indices().len() < 3);
    assert!(core.verify(&p, &x).unwrap() < 0);
}

#[test]
fn exhaustive_small_graphs_have_checkable_irreducible_cores() {
    let pairs = [
        (Input(0), Output(0)),
        (Output(0), Output(1)),
        (Output(1), Output(2)),
        (Output(2), Output(0)),
        (Output(2), Input(1)),
    ];
    let bands = [(-2, -1), (-1, 1), (1, 2), (1, 0)];
    for mut code in 0..4usize.pow(5) {
        let rules = pairs.map(|(a, b)| {
            let (min, max) = bands[code % 4];
            code /= 4;
            rule(a, b, min, max)
        });
        let p = BoundsPlan::compile(2, 3, &rules).unwrap();
        for x in [[0, 0], [-3, 1], [i64::MAX, i64::MIN]] {
            let c = p.explain(&x).unwrap();
            assert_eq!(c.is_some(), p.run(&x).unwrap() == Answer::Impossible);
            let Some(c) = c else { continue };
            let core = c.irreducible(&p, &x).unwrap();
            assert!(core.verify(&p, &x).unwrap() < 0);
            let ids = core.rule_indices();
            for &drop in &ids {
                let rest: Vec<_> = ids
                    .iter()
                    .filter(|&&i| i != drop)
                    .map(|&i| rules[i])
                    .collect();
                assert_ne!(
                    BoundsProgram::compile(2, 3, &rest)
                        .unwrap()
                        .run(&x)
                        .unwrap(),
                    Answer::Impossible
                );
            }
        }
    }
}

#[test]
fn unanchored_ring_and_dense_graph() {
    for n in [12, 100_000] {
        let mut rules: Vec<_> = (0..n)
            .map(|i| rule(Output(i), Output((i + 1) % n), 1, 2))
            .collect();
        if n == 12 {
            for i in 0..n {
                for j in 0..i {
                    rules.push(rule(Output(i), Output(j), -50, 50));
                }
            }
        }
        let p = BoundsPlan::compile(0, n, &rules).unwrap();
        if n == 12 {
            assert_eq!(p.strategy(), Strategy::Closure);
        }
        let c = p.explain(&[]).unwrap().unwrap();
        assert_eq!(c.verify(&p, &[]), Ok(-(n as i128)));
        assert_eq!(c.cycle.len(), n);
    }
}

#[test]
#[ignore = "requires Lean 4.36.0"]
fn lean_rechecks_original_inequalities() {
    let dir = tempfile::tempdir().unwrap();
    let check = |text: String, expected: bool| {
        let path = dir.path().join("Conflict.lean");
        std::fs::write(&path, text).unwrap();
        let output = std::process::Command::new("lean")
            .arg("-DwarningAsError=true")
            .arg(path)
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&output.stdout);
        assert_eq!(output.status.success(), expected, "{log}");
        if !expected {
            assert!(log.contains("omega could not prove"), "{log}");
        }
    };
    let p = schedule();
    let x = [10, 15];
    let proof = p.explain(&x).unwrap().unwrap().lean(&p, &x).unwrap();
    check(proof.replace("(15 : Int)", "(14 : Int)"), false);
    check(proof, true);
    for (r, x) in [
        (rule(Input(0), Input(1), 0, 1), [10, 5]),
        (rule(Input(0), Output(0), 1, 1), [i64::MAX, 0]),
        (rule(Output(0), Output(0), 1, 1), [0, 0]),
    ] {
        let p = BoundsPlan::compile(2, 1, &[r]).unwrap();
        check(p.explain(&x).unwrap().unwrap().lean(&p, &x).unwrap(), true);
    }
}
