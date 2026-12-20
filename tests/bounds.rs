use tessera::bounds::{
    Answer, BoundsProgram, Difference,
    Slot::{self, *},
};

fn rule(from: Slot, to: Slot, min: i64, max: i64) -> Difference {
    Difference { from, to, min, max }
}

#[test]
fn compare_every_assignment_on_small_cyclic_graphs() {
    for min in -3..=3 {
        for max in -3..=3 {
            let p = BoundsProgram::compile(
                2,
                2,
                &[
                    rule(Input(0), Output(0), -2, 2),
                    rule(Input(1), Output(1), -1, 1),
                    rule(Output(0), Output(1), min, max),
                    rule(Output(1), Input(0), -2, 3),
                ],
            )
            .unwrap();
            for x in -2..=2 {
                for y in -2..=2 {
                    let mut valid = vec![];
                    for a in x - 2..=x + 2 {
                        for b in y - 1..=y + 1 {
                            if (min..=max).contains(&(b - a)) && (-2..=3).contains(&(x - b)) {
                                valid.push(vec![a, b]);
                            }
                        }
                    }
                    match p.run(&[x, y]).unwrap() {
                        Answer::Impossible => assert!(valid.is_empty()),
                        Answer::Unique(v) => assert_eq!(valid, [v]),
                        Answer::Ambiguous { lower, upper, ask } => {
                            assert!(valid.contains(&lower) && valid.contains(&upper));
                            assert_ne!(lower, upper);
                            for v in valid {
                                for i in 0..2 {
                                    assert!(lower[i] <= v[i] && v[i] <= upper[i]);
                                }
                            }
                            assert_eq!(ask, usize::from(upper[1] - lower[1] > upper[0] - lower[0]));
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn domain_edges_and_disconnected_slots() {
    let p = BoundsProgram::compile(1, 1, &[rule(Input(0), Output(0), 1, 2)]).unwrap();
    assert_eq!(p.run(&[i64::MAX]).unwrap(), Answer::Impossible);
    assert_eq!(
        p.run(&[i64::MAX - 1]).unwrap(),
        Answer::Unique(vec![i64::MAX])
    );
    assert!(p.run(&[]).is_err());
    assert!(BoundsProgram::compile(1, 1, &[rule(Input(1), Output(0), 0, 1)]).is_err());
    let free = BoundsProgram::compile(0, 1, &[]).unwrap();
    assert_eq!(
        free.run(&[]).unwrap(),
        Answer::Ambiguous {
            lower: vec![i64::MIN],
            upper: vec![i64::MAX],
            ask: 0
        }
    );
    let p = BoundsProgram::compile(1, 1, &[rule(Input(0), Output(0), i64::MIN, i64::MIN)]).unwrap();
    assert_eq!(p.run(&[0]).unwrap(), Answer::Unique(vec![i64::MIN]));
    let bad = BoundsProgram::compile(0, 1, &[rule(Output(0), Output(0), 1, 1)]).unwrap();
    assert_eq!(bad.run(&[]).unwrap(), Answer::Impossible);
}

#[test]
#[ignore = "requires Lean 4.36.0"]
fn lean_checks_all_inputs_and_rejects_wrong_formulas() {
    let dir = tempfile::tempdir().unwrap();
    let check = |source: String, expected: bool| {
        let path = dir.path().join("Bounds.lean");
        std::fs::write(&path, source).unwrap();
        let result = std::process::Command::new("lean")
            .arg("-DwarningAsError=true")
            .arg(path)
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&result.stdout);
        assert_eq!(result.status.success(), expected, "{log}");
        if !expected {
            assert!(log.contains("omega could not prove"), "{log}");
        }
    };
    let p = BoundsProgram::compile(
        2,
        2,
        &[
            rule(Input(0), Output(0), 2, 5),
            rule(Output(0), Output(1), 3, 6),
            rule(Output(1), Input(1), 1, 4),
        ],
    )
    .unwrap();
    check(p.lean(), true);
    let altered = p.lean().replacen("_x0 + (2)", "_x0 + (3)", 1);
    assert_ne!(altered, p.lean());
    check(altered, false);
    check(BoundsProgram::compile(0, 1, &[]).unwrap().lean(), true);
    check(
        BoundsProgram::compile(2, 1, &[rule(Output(0), Output(0), 1, 1)])
            .unwrap()
            .lean(),
        true,
    );
}
