use super::*;

use crate as tessera;
include!("../../../tests/support/contract.rs");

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
                Specification::Report => unreachable!("vector trial"),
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

fn selection_corpus() -> Vec<Graph> {
    let mut corpus = vec![];
    for k in [2, 3, 4, 5] {
        for chain in ["sort", "sort → reverse"] {
            for tail in [
                "sum",
                "product",
                "positive",
                "frequencies",
                "take 1",
                "length",
            ] {
                let src =
                    format!("requires input length ≥ {k}\nf(x) ← x → {chain} → take {k} → {tail}");
                corpus.push(crate::parse(&src).unwrap());
            }
        }
    }
    corpus
}

#[test]
fn joint_rank_sweep() {
    let mut admitted = 0;
    let mut excluded = 0;
    let mut changed = 0;
    let mut targets = 0;
    for (bound, relation, order) in [
        (
            "distinct-count",
            "most-frequent-of input",
            "frequency-nonincreasing",
        ),
        (
            "distinct-count",
            "least-frequent-of input",
            "frequency-nondecreasing",
        ),
        ("length", "smallest-of input", "nondecreasing"),
        ("length", "smallest-of input", "nonincreasing"),
        (
            "positive-count",
            "smallest-of positive-input",
            "nondecreasing",
        ),
        (
            "positive-count",
            "smallest-of positive-input",
            "nonincreasing",
        ),
    ] {
        for (a, b) in [(2, 3), (3, 2), (3, 7), (7, 3), (7, 16), (16, 17), (17, 16)] {
            let cap = a.max(b);
            let mut header = format!("requires input {bound} ≥ {cap}\n");
            for (field, k) in [("first", a), ("second", b)] {
                header.push_str(&format!("ensures {field} length = {k}\nensures {field} {relation}\nensures {field} {order}\n"));
                if bound == "distinct-count" {
                    header.push_str(&format!("ensures {field} ties-by-first-occurrence\n"));
                }
            }
            let joint = synthesize(&header).unwrap();
            let local = Library::default().local(&header).unwrap();
            assert_eq!(
                joint.source,
                Library::default().enumerate(&header).unwrap().source
            );
            assert_eq!(joint.search.before, local.graph.rank_cost());
            let projected = joint
                .graph
                .contract_sites()
                .iter()
                .filter(|s| s.claim.is_projection())
                .count();
            assert_eq!(projected, usize::from(cap <= 16), "{}", joint.source);
            if cap <= 16 {
                assert!(joint.search.after < joint.search.before);
                assert_eq!(joint.search.after.bounded_entries, cap);
                changed += 1;
            } else {
                assert_eq!(joint.source, local.source);
            }
            targets += 1;
            let extra = (0..32).map(|seed| {
                (0..128)
                    .map(|i| ((i * i + seed * i + seed) % 83) as i64 - 21)
                    .collect::<Vec<_>>()
            });
            for xs in crate::check::inputs(&[i64::MIN, 0, 1, i64::MAX], 5).chain(extra) {
                let available = match bound {
                    "distinct-count" => xs.iter().collect::<std::collections::HashSet<_>>().len(),
                    "positive-count" => xs.iter().filter(|&&x| x > 0).count(),
                    _ => xs.len(),
                };
                if available < cap {
                    assert!(local.graph.admit(&xs).is_err() && joint.graph.admit(&xs).is_err());
                    excluded += 1;
                    continue;
                }
                let expected = local.graph.execute(xs.clone(), false).unwrap();
                for optimize in [false, true] {
                    let actual = joint.graph.execute(xs.clone(), optimize).unwrap();
                    for ((name, i), (field, j)) in
                        local.graph.outputs.iter().zip(&joint.graph.outputs)
                    {
                        assert_eq!(name, field);
                        assert_eq!(expected[*i], actual[*j]);
                    }
                }
                admitted += 1;
            }
        }
    }
    println!("{targets} records, {changed} projected, {admitted} admitted, {excluded} excluded");
}

