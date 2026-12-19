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
    assert_eq!(counts, [26, 109, 505, 0]);
}
