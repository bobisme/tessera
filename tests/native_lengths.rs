//! Arithmetic on arrays whose lengths are equal although no type says how long
//! they are (bn-3hurw), in packaged Cranelift and LLVM builds.
#![cfg(all(
    feature = "native-cranelift",
    target_os = "linux",
    target_arch = "x86_64",
    target_env = "gnu"
))]

#[path = "support/packaged.rs"]
mod packaged;

use packaged::{Packaged, Program, each};

const BOTH: &str = "main(a, b) : Vec Int n × Vec Int n → Bool ←";
/// Every program with two vectors of one length gets these.
const PAIRS: &[&str] = &[
    "[[1,2],[3,4]]",
    "[[],[]]",
    "[[1],[1]]",
    "[[1,2],[3]]",
    "[[9223372036854775807,1],[2,1]]",
];

fn build<'a>(packaged: &Packaged, name: &'a str, source: &str) -> Program<'a> {
    Program {
        stock: false,
        ..packaged.program(name, source)
    }
}

fn agree(cases: &[(&str, String, &[&str])]) {
    let packaged = Packaged::new();
    each(cases, |(name, source, inputs)| {
        let inputs: Vec<_> = inputs.iter().map(|&input| ("", input)).collect();
        packaged.compare(&build(&packaged, name, source), &inputs);
    });
}

