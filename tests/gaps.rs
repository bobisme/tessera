use tessera::indexed::{GapLaw, GapShape};

#[test]
fn all_small_signed_tariffs_recover_their_actual_changes() {
    // Include redundant bands, opposing changes, and a long unobserved gap.
    for mut code in 0..3usize.pow(6) {
        let mut expected = vec![];
        let mut previous = 0;
        let bands = [0, 6, 7, 8, 9, 32].map(|start| {
            let rate = (code % 3) as i64 - 1;
            code /= 3;
            if rate != previous {
                expected.push((start, i128::from(rate - previous)));
            }
            previous = rate;
            (start, rate)
        });
        let r = GapLaw::refine(
            80,
            |xs| Ok(charge(xs, &bands)),
            |law| law.challenge_bands(&bands),
        )
        .unwrap();
        assert_eq!(r.conjecture.unwrap().hinges(), expected, "{bands:?}");
    }
}

fn charge(xs: &[i64], bands: &[(i64, i64)]) -> i64 {
    let mut total = 0;
    for (i, &x) in xs.iter().enumerate() {
        for &y in &xs[..i] {
            for (k, &(start, rate)) in bands.iter().enumerate() {
                let d = (x - y).abs();
                let end = bands.get(k + 1).map_or(d, |b| b.0.min(d));
                total += (end - start).max(0) * rate;
            }
        }
    }
    total
}

#[test]
fn refine_hidden_changes_without_a_horizon() {
    for (bands, shape) in [
        (&[(0, 1), (9000, 5)][..], GapShape::Convex),
        (&[(0, 4), (64, 1)], GapShape::Concave),
        (&[(0, 2), (85, 4), (86, 0), (87, 2)], GapShape::Mixed),
        (&[(0, -2)], GapShape::Linear),
        (&[(0, 3), (51, -1), (65, 5), (999, 0)], GapShape::Mixed),
    ] {
        let run = |budget| {
            let mut seen = std::collections::HashSet::new();
            let r = GapLaw::refine(
                budget,
                |xs| {
                    assert!(seen.insert(xs.to_vec()));
                    Ok(charge(xs, bands))
                },
                |law| law.challenge_bands(bands),
            )
            .unwrap();
            assert_eq!(r.observations, seen.len());
            r
        };
        let r = run(128);
        assert_eq!(r.challenges.is_empty(), shape == GapShape::Linear);
        let law = r.conjecture.unwrap();
        assert_eq!(law.shape(), shape);
        for d in 0..=10000 {
            let xs = [0, d, 3, 3, -5];
            assert_eq!(law.predict(&xs), Some(charge(&xs, bands).into()));
        }
        for budget in 0..r.observations {
            let r = run(budget);
            assert_eq!(r.observations, budget);
            assert!(r.conjecture.is_none());
        }
    }
}

#[test]
fn challenge_is_fallible_and_cannot_supply_answers() {
    for gap in [-1, 0, 5, 100] {
        assert!(GapLaw::refine(32, |_| Ok(0), |_| Ok(Some(gap))).is_err());
    }
    assert_eq!(
        GapLaw::refine(32, |_| Ok(0), |_| Err("checker unavailable".into())).unwrap_err(),
        "checker unavailable"
    );
    let r = GapLaw::refine(32, |x| Ok(i64::from(x.len() > 2)), |_| panic!()).unwrap();
    assert!(r.conjecture.is_none() && r.witness.is_some());
    let blind = GapLaw::refine(32, |_| Ok(0), |_| Ok(None))
        .unwrap()
        .conjecture
        .unwrap();
    assert!(blind.challenge_bands(&[(i64::MAX, 1)]).is_err());
    assert_eq!(blind.challenge_bands(&[(9000, 5)]).unwrap(), Some(16384));
}

fn tariff(x: &[i64]) -> i128 {
    let mut score = 0;
    for (i, &a) in x.iter().enumerate() {
        for &b in &x[..i] {
            let d = i128::from(a.abs_diff(b));
            score += d.min(3) + 4 * (d.min(17) - 3).max(0) + 7 * (d - 17).max(0);
        }
    }
    score
}

#[test]
fn recover_rates_and_sweep_full_range() {
    let mut trace = std::collections::HashSet::new();
    let r = GapLaw::discover(1024, 64, |xs| {
        assert!(trace.insert(xs.to_vec()));
        Ok(tariff(xs) as i64)
    })
    .unwrap();
    assert_eq!(trace.len(), r.observations);
    let law = r.conjecture.unwrap();
    assert_eq!(law.hinges(), [(0, 1), (3, 3), (17, 3)]);
    for n in 0..r.observations {
        let s = GapLaw::discover(1024, n, |xs| Ok(tariff(xs) as i64)).unwrap();
        assert_eq!(s.observations, n);
        assert!(s.conjecture.is_none());
    }
    let mut x = vec![i64::MAX, i64::MIN, 0, 0, 17, 20, 3, -3];
    for i in 0..64 {
        x.push((i * 39) % 61 - 30);
        assert_eq!(law.predict(&x), Some(tariff(&x)));
    }
}

#[test]
fn outside_the_grammar_and_hidden_breakpoints() {
    assert!(GapLaw::discover(0, 10, |_| Ok(0)).is_err());
    assert_eq!(
        GapLaw::discover(32, 8, |_| Err("overflow".into())).unwrap_err(),
        "overflow"
    );
    let r = GapLaw::discover(32, 64, |x| Ok(i64::from(x.len() > 2))).unwrap();
    assert!(r.conjecture.is_none() && r.witness.is_some());
    let zero = GapLaw::discover(32, 64, |x| {
        Ok(if x.len() == 2 {
            (x[1] - x[0] - 100).max(0)
        } else {
            0
        })
    })
    .unwrap()
    .conjecture
    .unwrap();
    assert_eq!(zero.predict(&[0, 101]), Some(0));
    assert!(zero.lean_bands(&[(1, 2), (1, 5)]).is_err());
}

#[test]
#[ignore = "requires Lean 4.36.0"]
fn prove_tariff_and_reject_a_hidden_change() {
    let dir = tempfile::tempdir().unwrap();
    let law = GapLaw::discover(1024, 64, |xs| Ok(tariff(xs) as i64))
        .unwrap()
        .conjecture
        .unwrap();
    let zero = GapLaw::discover(32, 16, |_| Ok(0))
        .unwrap()
        .conjecture
        .unwrap();
    let bump = &[(0, 2), (85, 4), (86, 0), (87, 2)];
    let mixed = GapLaw::refine(
        128,
        |xs| Ok(charge(xs, bump)),
        |law| law.challenge_bands(bump),
    )
    .unwrap()
    .conjecture
    .unwrap();
    for (law, bands, expected) in [
        (&law, &[(0, 1), (3, 4), (17, 7)][..], true),
        (&law, &[(0, 1), (3, 4), (17, 8)], false),
        (&zero, &[], true),
        (&zero, &[(100, 1)], false),
        (&mixed, bump, true),
        (&mixed, &[(0, 2)], false),
    ] {
        let path = dir.path().join("Tariff.lean");
        std::fs::write(&path, law.lean_bands(bands).unwrap()).unwrap();
        let result = std::process::Command::new("lean")
            .arg("-DwarningAsError=true")
            .arg(path)
            .output()
            .unwrap();
        assert_eq!(
            result.status.success(),
            expected,
            "{}",
            String::from_utf8_lossy(&result.stdout)
        );
    }
}
