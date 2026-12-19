use tessera::indexed::{Accumulator::*, PrefixRule, Program};

const PRODUCT: &str = include_str!("../examples/interaction.tes");
const DIST: &str = include_str!("../examples/distance.tes");

#[test]
fn ordered_columns_include_previous_rows_and_multiple_powers() {
    for (src, v) in [
        (PRODUCT, 2_000_000_000),
        ("f(x) ← ∑i,j x[i]*x[j]+x[j]²*x[j]", 1_000_000),
    ] {
        let p = Program::parse(src).unwrap();
        let plan = p.plan().unwrap();
        let mut xs = [v, -v].repeat(15);
        xs.push(1);
        let d = plan.adaptive(&xs).unwrap();
        assert!(matches!(d.rules[0], PrefixRule::OrderedRows { .. }));
        assert_eq!(Ok(d.values), p.reference(&xs));
        xs.sort_unstable();
        assert!(plan.adaptive(&xs).is_err());
        assert_eq!(p.run(&xs), p.reference(&xs));
    }
}

#[test]
fn order_sensitive_enclosures_preserve_first_overflow() {
    for (src, v) in [
        (PRODUCT, 2_000_000_000),
        ("f(x) ← ∑i,j x[i]²*x[j]", 1_500_000),
        ("f(x) ← ∑i,j (x[i]²+x[i])*x[j]", 1_500_000),
        ("f(x) ← ∑i,j x[i]*x[j]+x[j]²-x[j]²", 1_500_000_000),
    ] {
        let p = Program::parse(src).unwrap();
        let mut xs = [v, -v].repeat(20);
        let d = p.plan().unwrap().adaptive(&xs).unwrap();
        assert!(matches!(d.rules[0], PrefixRule::OrderedRows { .. }));
        assert_eq!(Ok(d.values), p.reference(&xs));
        xs.sort_unstable();
        assert!(p.plan().unwrap().adaptive(&xs).is_err());
        assert!(p.reference(&xs).is_err());
        assert_eq!(p.run(&xs), p.reference(&xs));
    }
}

#[test]
fn exhaustive_boundary_triples() {
    let values = [
        i64::MIN,
        i64::MIN + 1,
        -3_037_000_500,
        -2_000_000_000,
        -1,
        0,
        1,
        2_000_000_000,
        3_037_000_499,
        i64::MAX,
    ];
    for src in [
        PRODUCT,
        DIST,
        "f(x) ← ∑i x[i]",
        "f(x) ← ∑i,j x[i]-x[j]",
        "f(x) ← ∑i,j (x[i]-x[j])²-(x[i]-x[j])",
        "f(x) ← ∑i,j x[i]²-x[j]²",
        "f(x) ← ∑i,j (x[i]-x[j])*(x[j]-x[i])",
        include_str!("../examples/moments.tes"),
    ] {
        let p = Program::parse(src).unwrap();
        let plan = p.plan().unwrap();
        for a in values {
            for b in values {
                for c in values {
                    let xs = [a, b, c];
                    let expected = p.reference(&xs);
                    if let Ok(d) = plan.adaptive(&xs) {
                        assert_eq!(Ok(d.values), expected, "{src} {xs:?}");
                    } else {
                        assert_eq!(p.run(&xs), expected, "{src} {xs:?}");
                    }
                }
            }
        }
    }
}

#[test]
#[ignore = "requires Lean 4.36.0"]
fn lean_rejects_an_extra_unit_of_positive_mass() {
    let p = Program::parse(include_str!("../examples/moments.tes")).unwrap();
    let mut proof = p.plan().unwrap().lean().unwrap();
    proof.push_str("\n#print axioms Indexed.checkedField1\n");
    let wrong = proof.replacen("18446744073709551614 + 1", "18446744073709551614 + 2", 1);
    assert_ne!(proof, wrong);
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("Prefix.lean");
    for (code, valid) in [(proof, true), (wrong, false)] {
        std::fs::write(&file, code).unwrap();
        let out = std::process::Command::new("lean")
            .arg("-DwarningAsError=true")
            .arg(&file)
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&out.stdout);
        assert_eq!(out.status.success(), valid, "{log}");
        if valid {
            assert!(!log.contains("sorryAx"));
        } else {
            assert!(log.contains("omega"), "{log}");
        }
    }
}

