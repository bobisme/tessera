use tessera::parse;

const TARGET: &str = include_str!("../examples/smallest-three.spec");
const FIRST: &str = include_str!("../examples/first-three.spec");
const SORT: &str = include_str!("../examples/sort.tes");

#[test]
fn compose_and_reimport() {
    let mut lib = tessera::Library::default();
    lib.add("first", FIRST).unwrap();
    lib.add("ordered", SORT).unwrap();
    lib.add("restricted", include_str!("../examples/contract.tes"))
        .unwrap();
    let s = lib.synthesize(TARGET).unwrap();
    assert_eq!(s.helpers, ["first", "ordered"]);
    assert!(
        s.source.ends_with("f(xs) ← xs → ordered → first"),
        "{}",
        s.source
    );
    assert!(!s.source.contains("restricted"));
    assert!(s.source.contains("requires first.input nondecreasing"));
    assert!(parse(&s.source.replace("ordered → first", "first")).is_err());
    assert!(s.graph.plan(false).contains("StableTop.smallest_correct"));
    let mut next = tessera::Library::default();
    next.add("three", &s.source).unwrap();
    let t = next
        .synthesize(&TARGET.replace("nondecreasing", "nonincreasing"))
        .unwrap();
    assert!(t.source.ends_with("xs → three → reverse"));
}

#[test]
fn invalid_components_are_rejected() {
    let mut lib = tessera::Library::default();
    for name in ["f", "sort", "take", "a b", "1bad", "xs", "keysByCount"] {
        assert!(lib.add(name, SORT).is_err());
    }
    for bad in [
        "f(x) ← x",
        "ensures result positive\nf(x) ← x",
        "ensures result length = 3\nf(x) ← x → take 3",
        include_str!("../examples/smallest-pair.spec"),
    ] {
        assert!(lib.add("bad", bad).is_err());
    }
    lib.add("a", SORT).unwrap();
    assert!(lib.add("a", SORT).is_err());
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
