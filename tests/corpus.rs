#[test]
fn trial() {
    let (mut promises, mut requirements, mut complete) = (0, 0, 0);
    let mut checked = 0;
    let (mut safe, mut conditional, mut witnesses, mut properties) = (0, 0, 0, 0);
    for row in include_str!("../corpus/tasks.tsv").lines().skip(1) {
        let fields: Vec<_> = row.split('\t').collect();
        let (stage, glyph) = match fields[0] {
            "counts" => ("frequencies", "⊕⧻"),
            "popular" => ("frequencies → keysByCount(desc)", "⍖ ⊕⧻"),
            "rare" => ("frequencies → keysByCount(asc)", "⍏ ⊕⧻"),
            "top_pair" => ("frequencies → keysByCount(desc) → take 2", "↑2 ⍖ ⊕⧻"),
            "day1" => ("", ""),
            "prefix" => ("take 2", "↑2"),
            "product" => ("product", "∏"),
            "prefix_product" => ("take 2 → product", "∏ ↑2"),
            "sum" => ("sum", ""),
            "length" => ("length", ""),
            "mean" => ("mean ← sum ÷ length", ""),
            "variance" => (
                "mean ← sum ÷ length\nvariance(xs) ← mean((map(toF64, xs) - mean(xs))²)",
                "",
            ),
            "stats" => (include_str!("../examples/stats.tes"), ""),
            "center" => ("mean ← sum ÷ length\ncenter(xs) ← map(toF64, xs) - mean(xs)", ""),
            "squares" => ("f(xs) ← xs²", ""),
            "energy" => ("f(xs) ← xs² → sum", ""),
            "double" => ("f(xs) ← xs + xs", ""),
            "add_prefix" => ("f(xs) ← xs + (xs → take 2)", ""),
            "positive" => ("positive", ""),
            "positive_sum" => ("positive → sum", ""),
            "reverse" => ("reverse", ""),
            "ascending" => ("sort", ""),
            "smallest_pair" => ("sort → take 2", ""),
            "dot_reverse" => ("f(xs) ← xs × reverse(xs) → sum", ""),
            other => panic!("missing program: {other}"),
        };
        let program = if stage.is_empty() {
            include_str!("../examples/day1.tes").to_owned()
        } else if stage.contains('←') {
            stage.to_owned()
        } else {
            format!("f(xs) ← xs → {stage}")
        };
        let graph = tessera::parse(&program).unwrap();
        let s = graph.suggest().unwrap();
        promises += usize::from(!s.promises.is_empty());
        requirements += usize::from(!s.requirements.is_empty());
        complete += usize::from(s.remaining.is_empty());
        let analysis = graph.analyze();
        properties += usize::from(!analysis.guarantees.is_empty());
        let witness = graph.find_failure().is_err();
        witnesses += usize::from(witness);
        match analysis.safety {
            tessera::Safety::Safe => {
                safe += 1;
                assert!(!witness, "{program}");
            }
            tessera::Safety::Conditional => conditional += 1,
            tessera::Safety::Impossible => panic!("known valid input for {program}"),
        }
        let compact = if stage.is_empty() {
            Some(tessera::parse(include_str!("../examples/day1-glyph.tes")).unwrap())
        } else if glyph.is_empty() {
            None
        } else {
            Some(tessera::parse(&format!("f ← {glyph}")).unwrap())
        };
        for pair in fields[1..5].as_chunks::<2>().0 {
            let input: Vec<i64> = pair[0]
                .split_whitespace()
                .map(|x| x.parse().unwrap())
                .collect();
            let result = graph.run(input.clone(), false);
            if let Some(other) = &compact {
                assert_eq!(result, other.run(input, false), "{row}");
            }
            let expected = pair[1];
            if expected == "!short" {
                assert!(result.unwrap_err().contains("requires length"), "{row}");
            } else if expected == "!empty" {
                assert!(result.unwrap_err().contains("division by zero"), "{row}");
            } else if expected == "!shape" {
                assert!(
                    result.unwrap_err().contains("incompatible lengths 3 and 2"),
                    "{row}"
                );
            } else if matches!(fields[0], "day1" | "stats") {
                let (a, b) = expected[1..expected.len() - 1].split_once(", ").unwrap();
                let (left, right) = if fields[0] == "day1" {
                    ("most", "least")
                } else {
                    ("mean", "variance")
                };
                assert_eq!(result.unwrap(), format!("⟨{left}: {a}, {right}: {b}⟩"));
            } else if fields[0] == "center" {
                let numbers = expected[1..expected.len() - 1]
                    .split(", ")
                    .map(|x| x.parse::<f64>().unwrap())
                    .collect::<Vec<_>>();
                assert_eq!(result.unwrap(), format!("⟨result: {numbers:?}⟩"));
            } else {
                assert_eq!(result.unwrap(), format!("⟨result: {expected}⟩"), "{row}");
            }
            checked += 1;
        }
    }
    assert_eq!(checked, 48);
    println!(
        "Synthesis: {promises} programs with promises, {requirements} with requirements, {complete} with no remaining guards"
    );
    println!(
        "Corpus: {safe} safe, {conditional} conditional, {witnesses} with a failure witness, {properties} with output facts"
    );
}

#[test]
fn deliberate_edits() {
    let source = include_str!("../examples/day1.tes");
    let sample: Vec<i64> = include_str!("../examples/day1.txt")
        .split_whitespace()
        .map(|s| s.parse().unwrap())
        .collect();
    for (edit, clue) in [
        (
            source.replace("least: counts", "least: count"),
            "line 4: unknown binding count",
        ),
        (
            source.replace("keysByCount(desc) → ", ""),
            "line 3: Take(3) expects Vector, got Counts",
        ),
        (
            source.replacen("take 3", "take 7", 1),
            "line 3: take 7 requires length ≥ 7, got 6",
        ),
    ] {
        let err = tessera::parse(&edit)
            .and_then(|g| g.run(sample.clone(), false))
            .unwrap_err();
        println!("{err}");
        assert!(err.contains(clue));
    }
    let wrong = tessera::parse(&source.replace("desc", "asc")).unwrap();
    let right = tessera::parse(source).unwrap();
    let ties = vec![2, 3, 5, 7];
    assert_eq!(wrong.run(ties.clone(), false), right.run(ties, false));
    let trace = wrong.run(sample.clone(), true).unwrap();
    println!("{trace}");
    assert_ne!(wrong.run(sample.clone(), false), right.run(sample, false));
    assert!(trace.contains("%2 = KeysByCount { descending: false }"));
}
