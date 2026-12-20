use tessera::indexed::GapLaw;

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
    for (law, bands, expected) in [
        (&law, &[(0, 1), (3, 4), (17, 7)][..], true),
        (&law, &[(0, 1), (3, 4), (17, 8)], false),
        (&zero, &[], true),
        (&zero, &[(100, 1)], false),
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
