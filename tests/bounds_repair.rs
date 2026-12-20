use tessera::bounds::{
    Answer, BoundsPlan, BoundsProgram, Conflict, Difference, Limit, Repair,
    Slot::{self, *},
};

fn rule(from: Slot, to: Slot, min: i64, max: i64) -> Difference {
    Difference { from, to, min, max }
}

fn options(p: &BoundsPlan, x: &[i64]) -> Vec<Repair> {
    let Some(c) = p.explain(x).unwrap() else {
        return vec![];
    };
    c.repairs(p, x).unwrap().collect::<Result<_, _>>().unwrap()
}

#[test]
fn compare_with_every_small_single_edit() {
    let bands = [(-2, -1), (-1, 1), (1, 2), (1, 0)];
    let pairs = [
        (Input(0), Output(0)),
        (Output(0), Output(1)),
        (Output(1), Input(1)),
        (Input(0), Output(1)),
    ];
    for mut code in 0..4usize.pow(4) {
        let rules = pairs.map(|(a, b)| {
            let (lo, hi) = bands[code % 4];
            code /= 4;
            rule(a, b, lo, hi)
        });
        let p = BoundsPlan::compile(2, 2, &rules).unwrap();
        for x in [[0, 0], [0, 3], [2, -2]] {
            let answers = options(&p, &x);
            let run = |r: &[Difference]| BoundsProgram::compile(2, 2, r).unwrap().run(&x).unwrap();
            if run(&rules) != Answer::Impossible {
                assert!(answers.is_empty());
                continue;
            }
            let mut expected = vec![];
            for i in 0..rules.len() {
                for side in [Limit::Minimum(i), Limit::Maximum(i)] {
                    // Two output vertices plus the constant. A simple cycle
                    // costs at most three times the largest absolute weight.
                    for amount in 1..=18 {
                        let mut trial = rules;
                        if side == Limit::Minimum(i) {
                            trial[i].min -= amount;
                        } else {
                            trial[i].max += amount;
                        }
                        if run(&trial) != Answer::Impossible {
                            expected.push((side, amount as u64));
                            break;
                        }
                    }
                }
            }
            let actual = answers
                .iter()
                .map(|r| (r.side, r.amount()))
                .collect::<Vec<_>>();
            assert_eq!(actual, expected, "{rules:?} {x:?}");
            assert_eq!(p.run(&x).unwrap(), Answer::Impossible);
        }
    }
}

#[test]
fn full_problem_can_require_more_than_the_first_cycle() {
    let p = BoundsPlan::compile(
        1,
        1,
        &[
            rule(Input(0), Output(0), 0, 2),
            rule(Input(0), Output(0), 3, 10),
            rule(Input(0), Output(0), 8, 10),
        ],
    )
    .unwrap();
    let c = Conflict {
        cycle: vec![Limit::Maximum(0), Limit::Minimum(1)],
    };
    let x = [0];
    assert_eq!(c.verify(&p, &x), Ok(-1));
    let rs = c
        .repairs(&p, &x)
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(rs.len(), 1);
    let r = &rs[0];
    assert_eq!(
        (r.side, r.before, r.after, r.amount()),
        (Limit::Maximum(0), 2, 8, 6)
    );
    assert_eq!(r.witness, [8]);
    assert!(r.verify(&p, &[1]).is_err());
    let mut bad = r.clone();
    bad.after += 1;
    assert!(bad.verify(&p, &x).is_err());
    bad.after -= 2;
    assert!(bad.verify(&p, &x).is_err());
    bad = r.clone();
    bad.obstruction.cycle.clear();
    assert!(bad.verify(&p, &x).is_err());
}

#[test]
fn fixed_inputs_machine_limits_and_independent_conflicts() {
    let p = BoundsPlan::compile(2, 1, &[rule(Input(0), Input(1), i64::MIN, i64::MIN)]).unwrap();
    let rs = options(&p, &[0, i64::MAX]);
    assert_eq!(rs[0].amount(), u64::MAX);
    assert_eq!(rs[0].after, i64::MAX);
    assert!(options(&p, &[i64::MIN, i64::MAX]).is_empty());
    let p = BoundsPlan::compile(1, 1, &[rule(Input(0), Output(0), 1, 5)]).unwrap();
    let rs = options(&p, &[i64::MAX]);
    assert_eq!(rs.len(), 1);
    assert_eq!(rs[0].side, Limit::Minimum(0));
    assert_eq!(rs[0].after, 0);
    let p = BoundsPlan::compile(
        0,
        2,
        &[
            rule(Output(0), Output(0), 1, 2),
            rule(Output(1), Output(1), -2, -1),
        ],
    )
    .unwrap();
    assert!(options(&p, &[]).is_empty());
}

#[test]
#[ignore = "requires Lean 4.36.0"]
fn lean_proves_both_directions_and_rejects_larger_claim() {
    let dir = tempfile::tempdir().unwrap();
    let check = |source: String, expected: bool| {
        let path = dir.path().join("Repair.lean");
        std::fs::write(&path, source).unwrap();
        let out = std::process::Command::new("lean")
            .arg("-DwarningAsError=true")
            .arg(path)
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&out.stdout);
        assert_eq!(out.status.success(), expected, "{log}");
        if !expected {
            assert!(log.contains("omega could not prove"), "{log}");
        }
    };
    let p = BoundsPlan::compile(
        1,
        1,
        &[
            rule(Input(0), Output(0), -3, -2),
            rule(Input(0), Output(0), 2, 3),
        ],
    )
    .unwrap();
    let rs = options(&p, &[1]);
    assert_eq!(rs.len(), 2);
    for r in rs {
        let source = r.lean(&p, &[1]).unwrap();
        check(source.replace("4 ≤ change", "5 ≤ change"), false);
        check(source, true);
    }
}
