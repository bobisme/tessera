use tessera::indexed::{
    InteractionLaw::{Stable, Unspecified},
    PairCost, PrefixLaw, PrefixSearch,
};

fn search(source: &str) -> (PairCost, PrefixSearch) {
    let cost = PairCost::parse(source).unwrap();
    let found = PrefixLaw::discover(|x, y| cost.eval(x, y).ok_or("overflow".into())).unwrap();
    (cost, found)
}

#[test]
fn discovered_sums_match_every_small_array() {
    // The last two vanish on the row x = 0, which hides their cut there.
    for (source, cuts, statistics) in [
        ("(abs (- x y))", 1, 2),
        ("(if (< y x) (* (- x y) (- x y)) (* 3 (- y x)))", 1, 3),
        ("(min (abs (- x y)) 3)", 3, 2),
        ("(* (+ x 1) (- y 2))", 0, 1),
        ("0", 0, 0),
        ("(if (< y (- 0 x)) (* x y) 0)", 1, 1),
        ("(* x (abs y))", 1, 1),
    ] {
        let (cost, found) = search(source);
        let law = found.law.expect(source);
        assert_eq!(law.cuts().len(), cuts, "{source}");
        assert_eq!(law.statistics().len(), statistics, "{source}");
        for n in 0..=5 {
            for mut code in 0..4usize.pow(n) {
                let xs: Vec<_> = (0..n)
                    .map(|_| {
                        let x = [-4, 0, 2, 3][code % 4];
                        code /= 4;
                        x
                    })
                    .collect();
                let cost = |x, y| i128::from(cost.eval(x, y).unwrap());
                let rows: Vec<i128> = xs
                    .iter()
                    .map(|&x| xs.iter().map(|&y| cost(x, y)).sum())
                    .collect();
                assert_eq!(law.rows(&xs).unwrap(), rows, "{source} {xs:?}");
                let others: Vec<_> = rows.iter().zip(&xs).map(|(r, &x)| r - cost(x, x)).collect();
                assert_eq!(law.contributions(Stable, &xs), Some(others));
            }
        }
        assert_eq!(law.contributions(Unspecified, &[1, 2]), None);
    }
}

#[test]
fn costs_outside_the_grammar_are_declined() {
    for source in [
        "(* (abs x) y)",
        "(+ (abs (- x y)) (abs y))",
        "(* (- x y) (* (* (- x y) (- x y)) (* (- x y) (- x y))))",
    ] {
        assert!(search(source).1.law.is_none(), "{source}");
    }
    let parity = PrefixLaw::discover(|x, y| Ok((x + y).rem_euclid(2))).unwrap();
    assert!(parity.law.is_none());
    let error = PrefixLaw::discover(|_, _| Err("unavailable".into())).unwrap_err();
    assert_eq!(error, "unavailable");
}

#[test]
fn overflow_is_reported() {
    let law = search("(abs (- x y))").1.law.unwrap();
    let xs = [i64::MIN, i64::MAX, i64::MAX];
    let d = i128::from(u64::MAX);
    assert_eq!(law.rows(&xs), Some(vec![2 * d, d, d]));
    let cubic = search("(* (- x y) (* (- x y) (- x y)))").1.law.unwrap();
    assert_eq!(cubic.rows(&xs), None);
}

#[test]
fn malformed_costs_are_refused() {
    for source in ["", "(", "(+ x)", "(+ x y) y", "(% x y)", "(if x y 1)", "z"] {
        assert!(PairCost::parse(source).is_err(), "{source}");
    }
}

#[test]
#[ignore = "requires Lean 4.36.0"]
fn lean_accepts_the_law_and_refuses_wrong_ones() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("Prefix.lean");
    let check = |source: String| {
        std::fs::write(&file, source).unwrap();
        let out = std::process::Command::new("lean")
            .arg("-DwarningAsError=true")
            .arg(&file)
            .output()
            .unwrap();
        let text = String::from_utf8(out.stdout).unwrap();
        if out.status.success() {
            assert!(!text.contains("sorryAx"), "{text}");
        } else {
            // Only the pointwise identity may fail.
            assert!(text.contains("`grind` failed"), "{text}");
        }
        out.status.success()
    };
    for source in ["(min (abs (- x y)) 3)", "(* x (abs y))", "0"] {
        let (cost, found) = search(source);
        assert!(check(found.law.unwrap().lean(&cost)), "{source}");
    }
    let (cost, found) = search("(max x y)");
    let law = found.law.unwrap();
    assert!(!check(law.clone().with_cut(0, (1, 5)).lean(&cost)));
    // This bump escapes the search, so the proof has to catch it.
    let (bump, found) = search("(max x (if (< (abs (- (- x y) 500)) 1) (+ x 1) y))");
    assert_eq!(found.law.as_ref(), Some(&law));
    assert!(!check(law.lean(&bump)));
}