#[test]
fn joint_rank_storage() {
    let header = contract!("../../../examples/specs/top-three-seven.tes");
    let baseline = Library::default().local(header).unwrap();
    let selected = synthesize(header).unwrap();
    let xs = (0..16384)
        .flat_map(|key| std::iter::repeat_n(key, 1 + (key as usize * 37) % 11))
        .collect::<Vec<i64>>();
    let mut sizes = vec![];
    let mut outputs = vec![];
    for g in [&baseline.graph, &selected.graph] {
        let values = g.execute(xs.clone(), true).unwrap();
        let rank = g
            .nodes
            .iter()
            .position(|n| matches!(n.op, crate::Op::KeysByCount { .. }))
            .unwrap()
            + 1;
        sizes.push(values[rank].len().unwrap());
        outputs.push(
            g.outputs
                .iter()
                .map(|(_, id)| values[*id].clone())
                .collect::<Vec<_>>(),
        );
    }
    assert_eq!(outputs[0], outputs[1]);
    assert_eq!(sizes, [16384, 7]);
    println!(
        "{} inputs, stored rank lengths (local, joint): {sizes:?}",
        xs.len()
    );
}

#[test]
fn record_sweep() {
    let mut admitted = 0;
    let mut excluded = 0;
    let mut candidates = [0; 2];
    for (a, b) in [
        (1, 1),
        (2, 3),
        (3, 2),
        (3, 3),
        (4, 4),
        (7, 3),
        (16, 17),
        (17, 16),
    ] {
        for same in [false, true] {
            let mut header = contract!("../../../examples/specs/frequency-summary.tes")
                .replace("≥ 3", &format!("≥ {}", a.max(b)))
                .replace("popular length = 3", &format!("popular length = {a}"))
                .replace("rare length = 3", &format!("rare length = {b}"));
            if same {
                header = header
                    .replace("least-", "most-")
                    .replace("nondecreasing", "nonincreasing");
            }
            let s = synthesize(&header).unwrap();
            let control = Library::default().enumerate(&header).unwrap();
            assert_eq!(s.source, control.source);
            candidates[0] += s.candidates;
            candidates[1] += control.candidates;
            assert_eq!(s.graph.contract_sites().len(), 3);
            let spec = record_header(&header).unwrap().unwrap();
            let separate = spec
                .outputs
                .iter()
                .map(|(name, _)| {
                    synthesize(&field_header(&spec, name).unwrap())
                        .unwrap()
                        .graph
                })
                .collect::<Vec<_>>();
            let extra = (0..32).map(|seed| {
                (0..64)
                    .map(|i| ((i * i + seed * i + seed) % 43) as i64 - 21)
                    .collect::<Vec<_>>()
            });
            for xs in crate::check::inputs(&[i64::MIN, 0, 1, i64::MAX], 5).chain(extra) {
                let mut keys = xs.clone();
                keys.sort_unstable();
                keys.dedup();
                if keys.len() < a.max(b) {
                    assert!(s.graph.admit(&xs).is_err());
                    assert!(separate.iter().all(|g| g.admit(&xs).is_err()));
                    excluded += 1;
                    continue;
                }
                let expected = separate
                    .iter()
                    .map(|g| g.execute(xs.clone(), false).unwrap().pop().unwrap())
                    .collect::<Vec<_>>();
                for optimized in [false, true] {
                    let values = s.graph.execute(xs.clone(), optimized).unwrap();
                    for ((_, i), y) in s.graph.outputs.iter().zip(&expected) {
                        assert_eq!(&values[*i], y, "{xs:?}");
                    }
                }
                admitted += 1;
            }
        }
    }
    println!("records: {admitted} admitted, {excluded} excluded, guided/control {candidates:?}");
}

