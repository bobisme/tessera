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
                    for xs in
                        crate::check::inputs(&[0, 1, -1, 2], 4).filter(|xs| g.admit(xs).is_ok())
                    {
                        assert_eq!(outputs(&g, &xs).len(), 1, "{source} {xs:?}");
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
                        let kept = match option.keeps {
                            Kept::A => &first,
                            Kept::B => &second,
                        };
                        assert_eq!(outputs(&fixed, &input), std::slice::from_ref(kept));
                        for xs in
                            crate::check::inputs(&[0, 1, -1, 2], 4).filter(|xs| g.admit(xs).is_ok())
                        {
                            assert_eq!(outputs(&fixed, &xs).len(), 1, "{header} {xs:?}");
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
                let g = interface(&format!("{source}{}", r.additions.join("\n"))).unwrap();
                for mut xs in
                    crate::check::inputs(&[0, 1, -1, 2], 4).filter(|xs| g.admit(xs).is_ok())
                {
                    let actual = outputs(&g, &xs);
                    xs.sort_unstable();
                    if r.additions[0].contains("largest-of") {
                        xs.reverse();
                    }
                    xs.truncate(k);
                    xs.sort_unstable();
                    if order == "nonincreasing" {
                        xs.reverse();
                    }
                    assert_eq!(actual, [xs]);
                    checks += 1;
                }
            }
        }
    }
    println!("{checks} repaired selection checks");
}
