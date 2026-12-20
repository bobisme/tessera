use tessera::indexed::{GapProperties, GapSolutions, GapViolation};

#[test]
fn extrema_match_all_bounded_walks() {
    for step in 0..=3 {
        for cap in 0..=4 {
            for first in 0..=cap {
                for last in 0..=cap {
                    let mut walks = vec![vec![0]];
                    for d in 1..=9 {
                        let mut next = vec![];
                        for xs in walks {
                            let x = *xs.last().unwrap();
                            for y in x..=cap.min(x + step) {
                                if (d == 2 && y != first) || (d == 5 && y != last) {
                                    continue;
                                }
                                let mut row = xs.clone();
                                row.push(y);
                                next.push(row);
                            }
                        }
                        walks = next;
                    }
                    let spec = GapProperties::new(step, cap, &[(5, last), (2, first)]);
                    assert_eq!(spec.is_err(), walks.is_empty());
                    if walks.is_empty() {
                        continue;
                    }
                    let spec = spec.unwrap();
                    let (lo, hi) = match spec.solve().unwrap() {
                        GapSolutions::Unique(law) => {
                            assert_eq!(walks.len(), 1);
                            (law.clone(), law)
                        }
                        GapSolutions::Ambiguous {
                            lower,
                            upper,
                            distance,
                        } => {
                            assert_ne!(
                                lower.predict(&[0, distance]),
                                upper.predict(&[0, distance])
                            );
                            let widths = (0..=9)
                                .map(|d| {
                                    let values = walks.iter().map(|xs| xs[d]);
                                    values.clone().max().unwrap() - values.min().unwrap()
                                })
                                .collect::<Vec<_>>();
                            let max = widths.iter().max().unwrap();
                            assert_eq!(
                                widths.iter().position(|w| w == max),
                                Some(distance as usize)
                            );
                            assert!(spec.lean_unique().is_err());
                            (lower, upper)
                        }
                    };
                    for law in [&lo, &hi] {
                        assert_eq!(spec.violation(law).unwrap(), None);
                    }
                    for d in 0..=9 {
                        let values = walks.iter().map(|xs| i128::from(xs[d]));
                        assert_eq!(lo.predict(&[0, d as i64]), values.clone().min());
                        assert_eq!(hi.predict(&[0, d as i64]), values.max());
                    }
                }
            }
        }
    }
}

#[test]
fn contradictions_counterexamples_and_limits() {
    assert!(GapProperties::new(1, 2, &[(0, 1)]).is_err());
    assert!(GapProperties::new(1, 2, &[(1, 0), (1, 1)]).is_err());
    assert!(
        GapProperties::new(1, 2, &[(i64::MAX, 0)])
            .unwrap()
            .solve()
            .is_err()
    );
    let GapSolutions::Unique(law) = GapProperties::new(2, 10, &[(5, 10)])
        .unwrap()
        .solve()
        .unwrap()
    else {
        panic!()
    };
    for (spec, violation) in [
        (
            GapProperties::new(1, 10, &[]),
            GapViolation::Rate { start: 0, rate: 2 },
        ),
        (
            GapProperties::new(2, 8, &[]),
            GapViolation::Cap { distance: 5 },
        ),
        (
            GapProperties::new(2, 10, &[(3, 0)]),
            GapViolation::Anchor {
                distance: 3,
                expected: 0,
                actual: 6,
            },
        ),
    ] {
        assert_eq!(spec.unwrap().violation(&law).unwrap(), Some(violation));
    }
}

#[test]
#[ignore = "requires Lean 4.36.0"]
fn lean_checks_existence_and_uniqueness() {
    let dir = tempfile::tempdir().unwrap();
    for (step, cap, points) in [
        (2, 10, &[(3, 0), (8, 10)][..]),
        (0, 10, &[]),
        (4, 3, &[(1, 3)]),
        (3, 6, &[(1, 2), (2, 3), (3, 6)]),
    ] {
        let source = GapProperties::new(step, cap, points)
            .unwrap()
            .lean_unique()
            .unwrap();
        let path = dir.path().join("Rules.lean");
        std::fs::write(&path, source).unwrap();
        let output = std::process::Command::new("lean")
            .arg("-DwarningAsError=true")
            .arg(path)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
    }
}
