use super::*;
use crate::Value;

fn check_values<T: PartialOrd + Copy>(xs: &[T], facts: Facts, zero: T) {
    for (i, &x) in xs.iter().enumerate() {
        match facts.sign {
            Sign::Zero => assert!(x == zero),
            Sign::Positive => assert!(x > zero),
            Sign::Nonnegative => assert!(x >= zero),
            Sign::Any => {}
        }
        if facts.unique {
            assert!(!xs[..i].contains(&x));
        }
        if i > 0 {
            match facts.order {
                Order::Asc => assert!(xs[i - 1] <= x),
                Order::Desc => assert!(xs[i - 1] >= x),
                Order::Unknown => {}
            }
        }
    }
}

fn validate(state: &State, slots: &[Value], input_len: usize) {
    let mut lengths = vec![None; state.dims.len()];
    assert_eq!(state.slots.len(), slots.len());
    for (&facts, value) in state.slots.iter().zip(slots) {
        let n = match value {
            Value::Int(x) => {
                check_values(&[*x], facts, 0);
                facts.length_of.map(|_| *x as usize)
            }
            Value::Real(x) => {
                check_values(&[*x], facts, 0.0);
                None
            }
            Value::Vector(xs) => {
                check_values(xs, facts, 0);
                Some(xs.len())
            }
            Value::Reals(xs) => {
                check_values(xs, facts, 0.0);
                Some(xs.len())
            }
            Value::Counts(rows) => {
                let keys = rows.iter().map(|row| row.0).collect::<Vec<_>>();
                check_values(&keys, facts, 0);
                Some(rows.len())
            }
            Value::Large(x) if x.is_int() => {
                check_values(&[x.real().unwrap()], facts, 0.0);
                None
            }
            // No order of numbers beyond the first 53 bits.
            Value::Large(x) => {
                let facts = Facts {
                    order: Order::Unknown,
                    unique: false,
                    ..facts
                };
                let xs = x.items();
                let reals = xs.iter().map(|x| match x {
                    Value::Large(x) => x.real().unwrap(),
                    Value::Int(x) => *x as f64,
                    _ => unreachable!("an item of a vector"),
                });
                check_values(&reals.collect::<Vec<_>>(), facts, 0.0);
                x.len()
            }
            Value::Bool(_) | Value::Record(_) | Value::Tuple(_) => {
                unreachable!("not a reference scalar or vector slot")
            }
        };
        if let Some(d) = facts.dim.or(facts.length_of) {
            let n = n.unwrap();
            let b = state.dims[d];
            assert!((b.min..=b.max).contains(&n) && n <= input_len);
            assert_eq!(*lengths[d].get_or_insert(n), n);
        } else {
            assert!(n.is_none());
        }
    }
}

#[test]
fn contract_matrix() {
    let inputs = crate::check::failure_inputs().collect::<Vec<_>>();
    let mut inferred = 0;
    let mut refuted = 0;
    let mut unknown = 0;
    let mut checked = 0;
    for pre in [
        "nonempty",
        "length = 2",
        "positive",
        "nonnegative",
        "distinct",
        "nondecreasing",
        "nonincreasing",
    ] {
        for body in [
            "x",
            "sort(x)",
            "reverse(x)",
            "positive(x)",
            "x → frequencies → keysByCount(asc)",
            "x → take 2",
            "x - x",
            "x²",
        ] {
            for post in [
                "nonempty",
                "length = 2",
                "positive",
                "nonnegative",
                "distinct",
                "nondecreasing",
                "nonincreasing",
            ] {
                let program = format!("requires input {pre}\nensures result {post}\nf(x) ← {body}");
                let g = crate::parse(&program).unwrap();
                let report = g.analyze();
                let mut violation = false;
                for xs in &inputs {
                    if g.admit(xs).is_err() {
                        continue;
                    }
                    let Ok(values) = g.body(xs.clone(), false) else {
                        continue;
                    };
                    checked += 1;
                    let c = &g.contracts[1];
                    violation |= !c.holds(&values);
                }
                if report.unresolved == 0 {
                    inferred += 1;
                    assert!(!violation, "{program}");
                } else if violation {
                    refuted += 1;
                    assert!(report.to_string().contains("refuted:"), "{program}");
                } else {
                    unknown += 1;
                    println!("Unconfirmed:\n{program}");
                    assert!(report.to_string().contains("unconfirmed:"), "{program}");
                }
            }
        }
    }
    println!(
        "{inferred} inferred, {refuted} refuted, {unknown} unconfirmed; {checked} admitted returns"
    );
}

