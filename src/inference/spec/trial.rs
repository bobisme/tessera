use super::*;

// Every output is constrained to be a submultiset. Enumerating all lists
// over the input alphabet through its length covers the entire output space.
fn outputs(g: &Graph, xs: &[i64]) -> Vec<Vec<i64>> {
    let input = Value::Vector(xs.to_vec());
    let mut keys = xs.to_vec();
    keys.sort_unstable();
    keys.dedup();
    crate::check::inputs(&keys, xs.len() as u32)
        .filter(|ys| {
            let output = Value::Vector(ys.clone());
            g.contracts
                .iter()
                .filter(|c| c.output.is_some())
                .all(|c| c.accepts(&input, &output))
        })
        .collect()
}

fn replay(g: &Graph, xs: &[i64], expected: &[i64]) {
    for optimize in [false, true] {
        let slots = g.execute(xs.to_vec(), optimize).unwrap();
        let Value::Vector(actual) = &slots[g.outputs[0].1] else {
            panic!("expected integer vector")
        };
        assert_eq!(actual, expected, "input {xs:?}, optimize={optimize}");
    }
}

#[test]
fn specification_matrix() {
    let options = [
        "length = input",
        "nondecreasing",
        "nonincreasing",
        "distinct",
        "positive",
        "length = 2",
        "nonempty",
    ];
    let mut counts = [0; 4];
    let (mut repaired, mut alternatives, mut checks) = (0, 0, 0);
    let mut original_checks = 0;
    for pre in [
        "",
        "requires input positive",
        "requires input distinct",
        "requires input length = 2",
        "requires input nonempty",
    ] {
        for mask in 0..1 << options.len() {
            let mut source = format!("{pre}\nensures result submultiset-of input\n");
            for (i, p) in options.iter().enumerate() {
                if mask & (1 << i) != 0 {
                    source.push_str(&format!("ensures result {p}\n"));
                }
            }
            let g = crate::parse(&format!("{source}f(x) ← x")).unwrap();
            match specification(&source).unwrap() {
                Specification::Complete(_) => {
                    counts[0] += 1;
                    let generated = synthesize(&source).unwrap();
                    for xs in
                        crate::check::inputs(&[0, 1, -1, 2], 4).filter(|xs| g.admit(xs).is_ok())
                    {
                        let valid = outputs(&g, &xs);
                        assert_eq!(valid.len(), 1, "{source} {xs:?}");
                        replay(&generated.graph, &xs, &valid[0]);
                        original_checks += 1;
                    }
                }
                Specification::Ambiguous {
                    input,
                    first,
                    second,
                } => {
                    counts[1] += 1;
                    assert!(g.admit(&input).is_ok());
                    let all = outputs(&g, &input);
                    assert!(
                        first != second && all.contains(&first) && all.contains(&second),
                        "{source}"
                    );
                    let (_, repairs) = repair(&source).unwrap();
                    repaired += usize::from(!repairs.is_empty());
                    alternatives += repairs.len();
                    for option in repairs {
                        assert!(
                            option
                                .additions
                                .iter()
                                .all(|line| line.starts_with("ensures result "))
                        );
                        let header = format!("{source}{}\n", option.additions.join("\n"));
                        assert!(matches!(
                            specification(&header).unwrap(),
                            Specification::Complete(_)
                        ));
                        let fixed = interface(&header).unwrap();
                        let generated = synthesize(&header).unwrap();
                        let kept = match option.keeps {
                            Kept::A => &first,
                            Kept::B => &second,
                        };
                        assert_eq!(outputs(&fixed, &input), std::slice::from_ref(kept));
                        for xs in
                            crate::check::inputs(&[0, 1, -1, 2], 4).filter(|xs| g.admit(xs).is_ok())
                        {
                            let valid = outputs(&fixed, &xs);
                            assert_eq!(valid.len(), 1, "{header} {xs:?}");
                            replay(&generated.graph, &xs, &valid[0]);
                            checks += 1;
                        }
                    }
                }
                Specification::NoOutput { input, .. } => {
                    counts[2] += 1;
                    assert!(
                        g.admit(&input).is_ok() && outputs(&g, &input).is_empty(),
                        "{source} {input:?}"
                    );
                }
                Specification::Inconclusive { .. } => counts[3] += 1,
            }
        }
    }
    println!("complete, ambiguous, no output, inconclusive: {counts:?}");
    println!("{original_checks} admitted inputs for original complete specifications");
    println!(
        "{repaired} headers repaired, {alternatives} alternatives, {checks} admitted input checks"
    );
    assert_eq!(counts, [26, 109, 505, 0]);
    assert_eq!((repaired, alternatives, checks), (37, 58, 7534));
}