#[test]
fn frequency_sweep() {
    let mut admitted = 0;
    let mut excluded = 0;
    let mut pairs = 0;
    let mut paths = [0; 2];
    for k in [1, 2, 3, 4, 7, 16, 17] {
        for desc in [true, false] {
            let mut header = contract!("../../../examples/specs/frequent-three.tes")
                .replace('3', &k.to_string());
            if !desc {
                header = header
                    .replace("most-", "least-")
                    .replace("nonincreasing", "nondecreasing");
            }
            let s = synthesize(&header).unwrap();
            let control = Library::default().enumerate(&header).unwrap();
            assert_eq!(s.source, control.source);
            paths[0] += s.candidates;
            paths[1] += control.candidates;
            let spec = interface(&header).unwrap();
            let extra = (0..32).map(|seed| {
                (0..64)
                    .map(|i| ((i * i + seed * i + seed) % 43) as i64 - 21)
                    .collect::<Vec<_>>()
            });
            for xs in crate::check::inputs(&[i64::MIN, 0, 1, i64::MAX], 5).chain(extra) {
                // Independent oracle: sort distinct keys by a total tuple,
                // rescanning the original input for each count and position.
                let mut keys = xs.clone();
                keys.sort_unstable();
                keys.dedup();
                if keys.len() < k {
                    assert!(s.graph.admit(&xs).is_err());
                    excluded += 1;
                    continue;
                }
                keys.sort_unstable_by_key(|v| {
                    let count = xs.iter().filter(|x| *x == v).count();
                    (
                        if desc { xs.len() - count } else { count },
                        xs.iter().position(|x| x == v).unwrap(),
                    )
                });
                replay(&s.graph, &xs, &keys[..k]);
                admitted += 1;
                if xs.len() <= 4 {
                    let input = Value::Vector(xs.clone());
                    for ys in crate::check::inputs(&keys, k as u32).filter(|y| y.len() == k) {
                        let expected = ys == keys[..k];
                        let output = Value::Vector(ys);
                        assert_eq!(
                            spec.contracts
                                .iter()
                                .filter(|c| c.output.is_some())
                                .all(|c| c.accepts(&input, &output)),
                            expected
                        );
                        pairs += 1;
                    }
                }
            }
        }
    }
    println!(
        "frequency: {admitted} admitted, {excluded} excluded, {pairs} candidate outputs, guided/control {paths:?}"
    );
}

#[test]
fn positive_selection_sweep() {
    let mut admitted = 0;
    let mut excluded = 0;
    for k in [1, 2, 3, 7, 13, 17] {
        for kind in ["smallest", "largest"] {
            for order in ["nondecreasing", "nonincreasing"] {
                let header = format!(
                    "requires input positive-count ≥ {k}\nensures result length = {k}\nensures result {kind}-of positive-input\nensures result {order}"
                );
                let s = synthesize(&header).unwrap();
                if k > 1 {
                    assert_eq!(s.graph.contract_sites().len(), 1, "{}", s.source);
                }
                let extra = (0..32).map(|seed| {
                    (0..4 * k + 8)
                        .map(|i| [0, -1, 2, 2, 1, i64::MIN, i64::MAX, 3][(i + seed) % 8])
                        .collect::<Vec<_>>()
                });
                for xs in crate::check::failure_inputs().chain(extra) {
                    let mut values = xs.iter().copied().filter(|&v| v > 0).collect::<Vec<_>>();
                    if values.len() < k {
                        assert!(s.graph.admit(&xs).is_err());
                        excluded += 1;
                        continue;
                    }
                    values.sort_unstable();
                    if kind == "largest" {
                        values.reverse();
                    }
                    values.truncate(k);
                    values.sort_unstable();
                    if order == "nonincreasing" {
                        values.reverse();
                    }
                    replay(&s.graph, &xs, &values);
                    admitted += 1;
                }
            }
        }
    }
    println!("positive selection: {admitted} admitted, {excluded} excluded");
}