#[test]
#[ignore = "single-thread release timing trial"]
fn sparse_outlier_trial() {
    use std::{hint::black_box, time::Instant};
    fn median(mut f: impl FnMut() -> i64) -> u128 {
        black_box(f());
        let mut times = [0; 9];
        for t in &mut times {
            let start = Instant::now();
            black_box(f());
            *t = start.elapsed().as_nanos();
        }
        times.sort_unstable();
        times[4]
    }
    let p = Program::parse(DIST).unwrap();
    let plan = p.plan().unwrap();
    for n in [256usize, 1024, 4096, 100_000] {
        let mut xs = vec![0i64; n];
        xs[n / 2] = 6_000_000;
        let expected = 2 * (n as i64 - 1) * 6_000_000i64.pow(2);
        let adaptive = || plan.adaptive(black_box(&xs)).unwrap().values[0];
        let rust = || {
            let xs = black_box(&xs);
            let mut sum = 0i128;
            let mut energy = 0i64;
            for &x in xs {
                let d = x.checked_sub(xs[0]).unwrap();
                sum += d as i128;
                energy = energy.checked_add(d.checked_mul(d).unwrap()).unwrap();
            }
            i64::try_from(2 * (n as i128 * energy as i128 - sum * sum)).unwrap()
        };
        assert_eq!(adaptive(), expected);
        assert_eq!(rust(), expected);
        let direct = (n <= 1024).then(|| {
            let reference = || p.reference(black_box(&xs)).unwrap()[0];
            assert_eq!(reference(), expected);
            median(reference)
        });
        println!(
            "n={n} reference={direct:?} adaptive={}ns Rust={}ns",
            median(adaptive),
            median(rust)
        );
    }
}

#[test]
fn selects_width_and_uses_signed_mass() {
    let p = Program::parse(PRODUCT).unwrap();
    let plan = p.plan().unwrap();
    for (v, width) in [
        (23170, I32),
        (23171, I64),
        (1518500249, I64),
        (1518500250, I128),
    ] {
        let xs = [v, -v];
        let d = plan.adaptive(&xs).unwrap();
        assert_eq!(d.accumulator, width);
        assert_eq!(d.values, p.reference(&xs).unwrap());
    }
    let xs = [2_000_000_000, -2_000_000_000];
    let d = plan.adaptive(&xs).unwrap();
    assert_eq!(d.values, [0]);
    assert_eq!(
        d.rules,
        [PrefixRule::OrderedRows {
            lower: -4_000_000_000_000_000_000,
            upper: 4_000_000_000_000_000_000
        }]
    );
    let d = plan.adaptive(&[2_000_000_000, -1_000_000_000]).unwrap();
    assert_eq!(
        d.rules,
        [PrefixRule::SignedMass {
            lower: -4_000_000_000_000_000_000,
            upper: 5_000_000_000_000_000_000
        }]
    );
    let xs = [i64::MIN];
    let p = Program::parse("f(x) ← ∑i x[i]").unwrap();
    assert_eq!(p.plan().unwrap().adaptive(&xs).unwrap().values, xs);
    let d = p.plan().unwrap().adaptive(&[i64::MAX, -i64::MAX]).unwrap();
    assert_eq!(d.moments, I128);
    assert_eq!(d.values, [0]);
    let p = Program::parse("f(x) ← ∑i x[i]²²²²²").unwrap();
    for v in [1, 2, -2] {
        let xs = [v; 3];
        assert_eq!(
            p.plan().unwrap().adaptive(&xs).unwrap().values,
            p.reference(&xs).unwrap()
        );
    }
    let p = Program::parse("f(x) ← ∑i,j x[i]²-x[j]²+x[i]").unwrap();
    let xs = [-1_000_000, 1_000_000];
    assert_eq!(
        p.plan().unwrap().adaptive(&xs).unwrap().values,
        p.reference(&xs).unwrap()
    );
}

#[test]
fn monotonicity_rescues_sparse_outliers() {
    let p = Program::parse(DIST).unwrap();
    let mut xs = vec![0; 100_000];
    xs[0] = 6_000_000;
    let d = p.plan().unwrap().adaptive(&xs).unwrap();
    assert_eq!(d.rules, [PrefixRule::Monotone]);
    assert_eq!(d.moments, I64);
    assert_eq!(d.accumulator, I128);
    let expected = 2 * 99_999 * 6_000_000i64.pow(2);
    assert_eq!(d.values, [expected]);
    assert_eq!(
        tessera::composite::Program::parse(DIST)
            .unwrap()
            .run(&xs)
            .unwrap(),
        format!("⟨result: {expected}⟩")
    );
}

#[test]
fn cancellation_must_not_hide_failure() {
    for (src, xs) in [
        ("f(x) ← ∑i,j x[i]-x[j]", vec![i64::MAX, 0, 0]),
        (
            PRODUCT,
            vec![2_000_000_000; 3]
                .into_iter()
                .chain([-2_000_000_000; 3])
                .collect(),
        ),
        ("f(x) ← ∑i x[i]", vec![i64::MAX, 1, -1]),
        ("f(x) ← ∑i x[i]²-x[i]²", vec![i64::MIN]),
        (DIST, vec![0, 3_000_000_000]),
    ] {
        let p = Program::parse(src).unwrap();
        assert!(p.plan().unwrap().adaptive(&xs).is_err());
        assert!(p.reference(&xs).is_err());
        assert_eq!(p.run(&xs), p.reference(&xs));
        let mixed = tessera::composite::Program::parse(src).unwrap();
        assert_eq!(mixed.run(&xs), mixed.reference(&xs));
    }
}
