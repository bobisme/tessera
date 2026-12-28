use tessera::language::Language;
use tessera::parse;

#[test]
fn length_relation_is_checked_on_actual_values() {
    let clause = "ensures result length = input";
    for body in ["x / length(x)", "x + x"] {
        let source = format!("f(x) ← {body}");
        assert!(
            parse(&source)
                .unwrap()
                .suggest()
                .unwrap()
                .promises
                .iter()
                .any(|s| s == clause)
        );
        let g = parse(&format!("{clause}\n{source}")).unwrap();
        assert_eq!(g.analyze().unresolved, 0);
        for xs in [vec![], vec![0, 1, 2]] {
            assert!(g.run(xs, false).is_ok());
        }
    }
    let filter = parse(&format!("{clause}\nf(x) ← positive(x)")).unwrap();
    assert!(filter.analyze().to_string().contains("refuted:"));
    assert!(filter.run(vec![1, 0], true).unwrap_err().contains(clause));
    assert!(parse(&format!("{clause}\nf ← sum")).is_err());
    assert!(parse("requires input length = input\nf ← sum").is_err());
}

#[test]
fn header_is_additive_and_read_only() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("example.tes");
    for (source, expected) in [
        (
            include_str!("../examples/stats.tes"),
            "ensures variance nonnegative\n",
        ),
        (include_str!("../examples/sort.tes"), ""),
        (
            "ensures result nondecreasing\nf(x) ← x → sort → take 3",
            "ensures result length = 3\nensures result smallest-of input\n",
        ),
    ] {
        std::fs::write(&file, source).unwrap();
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_tessera"))
            .arg("suggest")
            .arg(&file)
            .arg("--header")
            .env("TESSERA_LEAN", "/missing")
            .output()
            .unwrap();
        assert!(out.status.success());
        assert_eq!(String::from_utf8(out.stdout).unwrap(), expected);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), source);
        let linked;
        let source = if tessera::modules::has_interface(source, Language::Today) {
            linked = tessera::modules::Project::load(&file)
                .unwrap()
                .link()
                .unwrap();
            linked.source.as_str()
        } else {
            source
        };
        assert_eq!(
            parse(&format!("{expected}{source}"))
                .unwrap()
                .analyze()
                .unresolved,
            0
        );
    }
}

#[test]
fn separates_existing_promises_and_domain_changes() {
    let source = include_str!("../examples/prefixes.tes");
    let s = parse(source).unwrap().suggest().unwrap();
    assert_eq!(
        s.requirements,
        [
            "requires input distinct-count ≥ 3",
            "requires input positive-count ≥ 3"
        ]
    );
    assert_eq!(
        s.promises,
        [
            "ensures frequent length = 3",
            "ensures frequent most-frequent-of input",
            "ensures frequent frequency-nonincreasing",
            "ensures frequent ties-by-first-occurrence",
            "ensures smallest length = 3",
            "ensures smallest smallest-of input",
            "ensures smallest nondecreasing",
            "ensures latest length = 3",
            "ensures latest submultiset-of input",
            "ensures gains length = 3",
            "ensures gains submultiset-of input",
            "ensures gains positive"
        ]
    );
    assert!(s.remaining.is_empty());
    let header = s.promises.join("\n");
    let locked = parse(&format!("{header}\n{source}")).unwrap();
    assert_eq!(locked.analyze().unresolved, 0);
    assert!(locked.suggest().unwrap().promises.is_empty());
    let complete = parse(&format!(
        "{}\n{header}\n{source}",
        s.requirements.join("\n")
    ))
    .unwrap();
    let again = complete.suggest().unwrap();
    assert_eq!(again.declared.len(), 14);
    assert!(again.promises.is_empty() && again.requirements.is_empty());
    assert!(
        complete
            .compare(&locked, None)
            .unwrap_err()
            .contains("new input requirement")
    );
}

#[test]
fn reports_limits_and_refuses_broken_contracts() {
    for source in [
        "f(x) ← x → take(1) → take(2)",
        "ensures result positive\nf(x) ← x",
    ] {
        assert!(parse(source).unwrap().suggest().is_err());
    }
    let stats = parse(include_str!("../examples/stats.tes"))
        .unwrap()
        .suggest()
        .unwrap();
    assert_eq!(stats.requirements, ["requires input nonempty"]);
    assert_eq!(stats.promises, ["ensures variance nonnegative"]);
    assert!(
        stats
            .remaining
            .iter()
            .any(|s| s.contains("64 bits in an executable"))
    );
    assert!(
        !stats
            .remaining
            .iter()
            .any(|s| s.contains("division by length"))
    );
    let empty = parse("f(x) ← x → take(0)").unwrap().suggest().unwrap();
    assert_eq!(empty.promises, ["ensures result length = 0"]);
    let shape = parse("f(x) ← x + (x → take(2))").unwrap().suggest().unwrap();
    assert_eq!(shape.requirements, ["requires input length = 2"]);
    let one = parse("f(x) ← x → frequencies → keysByCount(desc) → take(1)")
        .unwrap()
        .suggest()
        .unwrap();
    assert_eq!(one.requirements, ["requires input nonempty"]);
    assert!(one.remaining.is_empty());
}
