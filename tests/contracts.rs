use tessera::parse;

include!("support/program.rs");

#[test]
fn input_counts_follow_permutations_only() {
    let clauses = "requires input distinct-count ≥ 3\nrequires input positive-count >= 3";
    let g = parse(&format!(
        "{clauses}\n{}",
        include_str!("../examples/prefixes.tes")
    ))
    .unwrap();
    assert_eq!(g.analyze().safety, tessera::Safety::Safe);
    assert!(g.run(vec![1, 1, 2, 0], false).is_ok());
    assert!(
        g.run(vec![1, 1, 2], false)
            .unwrap_err()
            .contains("distinct-count")
    );
    assert!(
        g.run(vec![-1, 1, 2], false)
            .unwrap_err()
            .contains("positive-count")
    );
    for (body, safe) in [
        ("x → reverse → positive", true),
        ("x → sort → frequencies → keysByCount(desc)", true),
        ("x → take 3 → positive", false),
        ("(x - x) → frequencies → keysByCount(desc)", false),
        ("x → positive → frequencies → keysByCount(asc)", false),
    ] {
        let g = parse(&format!("{clauses}\nf(x) ← {body} → take 3")).unwrap();
        assert_eq!(g.analyze().safety == tessera::Safety::Safe, safe, "{body}");
    }
    assert!(parse("ensures result positive-count ≥ 2\nf(x) ← x").is_err());
    assert_eq!(
        parse(&format!("{clauses}\nrequires input length = 2\nf(x) ← x"))
            .unwrap()
            .analyze()
            .safety,
        tessera::Safety::Impossible
    );
}

#[test]
fn inference_and_partiality() {
    let fixture = example("contract.tes");
    let fixture = fixture.as_str();
    use tessera::Safety::*;
    let g = parse(fixture).unwrap();
    assert_eq!(g.analyze().safety, Safe);
    assert_eq!(g.analyze().unresolved, 0);
    let stats = parse(&format!(
        "requires input nonempty\nensures variance nonnegative\n{}",
        include_str!("../examples/stats.tes")
    ))
    .unwrap();
    let report = stats.analyze();
    assert_eq!(report.safety, Conditional);
    assert_eq!(report.unresolved, 0);
    assert!(
        !report
            .guards
            .iter()
            .any(|g| g.contains("division by length"))
    );
    // Ints have no limit in `tessera run`, so nothing else can fail.
    assert!(stats.find_failure().unwrap().contains("No failure"));
    for extra in [
        "requires input length = 2",
        "requires input distinct\nrequires input nondecreasing\nrequires input nonincreasing",
    ] {
        assert_eq!(
            parse(&format!("{extra}\n{fixture}"))
                .unwrap()
                .analyze()
                .safety,
            Impossible
        );
    }
}

#[test]
fn check_fails_closed() {
    let fixture = example("contract.tes");
    let fixture = fixture.as_str();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("contract.tes");
    for (source, success, hints) in [
        (
            fixture.to_string(),
            true,
            ["inferred on return", "no unresolved"],
        ),
        (
            fixture.replace("sort", "reverse"),
            false,
            ["refuted: line 4", "on [1, 1, 2], got [2, 1, 1]"],
        ),
        (
            "ensures result positive\nensures result distinct\nf(x) ← x".into(),
            false,
            ["on [0], got [0]", "on [0, 0], got [0, 0]"],
        ),
        (
            "requires input length ≥ 5\nensures result positive\nf(x) ← x".into(),
            false,
            ["unconfirmed", "0 returns from 0 admitted"],
        ),
        (
            "ensures result positive\nf(x) ← x → take 5".into(),
            false,
            ["unconfirmed", "0 returns from 1555 admitted"],
        ),
        (
            "requires input positive\nensures result positive\nf(x) ← x - (x - x)".into(),
            false,
            ["unconfirmed", "returns from 121 admitted"],
        ),
    ] {
        std::fs::write(&file, &source).unwrap();
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_tessera"))
            .args(["check", "--no-lean"])
            .arg(&file)
            .output()
            .unwrap();
        let stdout = String::from_utf8(output.stdout).unwrap();
        assert_eq!(
            output.status.success(),
            success,
            "{source}: {stdout} {:?}",
            output.stderr
        );
        for hint in hints {
            assert!(stdout.contains(hint), "{stdout}");
        }
    }
}

#[test]
fn runtime_and_inspection() {
    let fixture = example("contract.tes");
    let fixture = fixture.as_str();
    let g = parse(fixture).unwrap();
    let bad = parse(&fixture.replace("sort", "reverse")).unwrap();
    for inspect in [false, true] {
        assert!(
            g.run(vec![4, 1, 2, 2], inspect)
                .unwrap()
                .contains("[1, 2, 2]")
        );
        assert!(
            g.run(vec![0, 1, 2], inspect)
                .unwrap_err()
                .contains("line 2: requires")
        );
        assert!(
            bad.run(vec![1, 2, 3], inspect)
                .unwrap_err()
                .contains("line 4: ensures")
        );
    }
    assert!(g.find_failure().is_ok());
}

#[test]
fn typed_and_reviewed() {
    let fixture = example("contract.tes");
    let fixture = fixture.as_str();
    for clause in [
        "ensures missing positive",
        "ensures result distinct",
        "requires x positive",
        "requires input length = -1",
        "ensures result bogus",
    ] {
        assert!(parse(&format!("{clause}\nf ← sum")).is_err(), "{clause}");
    }
    let g = parse(fixture).unwrap();
    for source in [
        fixture.replace("ensures result positive", ""),
        format!("requires input distinct\n{fixture}"),
    ] {
        assert!(
            parse(&source)
                .unwrap()
                .compare(&g, None)
                .unwrap_err()
                .contains("review required")
        );
    }
}
