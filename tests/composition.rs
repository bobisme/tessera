use tessera::parse;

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
