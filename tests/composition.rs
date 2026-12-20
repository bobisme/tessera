use tessera::parse;
include!("support/contract.rs");

include!("support/program.rs");

#[test]
fn cli_emits_portable_source() {
    for extra in [
        None,
        Some("ordered=examples/sort.tes"),
        Some("bad=examples/specs/smallest-pair.tes"),
    ] {
        let mut cmd = std::process::Command::new(env!("CARGO_BIN_EXE_tessera"));
        cmd.args([
            "synth",
            "examples/specs/smallest-three.tes",
            "--source",
            "--no-lean",
            "--use",
            "ordered=examples/sort.tes",
            "--use",
            "first=examples/helpers/first.tes",
        ]);
        if let Some(arg) = extra {
            cmd.args(["--use", arg]);
        }
        let out = cmd.output().unwrap();
        if extra.is_some() {
            assert!(!out.status.success() && out.stdout.is_empty());
        } else {
            assert!(out.status.success());
            let source = String::from_utf8(out.stdout).unwrap();
            assert!(source.ends_with("f(xs) ← xs → ordered → first\n"));
            assert_eq!(
                parse(&source)
                    .unwrap()
                    .run(vec![8, 3, 2, 3], false)
                    .unwrap(),
                "⟨result: [2, 3, 3]⟩"
            );
        }
    }
}

#[test]
#[ignore = "requires Lean 4.36.0"]
fn helper_boundaries_preserve_proof_reuse() {
    let fixture = example("sort.tes");
    let fixture = fixture.as_str();
    let fixture_first = contract!("../examples/specs/first-three.tes");
    let fixture_target = contract!("../examples/specs/smallest-three.tes");
    let dir = tempfile::tempdir().unwrap();
    let mut cmd = std::process::Command::new(env!("CARGO_BIN_EXE_tessera"));
    cmd.args(["check", "--fresh", "--explain-reuse"]);
    for k in [2, 3, 16] {
        let mut lib = tessera::Library::default();
        let target = fixture_target.replace('3', &k.to_string());
        for stage in 0..3 {
            match stage {
                1 => lib.add("ordered", fixture).unwrap(),
                2 => lib
                    .add("first", &fixture_first.replace('3', &k.to_string()))
                    .unwrap(),
                _ => {}
            }
            let s = lib.synthesize(&target).unwrap();
            assert_eq!(s.helpers.len(), stage);
            let path = dir.path().join(format!("k{k}-{stage}.tes"));
            std::fs::write(&path, s.source).unwrap();
            cmd.arg(path);
        }
    }
    let out = cmd.output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success(), "{text}");
    assert_eq!(text.matches(" / StableTop.smallest_correct,").count(), 9);
    assert_eq!(text.matches("list model only; 1 reused").count(), 6);
}

#[test]
fn compose_and_reimport() {
    let fixture = example("sort.tes");
    let fixture = fixture.as_str();
    let fixture_first = contract!("../examples/specs/first-three.tes");
    let fixture_target = contract!("../examples/specs/smallest-three.tes");
    let mut lib = tessera::Library::default();
    lib.add("first", fixture_first).unwrap();
    lib.add("ordered", fixture).unwrap();
    lib.add("restricted", &example("contract.tes")).unwrap();
    let s = lib.synthesize(fixture_target).unwrap();
    assert_eq!(s.helpers, ["first", "ordered"]);
    assert!(
        s.source.ends_with("f(xs) ← xs → ordered → first"),
        "{}",
        s.source
    );
    assert!(!s.source.contains("restricted"));
    assert!(s.source.contains("requires first.input nondecreasing"));
    let swapped = s.source.replace("ordered → first", "first → ordered");
    assert!(parse(&swapped).err().unwrap().contains("nondecreasing"));
    assert!(s.graph.plan(false).contains("StableTop.smallest_correct"));
    let mut next = tessera::Library::default();
    next.add("three", &s.source).unwrap();
    let t = next
        .synthesize(&fixture_target.replace("nondecreasing", "nonincreasing"))
        .unwrap();
    assert!(t.source.ends_with("xs → three → reverse"));
}

#[test]
fn count_requirements_follow_permutations_but_not_arbitrary_prefixes() {
    for predicate in ["positive-count ≥ 2", "distinct-count ≥ 2"] {
        let source = format!(
            "requires input {predicate}
requires guarded.input {predicate}
ensures guarded.result length = 2
guarded(x) ← x → take 2
f(x) ← x → sort → guarded"
        );
        parse(&source).unwrap();
        let truncated = source.replace("sort → guarded", "sort → take 2 → guarded");
        assert!(parse(&truncated).err().unwrap().contains(predicate));
    }
}

#[test]
fn invalid_components_are_rejected() {
    let fixture = example("sort.tes");
    let fixture = fixture.as_str();
    let mut lib = tessera::Library::default();
    for name in ["f", "sort", "take", "a b", "1bad", "xs", "keysByCount"] {
        assert!(lib.add(name, fixture).is_err());
    }
    for bad in [
        "f(x) ← x",
        "ensures result positive\nf(x) ← x",
        "ensures result length = 3\nf(x) ← x → take 3",
        contract!("../examples/specs/smallest-pair.tes"),
    ] {
        assert!(lib.add("bad", bad).is_err());
    }
    lib.add("a", fixture).unwrap();
    assert!(lib.add("a", fixture).is_err());
}

const SCOPED: &str = "requires input length ≥ 3
ensures result largest-of input
requires first.input length ≥ 3
ensures first.result length = 3
first(xs) ← xs → take 3
f(xs) ← xs → sort → reverse → first";

#[test]
fn obligations_checked_at_the_call_boundary() {
    let g = parse(SCOPED).unwrap();
    assert_eq!(g.analyze().unresolved, 0);
    assert_eq!(
        g.run(vec![1, 4, 5, 2], false).unwrap(),
        "⟨result: [5, 4, 2]⟩"
    );
    assert!(g.requirements().contains("helper first"));
    assert!(g.plan(false).contains("StableTop.reverse_correct"));
    for (source, reason) in [
        (
            SCOPED.replace("requires input length ≥ 3", ""),
            "cannot establish",
        ),
        (
            SCOPED.replace("reverse → first", "positive → first"),
            "cannot establish",
        ),
        (
            SCOPED.replace("first.result length = 3", "first.result length = 2"),
            "cannot establish",
        ),
        (
            SCOPED.replace("first.input length ≥ 3", "first.input length ≥ 2"),
            "unresolved condition",
        ),
        (SCOPED.replace("first.", "missing."), "no call"),
    ] {
        let e = parse(&source).err().unwrap();
        assert!(e.contains(reason), "{source}: {e}");
    }
    let edited = parse(&SCOPED.replace("ensures first.result length = 3", "")).unwrap();
    assert!(
        edited
            .compare(&g, None)
            .unwrap_err()
            .contains("review required")
    );
}

#[test]
fn all_calls_must_satisfy_the_helpers_own_domain() {
    let source = "requires input length ≥ 2
requires pair.input length ≥ 2
ensures pair.result length = 2
pair(x) ← x → take 2
f(x) ← ⟨a:pair(x) ∥ b:pair(reverse(x))⟩";
    assert!(parse(source).is_ok());
    assert!(parse(&source.replace("reverse(x)", "positive(x)")).is_err());
    assert!(parse(&source.replace("x → take 2", "x → take 3 → take 2")).is_err());
}
