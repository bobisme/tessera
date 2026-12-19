use tessera::parse;

#[test]
fn header_is_additive_and_read_only() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("example.tes");
    for (source, expected) in [
        (
            include_str!("../examples/stats.tes"),
            "ensures variance nonnegative\n",
        ),
        (include_str!("../examples/contract.tes"), ""),
        (
            "ensures result nondecreasing\nf(x) ← x → sort → take 3",
            "ensures result length = 3\n",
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
            "ensures frequent distinct",
            "ensures smallest length = 3",
            "ensures smallest nondecreasing",
            "ensures latest length = 3",
            "ensures gains length = 3",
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
    assert_eq!(again.declared.len(), 9);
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
        "f(x) ← x → take 1 → take 2",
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
    assert!(stats.remaining.iter().any(|s| s.contains("i64")));
    assert!(
        !stats
            .remaining
            .iter()
            .any(|s| s.contains("division by length"))
    );
    let empty = parse("f(x) ← x → take 0").unwrap().suggest().unwrap();
    assert_eq!(empty.promises, ["ensures result length = 0"]);
    let shape = parse("f(x) ← x + (x → take 2)").unwrap().suggest().unwrap();
    assert_eq!(shape.requirements, ["requires input length = 2"]);
    let one = parse("f(x) ← x → frequencies → keysByCount(desc) → take 1")
        .unwrap()
        .suggest()
        .unwrap();
    assert_eq!(one.requirements, ["requires input nonempty"]);
    assert!(one.remaining.is_empty());
}