#[test]
fn unseen_quotas() {
    let corpus = selection_corpus();
    let fixed = program::discover(&corpus, false)
        .unwrap()
        .library()
        .unwrap();
    let d = learn(&corpus).unwrap();
    assert_eq!((d.before, d.after, d.helpers.len()), (224, 173, 2));
    for h in &d.helpers {
        assert_eq!(h.quotas, [2, 3, 4, 5]);
    }
    let lib = d.library().unwrap();
    let mut candidates = [0; 2];
    let (mut admitted, mut excluded) = (0, 0);
    for k in [7, 13, 16, 17, 64] {
        for kind in ["smallest", "largest"] {
            for order in ["nondecreasing", "nonincreasing"] {
                let goal = format!(
                    "requires input length ≥ {k}\nensures result length = {k}\nensures result {kind}-of input\nensures result {order}"
                );
                let baseline = fixed.synthesize(&goal).unwrap();
                let s = lib.synthesize(&goal).unwrap();
                assert_eq!(baseline.source, fixed.enumerate(&goal).unwrap().source);
                assert_eq!(s.source, lib.enumerate(&goal).unwrap().source);
                assert!(baseline.helpers.is_empty());
                assert_eq!(s.helpers.len(), 1, "{}", s.source);
                let helper = &s.helpers[0];
                assert!(
                    s.source
                        .contains(&format!("ensures {helper}.result {kind}-of input"))
                );
                assert!(
                    s.source
                        .contains(&format!("requires {helper}.input length ≥ {k}"))
                );
                assert!(s.source.contains(&format!("→ take({k})\n")));
                candidates[0] += baseline.candidates;
                candidates[1] += s.candidates;
                let graphs = [baseline.graph, crate::parse(&s.source).unwrap()];
                for n in [k - 1, k, k + 1, k + 17] {
                    for seed in 0..64 {
                        let mut code = (seed + 1) as u64;
                        let xs = (0..n)
                            .map(|_| {
                                code = code.wrapping_mul(6364136223846793005).wrapping_add(1);
                                [i64::MIN, -2, -1, 0, 1, 2, 2, i64::MAX][(code >> 61) as usize]
                            })
                            .collect::<Vec<_>>();
                        if n < k {
                            for g in &graphs {
                                assert!(g.admit(&xs).is_err());
                            }
                            excluded += 1;
                            continue;
                        }
                        let mut sorted = xs.clone();
                        sorted.sort_unstable();
                        let mut expected = if kind == "smallest" {
                            sorted[..k].to_vec()
                        } else {
                            sorted[n - k..].to_vec()
                        };
                        if order == "nonincreasing" {
                            expected.reverse();
                        }
                        for g in &graphs {
                            replay(g, &xs, &expected);
                        }
                        admitted += 1;
                    }
                }
            }
        }
    }
    assert_eq!((admitted, excluded), (3840, 1280));
    println!(
        "unseen quotas: fixed vs parameterized candidates {candidates:?}, {admitted} admitted, {excluded} excluded"
    );
}

#[test]
fn learned_selection_sweep() {
    let corpus = selection_corpus();
    let mut targets = vec![];
    for k in [2, 3, 4, 5] {
        for (kind, order) in [("smallest", "nonincreasing"), ("largest", "nondecreasing")] {
            targets.push((k,kind,format!("requires input length ≥ {k}\nensures result length = {k}\nensures result {kind}-of input\nensures result {order}")));
        }
    }
    let start = std::time::Instant::now();
    let d = program::discover(&corpus, false).unwrap();
    let lib = d.library().unwrap();
    // Greedy selection alone chooses the common descending sort prefix,
    // leaving a cost of 194 instead of the eight quota-specific helpers.
    assert_eq!((d.before, d.after, d.helpers.len()), (224, 180, 8));
    println!(
        "{} helpers, {} → {} units, discovery + loading {:?}",
        d.helpers.len(),
        d.before,
        d.after,
        start.elapsed()
    );
    for h in &d.helpers {
        println!("{} uses: {}", h.uses, h.source.lines().last().unwrap());
    }
    let mut counts = [0; 2];
    let mut admitted = 0;
    let mut excluded = 0;
    for (k, kind, header) in targets {
        let direct = synthesize(&header).unwrap();
        let composed = lib.synthesize(&header).unwrap();
        assert!(!composed.helpers.is_empty(), "{}", composed.source);
        counts[0] += direct.candidates;
        counts[1] += composed.candidates;
        let graphs = [direct.graph, crate::parse(&composed.source).unwrap()];
        for xs in crate::check::failure_inputs() {
            if xs.len() < k {
                for g in &graphs {
                    assert!(g.admit(&xs).is_err());
                }
                excluded += 1;
                continue;
            }
            let mut expected = xs.clone();
            expected.sort_unstable();
            if kind == "largest" {
                expected.reverse();
            }
            expected.truncate(k);
            expected.reverse();
            for g in &graphs {
                replay(g, &xs, &expected);
            }
            admitted += 1;
        }
    }
    assert_eq!((admitted, excluded), (8712, 3728));
    println!("direct vs learned candidates {counts:?}, {admitted} admitted, {excluded} excluded");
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
