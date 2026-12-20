use tessera::{Specification, parse, specification};
include!("support/contract.rs");

#[test]
fn repair_cli_preserves_the_original_verdict_and_source() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("trial.tes");
    let source =
        include_str!("../examples/specs/smallest-pair.tes").replace('?', "input → sort → take 2");
    std::fs::write(&path, &source).unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_tessera"))
        .args(["spec", "--repair"])
        .arg(&path)
        .output()
        .unwrap();
    assert!(!output.status.success());
    let text = String::from_utf8(output.stdout).unwrap();
    for part in [
        "Ambiguous:",
        "keeps A, rejects B",
        "keeps B, rejects A",
        "ensures result smallest-of input",
        "ensures result largest-of input",
        "Program: all promises inferred",
        "Program counterexample:",
        "violates result largest-of input",
    ] {
        assert!(text.contains(part), "{text}");
    }
    assert_eq!(text.matches("Complete:").count(), 2);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), source);
}

#[test]
fn two_different_intentions_survive_the_same_header() {
    let fixture_pair = contract!("../examples/specs/smallest-pair.tes");
    use tessera::{Kept, repair};
    let (verdict, options) = repair(fixture_pair).unwrap();
    assert!(matches!(verdict, Specification::Ambiguous { .. }));
    assert_eq!(options.len(), 2);
    assert_eq!(options[0].keeps, Kept::A);
    assert_eq!(options[1].keeps, Kept::B);
    for (option, kind) in options.iter().zip(["smallest", "largest"]) {
        let clause = format!("ensures result {kind}-of input");
        assert_eq!(option.additions, std::slice::from_ref(&clause));
        assert_eq!(option.inferred_on_return, None);
        let updated = format!("{clause}\n{fixture_pair}");
        let (after, more) = repair(&updated).unwrap();
        assert!(matches!(after, Specification::Complete(_)));
        assert!(more.is_empty());
    }
    let source = format!("{fixture_pair}\nf(x) ← x → sort → take 2");
    let (_, with_body) = repair(&source).unwrap();
    assert_eq!(with_body.len(), 2);
    assert_eq!(with_body[0].inferred_on_return, Some(true));
    assert_eq!(with_body[1].inferred_on_return, Some(false));
}

#[test]
fn repair_preserves_domain_and_checks_every_clause() {
    let fixture_pair = contract!("../examples/specs/smallest-pair.tes");
    use tessera::repair;
    for source in [
        fixture_pair.replace("requires input length ≥ 2", ""),
        format!("{fixture_pair}\nensures result positive"),
        "ensures result length = 999".into(),
        "ensures result nonempty\nensures result length = 0".into(),
    ] {
        assert!(repair(&source).unwrap().1.is_empty(), "{source}");
    }
    let (_, repairs) = repair("ensures result permutation-of input").unwrap();
    assert_eq!(repairs.len(), 2);
    assert!(repairs.iter().all(|r| r.additions.len() == 1));
    let weaker = fixture_pair.replace("ensures result nondecreasing", "");
    let (_, pairs) = repair(&weaker).unwrap();
    assert_eq!(pairs.len(), 4);
    for r in pairs {
        assert_eq!(r.additions.len(), 2);
        for line in &r.additions {
            assert!(line.starts_with("ensures result "));
            assert!(!matches!(
                specification(&format!("{line}\n{weaker}")).unwrap(),
                Specification::Complete(_)
            ));
        }
    }
}

#[test]
fn selection_is_independent_of_order() {
    for (body, kind) in [
        ("sort → take 2", "smallest"),
        ("sort → take 3 → take 2 → reverse", "smallest"),
        ("sort → reverse → take 2 → sort", "largest"),
        ("sort → reverse → take 3 → take 2", "largest"),
    ] {
        let clause = format!("ensures result {kind}-of input");
        let program = format!("f(x) ← x → {body}");
        let g = parse(&program).unwrap();
        assert!(g.suggest().unwrap().promises.contains(&clause), "{body}");
        let locked = parse(&format!("{clause}\n{program}")).unwrap();
        assert_eq!(locked.analyze().unresolved, 0);
        for inspect in [true, false] {
            locked
                .run(vec![i64::MIN, 3, 3, 4, i64::MAX], inspect)
                .unwrap();
        }
    }
    for body in [
        "positive → sort → take 2",
        "sort → take 3 → reverse → take 2",
        "take 2 → sort",
    ] {
        let g = parse(&format!(
            "ensures result smallest-of input\nf(x) ← x → {body}"
        ))
        .unwrap();
        assert!(g.analyze().to_string().contains("refuted:"), "{body}");
    }
}

#[test]
fn selection_needs_size_domain_and_order() {
    let fixture_pair = contract!("../examples/specs/smallest-pair.tes");
    for kind in ["smallest", "largest"] {
        let header = format!("{fixture_pair}ensures result {kind}-of input\n");
        assert!(matches!(
            specification(&header).unwrap(),
            Specification::Complete(_)
        ));
        for missing in [
            "requires input length ≥ 2",
            "ensures result length = 2",
            "ensures result nondecreasing",
        ] {
            assert!(!matches!(
                specification(&header.replace(missing, "")).unwrap(),
                Specification::Complete(_)
            ));
        }
        for extra in ["distinct", "positive", "nonincreasing"] {
            assert!(!matches!(
                specification(&format!("{header}ensures result {extra}")).unwrap(),
                Specification::Complete(_)
            ));
        }
    }
}
