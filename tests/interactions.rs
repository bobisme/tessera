use tessera::indexed::InteractionLaw::{Stable, Unspecified};

const ABS: &[(i64, i64)] = &[(0, 1)];
const CAPPED: &[(i64, i64)] = &[(0, 1), (3, 0)];

#[test]
fn pair_behavior_alone_is_ambiguous() {
    // An extra unit for every triple is invisible on all smaller inputs.
    let triples = |n: i64| n * (n - 1) * (n - 2) / 6;
    for n in 0..=2 {
        assert_eq!(triples(n), 0);
    }
    assert_eq!(triples(3) - 2 * triples(2) + triples(1), 1);
    assert!(Unspecified.synthesize(ABS).unwrap().is_none());
    assert!(Stable.synthesize(&[(1, 1), (1, 2)]).is_err());
}

#[test]
fn compare_every_position_including_duplicates() {
    for bands in [ABS, CAPPED, &[][..]] {
        let plan = Stable.synthesize(bands).unwrap().unwrap();
        for n in 0..=6 {
            for mut code in 0..3usize.pow(n) {
                let xs: Vec<_> = (0..n)
                    .map(|_| {
                        let x = [-4, 0, 2][code % 3];
                        code /= 3;
                        x
                    })
                    .collect();
                let expected: Vec<i128> = xs
                    .iter()
                    .map(|&x| {
                        xs.iter()
                            .map(|&y| {
                                let d = (i128::from(x) - i128::from(y)).abs();
                                if bands == ABS {
                                    d
                                } else if bands == CAPPED {
                                    d.min(3)
                                } else {
                                    0
                                }
                            })
                            .sum()
                    })
                    .collect();
                assert_eq!(plan.contributions(&xs).unwrap(), expected);
                assert_eq!(plan.total(&xs), Some(expected.iter().sum::<i128>() / 2));
            }
        }
    }
}

#[test]
fn checked_extremes() {
    let xs = [i64::MIN, i64::MAX, i64::MAX];
    let d = i128::from(u64::MAX);
    let plan = Stable.synthesize(ABS).unwrap().unwrap();
    assert_eq!(plan.contributions(&xs), Some(vec![2 * d, d, d]));
    let big = Stable.synthesize(&[(0, i64::MAX)]).unwrap().unwrap();
    assert_eq!(big.total(&xs), None);
    assert_eq!(big.contributions(&xs), None);
}

#[test]
#[ignore = "requires Lean 4.36.0"]
fn check_generated_sweeps() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("Interactions.lean");
    for bands in [ABS, CAPPED, &[][..]] {
        let source = Stable.synthesize(bands).unwrap().unwrap().lean().unwrap();
        std::fs::write(&file, source).unwrap();
        let result = std::process::Command::new("lean")
            .arg("-DwarningAsError=true")
            .arg(&file)
            .output()
            .unwrap();
        let output = String::from_utf8(result.stdout).unwrap();
        println!("{bands:?}\n{output}");
        assert!(
            result.status.success() && !output.contains("sorryAx"),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
    }
}