fn both<'a>(name: &'a str, body: &str) -> (&'a str, String, &'static [&'static str]) {
    (name, format!("{BOTH}{body}\n"), PAIRS)
}

#[test]
fn a_named_length_is_kept() {
    agree(&[
        both("dot", " sum(a × b) > 3"),
        both("chain", " sum((a × b + a) × (b - 2 × a)) > 3"),
        both("stack", " sum(stack(map(x ↦ x + 1, a)) × b) > 3"),
        both("repack", "\n  p ← (a, (b, 1))\n  sum(p.0 × p.1.0) > 3"),
        (
            // A type that forgets the name does not change the length.
            "loose",
            format!("loose(v) : Vec Int _ → Vec Int _ ← v\n{BOTH} sum(loose(a) × b) > 3\n"),
            PAIRS,
        ),
        (
            "real",
            "main(a, b) : Vec Real n × Vec Real n → Bool ← sum(a × b ÷ (a + b)) > 3\n".into(),
            &["[[1,2],[3,4]]", "[[],[]]", "[[0],[0]]"],
        ),
        (
            "tuple",
            "main(p) : (Vec Int n, Vec Int n) → Bool ← sum(p.0 × p.1) > 3\n".into(),
            &["[[[1,2],[3,4]]]", "[[[1],[1,2]]]"],
        ),
        (
            "record",
            "main(p, c) : ⟨a: Vec Int n ∥ b: Vec Int m⟩ × Vec Int m → Bool ← sum(p.b × c) > 3\n"
                .into(),
            &[
                r#"[{"a":[1],"b":[2,3]},[4,5]]"#,
                r#"[{"a":[1],"b":[2,3]},[4]]"#,
            ],
        ),
    ]);
}

#[test]
fn a_join_or_a_loop_keeps_what_every_path_keeps() {
    agree(&[
        both("if", " sum((if length(a) > 1 then a else b) × b) > 3"),
        both(
            "match",
            "\n  c ← match length(a)\n    0 → a\n    1 → b\n    _ → a + b\n  sum(c × b) > 3",
        ),
        both("fold", " sum(fold((s, x) ↦ s + b, a, b) × b) > 3"),
        both(
            "nested",
            " sum(iterate(s ↦ iterate(t ↦ t + s, 2, b), 3, a) × b) > 3",
        ),
        (
            // Also after no turn.
            "turns",
            "main(a, b, k) : Vec Int n × Vec Int n × Seq Int → Bool ← sum(fold((s, x) ↦ s × x + b, a, k) × b) > 3\n".into(),
            &["[[1,2],[3,4],[]]", "[[1,2],[3,4],[2,3]]"],
        ),
        (
            // One turn has one item, whatever the others are.
            "item",
            "main(m, k) : Seq (Vec Int _) × Int → Bool ← fold((s, v) ↦ s + sum(v × v), 0, m) > k\n"
                .into(),
            &["[[[1,2],[3]],3]", "[[],3]"],
        ),
        (
            // Two states swap their lengths, and the third keeps its own.
            "third",
            "main(a, b) : Vec Int n × Vec Int m → Bool ←\n  p ← fold((s, x) ↦ (s.1, s.0, s.2 + a), (a, b, a), [1, 2, 3])\n  sum(p.2 × a) > 3\n".into(),
            &["[[1,2],[3]]", "[[],[1]]"],
        ),
    ]);
}

/// `run` stretches a vector of one item, so these programs have a meaning. The
/// message has to name both lengths.
#[test]
fn different_lengths_are_refused() {
    const STATE: &str = "the length of a loop state on line 1 and 'n'";
    const FOLD: &str = "the length of the result of 'fold' on line 2 and 'n'";
    let two = "main(a, b) : Vec Int n × Vec Int m → Bool ←";
    let cases = [
        ("names", format!("{two} sum(a × b) > 3"), "'n' and 'm'"),
        (
            "fixed",
            "main(a, b) : Vec Int n × Vec Int 3 → Bool ← sum(a × b) > 3".into(),
            "'n' and 3",
        ),
        (
            "unnamed",
            "main(a, b) : Vec Int _ × Vec Int _ → Bool ← sum(a × b) > 3".into(),
            "the length of argument 1 and the length of argument 2",
        ),
        (
            "arms",
            format!("{two} sum((if length(a) > 1 then a else b) × a) > 3"),
            "the length of the result of 'if' on line 1 and 'n'",
        ),
        (
            "last-arm",
            format!(
                "{two}\n  c ← match length(a)\n    0 → a\n    1 → a\n    _ → b\n  sum(c × a) > 3"
            ),
            "the length of the result of 'match' on line 2 and 'n'",
        ),
        (
            "swap",
            format!(
                "{two}\n  p ← fold((s, x) ↦ (s.1, s.0), (a, b), [1, 2, 3])\n  sum(p.0 × a) > 3"
            ),
            FOLD,
        ),
        (
            // With the length of the seed, `s.0 × a` looks right. Only the
            // second analysis of the body, without it, refuses this.
            "second-analysis",
            format!("{two} length(fold((s, x) ↦ (s.1, s.0 × a), (a, b), [1, 2, 3]).0) > 3"),
            STATE,
        ),
        (
            // Each analysis finds one more state that changes.
            "shift",
            format!(
                "{two}\n  p ← fold((s, x) ↦ (s.1, s.2, b), (a, a, a), [1, 2, 3])\n  sum(p.0 × a) > 3"
            ),
            FOLD,
        ),
        (
            "outer-state",
            format!(
                "{two} length(fold((s, x) ↦ iterate(t ↦ if x > 1 then t × a else b, 2, s), a, [1, 2])) > 3"
            ),
            "the length of a loop state on line 1 and 'n'",
        ),
        (
            "stops",
            format!(
                "{BOTH} sum(foldWhile((s, x) ↦ if x > 1 then Stop(s) else Continue(s), a, b) × b) > 3"
            ),
            "the length of the result of 'foldWhile' on line 1 and 'n'",
        ),
    ];
    let packaged = Packaged::new();
    each(&cases, |(name, source, lengths)| {
        let program = build(&packaged, name, &format!("{source}\n"));
        let input = if *name == "fixed" {
            "[[1],[2,3,4]]"
        } else {
            "[[1],[1]]"
        };
        let why = format!(
            "elementwise arithmetic on arrays needs equal lengths, but {lengths} are not known to be equal"
        );
        packaged.refuses(&program, ("", input), ("multiply", &why));
    });
}
