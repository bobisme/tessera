use tessera::indexed::{Accumulator::*, PrefixRule, Program};

const PRODUCT: &str = include_str!("../examples/interaction.tes");
const DIST: &str = include_str!("../examples/distance.tes");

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
        [PrefixRule::SignedMass {
            lower: -8_000_000_000_000_000_000,
            upper: 8_000_000_000_000_000_000
        }]
    );
    let xs = [i64::MIN];
    let p = Program::parse("f(x) ← ∑i x[i]").unwrap();
    assert_eq!(p.plan().unwrap().adaptive(&xs).unwrap().values, xs);
}

#[test]
fn monotonicity_rescues_sparse_outliers() {
    let p = Program::parse(DIST).unwrap();
    let mut xs = vec![0; 100_000];
    xs[0] = 6_000_000;
    let d = p.plan().unwrap().adaptive(&xs).unwrap();
    assert_eq!(d.rules, [PrefixRule::Monotone]);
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
