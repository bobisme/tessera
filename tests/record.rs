use tessera::{Library, Specification, parse, specification, synthesize};

const SUMMARY: &str = include_str!("../examples/frequency-summary.spec");

#[test]
#[ignore = "requires Lean 4.36.0"]
fn check_shared_proofs() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("summary.tes");
    let s = synthesize(SUMMARY).unwrap();
    std::fs::write(&path, s.source).unwrap();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_tessera"))
        .args(["check", "--fresh", "--explain-reuse"])
        .arg(path)
        .output()
        .unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success(), "{text}");
    for label in [
        "entry.popular (k=3)",
        "entry.rare (k=3)",
        "StableTop.Flow.sharedRanks",
        "5 checked",
    ] {
        assert!(text.contains(label), "{text}");
    }
}

#[test]
fn share_the_count_table() {
    let s = synthesize(SUMMARY).unwrap();
    assert_eq!(
        s.source,
        Library::default().enumerate(SUMMARY).unwrap().source
    );
    assert_eq!(s.source.matches("→ frequencies").count(), 1);
    assert_eq!((s.search.stages, s.search.shared), (5, 1));
    assert_eq!(s.graph.obligations().len(), 2);
    for src in [SUMMARY, &s.source] {
        assert!(matches!(
            specification(src).unwrap(),
            Specification::Complete(_)
        ));
    }
    let xs = vec![5, -1, 0, 3, 5, -2, 3, 7];
    let trace = s.graph.run_output(xs.clone(), true).unwrap();
    assert_eq!(
        trace
            .trace
            .iter()
            .filter(|r| r.ty.starts_with("OrderedCounts"))
            .count(),
        1
    );
    assert_eq!(
        s.graph.run(xs, false).unwrap(),
        "⟨popular: [5, 3, -1], rare: [-1, 0, -2]⟩"
    );
}

#[test]
fn identical_and_diverging_paths() {
    let same = SUMMARY
        .replace("least-", "most-")
        .replace("nondecreasing", "nonincreasing");
    let alias = synthesize(&same).unwrap();
    assert_eq!((alias.search.stages, alias.search.shared), (3, 3));
    assert!(Library::default().add("pair", &same).is_err());
    let split = synthesize(&same.replace("rare length = 3", "rare length = 2")).unwrap();
    assert_eq!((split.search.stages, split.search.shared), (4, 2));
    assert_eq!(split.graph.obligations().len(), 1);
    assert_eq!(split.graph.rank_cost().bounded_entries, 3);
    assert_eq!(
        split.graph.run(vec![9, 3, 1, 9, 5], false).unwrap(),
        "⟨popular: [9, 3, 1], rare: [9, 3]⟩"
    );
    let mixed =
        format!("{SUMMARY}ensures sorted permutation-of input\nensures sorted nondecreasing");
    let s = synthesize(&mixed).unwrap();
    assert_eq!(s.search.stages, 6);
    assert_eq!(
        s.graph.run(vec![4, 2, 4, 1], false).unwrap(),
        "⟨popular: [4, 2, 1], rare: [2, 1, 4], sorted: [1, 2, 4, 4]⟩"
    );
}

#[test]
fn every_field_must_be_complete() {
    for bad in [
        SUMMARY.replace("ensures rare ties-by-first-occurrence", ""),
        SUMMARY.replace("rare length = 3", "rare length = 4"),
        SUMMARY.replace("rare ", "rare.bad "),
    ] {
        assert!(specification(&bad).is_err());
        assert!(synthesize(&bad).is_err());
    }
    let s = synthesize(SUMMARY).unwrap();
    let weak = parse(
        &s.source
            .replace("ensures rare ties-by-first-occurrence", ""),
    )
    .unwrap();
    assert!(weak.compare(&s.graph, None).is_err());
    assert!(s.graph.run(vec![1, 1, 2], false).is_err());
}

#[test]
fn cli_source_is_atomic_and_portable() {
    let run = |args: &[&str]| {
        std::process::Command::new(env!("CARGO_BIN_EXE_tessera"))
            .args(["synth", "examples/frequency-summary.spec", "--source"])
            .args(args)
            .env("TESSERA_LEAN", "/missing/lean")
            .output()
            .unwrap()
    };
    let failed = run(&[]);
    assert!(!failed.status.success() && failed.stdout.is_empty());
    let plain = run(&["--no-lean"]);
    assert!(plain.status.success());
    assert_eq!(
        String::from_utf8(plain.stdout).unwrap().trim_end(),
        synthesize(SUMMARY).unwrap().source
    );
}