#[test]
fn selection_repairs() {
    let mut checks = 0;
    for k in 1..=3 {
        for order in ["nondecreasing", "nonincreasing"] {
            let source = format!(
                "requires input length ≥ {k}\nensures result length = {k}\nensures result submultiset-of input\nensures result {order}\n"
            );
            let (_, options) = repair(&source).unwrap();
            assert_eq!(options.len(), 2);
            for r in options {
                let header = format!("{source}{}", r.additions.join("\n"));
                let g = interface(&header).unwrap();
                let generated = synthesize(&header).unwrap();
                for mut xs in
                    crate::check::inputs(&[0, 1, -1, 2], 4).filter(|xs| g.admit(xs).is_ok())
                {
                    let actual = outputs(&g, &xs);
                    let input = xs.clone();
                    xs.sort_unstable();
                    if r.additions[0].contains("largest-of") {
                        xs.reverse();
                    }
                    xs.truncate(k);
                    xs.sort_unstable();
                    if order == "nonincreasing" {
                        xs.reverse();
                    }
                    replay(&generated.graph, &input, &xs);
                    assert_eq!(actual, [xs]);
                    checks += 1;
                }
            }
        }
    }
    println!("{checks} repaired selection checks");
}

#[test]
fn synthesis_sweep() {
    sweep(false);
}

#[test]
fn composition_sweep() {
    sweep(true);
}

fn sweep(compose: bool) {
    let mut elapsed = vec![];
    let mut trials = 0;
    let mut candidates = 0;
    let mut optimized = 0;
    let mut refused = 0;
    for k in [0usize, 1, 2, 3, 4, 16, 17, 64] {
        for kind in ["smallest", "largest"] {
            let mut library = Library::default();
            if compose {
                let direction = if kind == "smallest" {
                    "nondecreasing"
                } else {
                    "nonincreasing"
                };
                library
                    .add(
                        "ordered",
                        &format!("ensures result permutation-of input\nensures result {direction}"),
                    )
                    .unwrap();
                library.add("first",&format!("requires input length ≥ {k}\nrequires input {direction}\nensures result length = {k}\nensures result {kind}-of input\nensures result {direction}")).unwrap();
            }
            for order in ["nondecreasing", "nonincreasing"] {
                let header = format!(
                    "requires input length ≥ {k}\nensures result length = {k}\nensures result {kind}-of input\nensures result {order}"
                );
                let start = std::time::Instant::now();
                let generated = library.synthesize(&header).unwrap();
                elapsed.push(start.elapsed());
                if compose && k > 0 {
                    assert_eq!(
                        generated.helpers,
                        ["ordered", "first"],
                        "{}",
                        generated.source
                    );
                }
                let direct = compose.then(|| synthesize(&header).unwrap());
                candidates += generated.candidates;
                let g = crate::parse(&generated.source).unwrap();
                optimized += usize::from(!g.obligations().is_empty());
                let extra = [k, k + 1, k + 17].map(|n| {
                    (0..n)
                        .map(|i| [i64::MAX, 1, 0, i64::MIN, -1, 1][i % 6])
                        .collect::<Vec<_>>()
                });
                for xs in crate::check::failure_inputs().chain(extra) {
                    if xs.len() < k {
                        assert!(g.admit(&xs).is_err());
                        if let Some(d) = &direct {
                            assert!(d.graph.admit(&xs).is_err());
                        }
                        refused += 1;
                        continue;
                    }
                    let mut expected = xs.clone();
                    expected.sort_unstable();
                    let mut expected = if kind == "smallest" {
                        expected[..k].to_vec()
                    } else {
                        expected[expected.len() - k..].to_vec()
                    };
                    if order == "nonincreasing" {
                        expected.reverse();
                    }
                    replay(&g, &xs, &expected);
                    if let Some(d) = &direct {
                        replay(&d.graph, &xs, &expected);
                    }
                    trials += 1;
                }
            }
        }
    }
    elapsed.sort();
    assert_eq!((trials, refused, optimized), (29956, 19900, 24));
    println!(
        "{} headers, {candidates} candidates, {optimized} optimized, {trials} admitted, {refused} excluded, median {:?}",
        elapsed.len(),
        (elapsed[15] + elapsed[16]) / 2
    );
}