#[test]
fn generated_graphs() {
    let stages = [
        "positive",
        "sort",
        "reverse",
        "take 0",
        "take 2",
        "frequencies → keysByCount(desc)",
    ];
    let mut programs = Vec::new();
    for first in stages {
        for second in stages {
            for third in stages {
                programs.push(format!("f(x) ← x → {first} → {second} → {third}"));
            }
        }
    }
    let terms = [
        "x",
        "x - x",
        "x²",
        "length(x)",
        "sum(x)",
        "product(x)",
        "x → take 2",
        "positive(x)",
        "x / length(x)",
        "map(toF64, x)",
        "toF64(sum(x))",
    ];
    for left in terms {
        for right in terms {
            for op in ["+", "-", "×", "÷"] {
                programs.push(format!("f(x) ← ({left}) {op} ({right})"));
            }
        }
    }
    programs.extend(
        [
            include_str!("../../examples/stats.tes"),
            include_str!("../../examples/prefixes.tes"),
            include_str!("../../examples/day1.tes"),
        ]
        .map(String::from),
    );
    let inputs = crate::check::inputs(&[0, 1, -1, 2, i64::MIN, i64::MAX], 4).collect::<Vec<_>>();
    let (mut safe, mut impossible, mut successes) = (0, 0, 0);
    let (mut promises, mut requirements, mut replayed) = (0, 0, 0);
    let mut refused = 0;
    for program in &programs {
        let graph = match crate::parse(program) {
            Ok(graph) => graph,
            Err(error) => {
                assert!(
                    error.contains("write map(toF64, ") || error.contains("write toF64("),
                    "{program}: {error}"
                );
                refused += 1;
                continue;
            }
        };
        let safety = graph.analyze().safety;
        safe += usize::from(safety == Safety::Safe);
        impossible += usize::from(safety == Safety::Impossible);
        let mut state = State::new();
        let mut proposed = None;
        if safety != Safety::Impossible {
            let s = graph.suggest().unwrap();
            promises += s.promises.len();
            requirements += s.requirements.len();
            let header = s.promises.join("\n");
            let independent = crate::parse(&format!("{header}\n{program}")).unwrap();
            assert_eq!(independent.analyze().unresolved, 0, "{program}");
            let full = crate::parse(&format!(
                "{}\n{header}\n{program}",
                s.requirements.join("\n")
            ))
            .unwrap();
            let analysis = full.analyze();
            assert_eq!(analysis.unresolved, 0, "{program}");
            assert_eq!(analysis.guards.len(), s.remaining.len(), "{program}");
            proposed = Some(full);
            for i in 0..graph.nodes.len() {
                state.step(&graph, i).unwrap();
            }
        } else {
            assert!(graph.suggest().is_err());
        }
        for xs in &inputs {
            let result = graph.evaluate(xs.clone());
            if let Some(full) = &proposed {
                let after = full.evaluate(xs.clone());
                assert_eq!(
                    result.as_ref().ok(),
                    after.as_ref().ok(),
                    "{program} {xs:?}"
                );
                replayed += 1;
            }
            match result {
                Err(e) => assert_ne!(safety, Safety::Safe, "{program} {xs:?}: {e}"),
                Ok(slots) => {
                    assert_ne!(safety, Safety::Impossible, "{program} {xs:?}");
                    validate(&state, &slots, xs.len());
                    successes += 1;
                }
            }
        }
    }
    assert!((50..200).contains(&refused), "{refused}");
    println!("Synthesis: {promises} promises, {requirements} requirements; {replayed} replays");
    println!(
        "{} programs × {} inputs: {safe} safe, {impossible} impossible; {successes} successful executions",
        programs.len(),
        inputs.len()
    );
}
