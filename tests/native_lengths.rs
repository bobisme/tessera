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

use packaged::{Packaged, Program, call, each, text};
use std::process::Command;

const BOTH: &str = "main(a, b) : Vec Int n × Vec Int n → Bool ←";
const FILTERED: &str = "helper 'h' (result): 'n' needs equal lengths, but the entry's 'n' and the length of the result of 'filter' on line 1 are not known to be equal";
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
            "main(a, b) : Vec F64 n × Vec F64 n → Bool ← sum(a × b ÷ (a + b)) > 3\n".into(),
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

const OVER: &str = "over(a, b) : Vec Int n × Vec Int n → Bool ← sum(a × b) > 3\n";
const OVER_TEXT: &str = "over(a, b) : Vec Int n × Vec Int n → String ← f\"{sum(a × b)}\"\n";
const EACH: &str =
    "each(f, xs) : (Int → Vec Int n) × Seq Int → Int ← sum(map(x ↦ sum(f(x)), xs))\n";
const SQUARE: &str = "square(m) : Matrix Int n n → Bool ← length(m) > 1\n";

/// Each input, with its output.
type Runs<'a> = &'a [(&'a str, &'a str)];

/// Run each program, and compare it on every backend with stock Rust too. Each
/// input has its output.
fn give(cases: &[(&str, String, Runs<'_>)]) {
    let packaged = Packaged::new();
    each(cases, |(name, source, runs)| {
        let program = packaged.program(name, source);
        let inputs: Vec<_> = runs.iter().map(|&(input, _)| ("", input)).collect();
        let found = packaged.compare(&program, &inputs);
        for (run, (input, expected)) in found.iter().zip(*runs) {
            let expected = format!("⟨result: {expected}⟩");
            assert_eq!(
                text(&run.stdout).trim(),
                expected,
                "{name} {input}: {run:?}"
            );
        }
    });
}

#[test]
fn a_helper_can_name_lengths_that_no_type_knows() {
    give(&[
        (
            "entry-of-one-vector",
            "label(a) : Vec Int n → String ← f\"{sum(a)}\"\nmain(a) : Vec Int n → String ← label(a)\n".into(),
            &[("[[1,2]]", "\"3\""), ("[[]]", "\"0\"")],
        ),
        (
            "two-lengths-in-two-calls",
            "label(a) : Vec Int n → String ← f\"{sum(a)}\"\nmain(a, b) : Vec Int n × Vec Int m → String ← f\"{label(a)} {label(b)}\"\n".into(),
            &[("[[1,2],[3]]", "\"3 3\"")],
        ),
        (
            "derived",
            format!("{OVER}main(a, s) : Vec Int n × String → (Bool, String) ←\n  kept ← filter(x ↦ x > 1, a)\n  (over(kept, kept + 1), s)\n"),
            &[("[[1,2,3],\"x\"]", "(true, \"x\")")],
        ),
        (
            "result",
            "h(a, t) : Vec Int n × String → Vec Int n ← a + length(t)\nmain(a, b, s) : Vec Int n × Vec Int n × String → (Int, String) ← (sum(h(a, s) × b), s)\n".into(),
            &[("[[1,2],[3,4],\"x\"]", "(18, \"x\")")],
        ),
        (
            "square",
            format!("{SQUARE}main(m, s) : Matrix Int n n × String → (Bool, String) ← (square(m), s)\n"),
            &[("[[[1,2],[3,4]],\"x\"]", "(true, \"x\")")],
        ),
        (
            // The check of `p` becomes a conversion to Seq, without the names.
            "beside-a-seq",
            "f(p) : (Vec Int n, Seq Int) → Int ← length(p.1) + sum(p.0)\nmain(a, s) : Vec Int n × String → (Int, String) ← (f((a, a)), s)\n".into(),
            &[("[[1,2],\"x\"]", "(5, \"x\")")],
        ),
        (
            "bounded-integers",
            "over(a, b) : Vec Int[0..255] n × Vec Int[0..255] n → Bool ← sum(a × b) > 3\nmain(a, b, s) : Vec Int[0..255] n × Vec Int[0..255] n × String → (Bool, String) ← (over(a, b), s)\n".into(),
            &[("[[1,2],[3,4],\"x\"]", "(true, \"x\")")],
        ),
    ]);
}

#[test]
fn a_loop_can_give_a_helper_a_length_from_outside() {
    give(&[
        (
            "callback",
            format!(
                "{EACH}main(a, xs, s) : Vec Int n × Seq Int × String → (Int, String) ← (each(x ↦ a + x, xs), s)\n"
            ),
            &[
                ("[[1,2],[0,1],\"x\"]", "(8, \"x\")"),
                ("[[1,2],[],\"x\"]", "(0, \"x\")"),
            ],
        ),
        (
            "callback-of-a-step",
            format!(
                "{EACH}main(a, xs, s) : Vec Int n × Seq Int × String → (Int, String) ←\n  kept ← filter(x ↦ x > 1, a)\n  (each(x ↦ kept + x, xs), s)\n"
            ),
            &[("[[1,2],[0,1],\"x\"]", "(5, \"x\")")],
        ),
        (
            // Each turn is a call of its own.
            "call-in-a-loop",
            format!(
                "{OVER}twice(v) ← over(v, v + 1)\nmain(a, xs, s) : Vec Int n × Seq Int × String → (Seq Bool, String) ←\n  (map(x ↦ twice(filter(y ↦ y > x, a)), xs), s)\n"
            ),
            &[("[[1,2],[0,1,2],\"x\"]", "([true, true, false], \"x\")")],
        ),
        (
            "state",
            format!(
                "{OVER}step(a, state, x) ← if over(a, state) then state + x else state\nmain(a, xs, s) : Vec Int n × Seq Int × String → (Int, String) ← (sum(fold((state, x) ↦ step(a, state, x), a, xs)), s)\n"
            ),
            &[("[[1,2],[1,1],\"x\"]", "(7, \"x\")")],
        ),
    ]);
}

/// A body of at least 32 steps, which native builds compile once.
fn shared(calls: &str) -> String {
    let work: Vec<_> = (2..14)
        .map(|n| format!("quotient(k × {}, {n})", n + 1))
        .collect();
    format!(
        "f(x, y, k) : Vec Int n × Vec Int n × Int → Int ← {} + sum(x × y)\nmain(a, b, c, d, s) : Vec Int n × Vec Int n × Vec Int m × Vec Int m × String → (Int, String) ←\n  ({calls}, s)\n",
        work.join(" + ")
    )
}

#[test]
fn a_shared_body_takes_other_lengths_in_each_call() {
    let expected = "(78, \"x\")";
    give(&[(
        "shared",
        shared("f(a, b, 1) + f(c, d, 2)"),
        &[("[[1,2],[3,4],[5],[6],\"x\"]", expected)],
    )]);
}

/// `check`, `run` and both native builds give the same reason.
#[test]
fn a_name_for_two_lengths_is_refused() {
    let two = "main(a, b, s) : Vec Int n × Vec Int m × String → (Bool, String) ←";
    let equal = |at: &str, lengths: &str| {
        format!("{at}: 'n' needs equal lengths, but {lengths} are not known to be equal")
    };
    let second = "2: FILE:1: helper 'over' (argument 2)";
    let items = |head: &str| {
        format!(
            "helper 'f' (argument 1): 'n' is inside {head}, where nothing compares lengths; write '_' instead"
        )
    };
    let filtered = "the entry's 'n' and the length of the result of 'filter' on line";
    let first = "2: FILE:1: helper 'over' (argument 1)";
    let pair = "over(p) : (Vec Int n, Vec Int n) →";
    let one = " sum(p.0 × p.1) > 3\nmain(a) : Vec Int n →";
    let kept = "(a, filter(x ↦ x > 1, a))";
    let cases = [
        (
            "names",
            format!("{OVER}{two} (over(a, b), s)"),
            equal(second, "the entry's 'n' and the entry's 'm'"),
        ),
        (
            "later-line",
            format!("{OVER}{two}\n  good ← over(a, a)\n  (good && over(a, b), s)"),
            equal("4: FILE:1: helper 'over' (argument 2)", "the entry's 'n' and the entry's 'm'"),
        ),
        (
            "fixed",
            format!("{OVER}main(a, b, s) : Vec Int 2 × Vec Int n × String → (Bool, String) ← (over(a, b), s)"),
            equal(second, "2 and the entry's 'n'"),
        ),
        (
            "unused",
            format!("{OVER_TEXT}main(a, b) : Vec Int n × Vec Int m → String ←\n  t ← over(a, b)\n  \"done\""),
            equal("3: FILE:1: helper 'over' (argument 2)", "the entry's 'n' and the entry's 'm'"),
        ),
        (
            "result",
            "h(a, t) : Vec Int n × String → Vec Int n ← filter(x ↦ x > length(t), a)\nmain(a, s) : Vec Int n × String → (Int, String) ← (sum(h(a, s)), s)".into(),
            equal("2: FILE:1: helper 'h' (result)", &format!("{filtered} 1")),
        ),
        (
            "not-square",
            format!("{SQUARE}main(m, s) : Matrix Int n k × String → (Bool, String) ← (square(m), s)"),
            equal("helper 'square' (argument 1)", "the entry's 'n' and the entry's 'k'"),
        ),
        (
            "beside-a-seq",
            "f(p, b) : (Vec Int n, Seq Int) × Vec Int n → Int ← length(p.1) + sum(p.0 × b)\nmain(a, b, s) : Vec Int n × Vec Int m × String → (Int, String) ← (f((a, a), b), s)".into(),
            equal("helper 'f' (argument 2)", "the entry's 'n' and the entry's 'm'"),
        ),
        (
            "state",
            format!("{OVER}main(a, xs, s) : Vec Int n × Seq Int × String → (Int, String) ←\n  (sum(fold((state, x) ↦ if over(a, state) then filter(y ↦ y > x, state) else state, a, xs)), s)"),
            equal("3: FILE:1: helper 'over' (argument 2)", "the entry's 'n' and the length of a loop state on line 3"),
        ),
        (
            "arms",
            format!("{OVER}main(a, b, k) : Vec Int n × Vec Int m × Int → (Bool, Int) ← (over(a, if k > 0 then b else a), k)"),
            equal(second, "the entry's 'n' and the length of the result of 'if' on line 2"),
        ),
        (
            "shared-later",
            shared("f(a, b, 1) + f(a, c, 2)"),
            equal("helper 'f' (argument 2)", "the entry's 'n' and the entry's 'm'"),
        ),
        (
            "turns",
            format!("{EACH}main(xs, s) : Seq Int × String → (Int, String) ← (each(x ↦ stack(slice(0, x, xs)), xs), s)"),
            "(result): 'n' needs one length for the whole call, but the length of the result of 'slice' on line 2 can change in each turn of a loop".into(),
        ),
        // The first evaluator refuses these two for want of `filter` or of text.
        ("one-vector", format!("{pair} Bool ←{one} Bool ← over({kept})"), equal(first, &format!("{filtered} 2"))),
        ("one-vector-text", format!("{pair} Bool ←{one} String ← f\"{{over({kept})}}\""), equal(first, &format!("{filtered} 2"))),
        // One name is enough, because items can have different lengths.
        (
            "seq",
            "f(xs) : Seq (Vec Int n) → Int ← length(xs)\nmain(a, s) : Seq (Vec Int _) × String → (Int, String) ← (f(a), s)".into(),
            items("Seq"),
        ),
        (
            "option",
            "f(x) : Option (Vec Int n) → Int ←\n  match x\n    Some(v) → sum(v)\n    None → 0\nmain(a, s) : Vec Int n × String → (Int, String) ← (f(Some(a)), s)".into(),
            items("Option"),
        ),
        (
            "map",
            "f(x) : Map String (Vec Int n) → Int ← length(mapEntries(x))\nmain(a, s) : Vec Int n × String → (Int, String) ← (f(mapFromEntries([(s, a)])), s)".into(),
            items("Map"),
        ),
        (
            "result-type",
            "f(x) : Result (Vec Int n) String → Int ←\n  match x\n    Ok(v) → sum(v)\n    Err(_) → 0\nmain(a, s) : Vec Int n × String → (Int, String) ← (f(if s = \"\" then Err(s) else Ok(a)), s)".into(),
            items("Result"),
        ),
        // Only numeric types: arrays lack `filter`, scalars compare the lengths.
        (
            "numeric-result",
            "h(a) : Vec Int n → Vec Int n ← filter(x ↦ x > 1, a)\nmain(a, s) : Vec Int n × String → (Int, String) ← (sum(h(a)), s)".into(),
            FILTERED.into(),
        ),
        (
            "numeric-result-text",
            "h(a) : Vec Int n → Vec Int n ← filter(x ↦ x > 1, a)\nmain(a) : Vec Int n → String ← f\"{sum(h(a))}\"".into(),
            FILTERED.into(),
        ),
    ];
    let packaged = Packaged::new();
    each(&cases, |(name, source, why)| {
        let program = build(&packaged, name, &format!("{source}\n"));
        let file = program.source.display().to_string();
        let ask = |how: &str| {
            let mut command = Command::new(env!("CARGO_BIN_EXE_tessera"));
            command.arg(how).arg(&program.source);
            // A refusal comes before the input is read.
            if how == "run" {
                command.arg("-");
            }
            (how.to_owned(), call(&mut command, "[]"))
        };
        let native = packaged::backends().into_iter().map(|backend| {
            let (built, binary) = packaged.build(&program, backend);
            assert!(!binary.exists(), "{name} {backend}");
            (backend.to_owned(), built)
        });
        for (how, output) in ["check", "run"].map(ask).into_iter().chain(native) {
            let said = [text(&output.stdout), text(&output.stderr)].concat();
            assert_eq!(output.status.code(), Some(1), "{name} {how}: {said}");
            let why = why.replace("FILE", &file);
            assert!(said.contains(&why), "{name} {how}: {said}\nexpected {why}");
        }
    });
}

/// Items of one fixed length can have a name, and `check` agrees with `run`.
#[test]
fn an_item_of_a_fixed_length_can_have_a_name() {
    give(&[(
        "fixed-items",
        "f(xs) : Seq (Vec Int n) → Int ← length(xs)\nmain(a, s) : Seq (Vec Int 2) × String → (Int, String) ← (f(a), s)\n".into(),
        &[("[[[1,2],[3,4]],\"x\"]", "(2, \"x\")")],
    )]);
    let packaged = Packaged::new();
    let body = "f(xs) : Seq (Vec Int n) → Int ← length(xs)\nmain(a, s) : Seq (Vec Int 2) × String → (Int, String) ← (f(a), s)\n";
    let program = packaged.program("checked", body);
    let mut check = Command::new(env!("CARGO_BIN_EXE_tessera"));
    let checked = call(check.arg("check").arg(&program.source), "");
    assert!(checked.status.success(), "{checked:?}");
}

/// A helper over arrays returns the lengths that its signature names.
#[test]
fn a_numeric_helper_keeps_the_lengths_that_it_names() {
    let pair = "h(a, b) : Matrix Int n k × Matrix Int m k → (Vec Int m, Vec Int n) ← (b → sumAxis 1, a → sumAxis 1)\nmain(a, b, v, w, s) : Matrix Int n k × Matrix Int m k × Vec Int m × Vec Int n × String → (Int, String) ←\n  (x, y) ← h(a, b)\n  (sum(x × v) + sum(y × w), s)\n";
    agree(&[
        (
            "helper",
            "h(a) : Vec Int n → Vec Int n ← a + 1\nmain(a, b) : Vec Int n × Vec Int n → Bool ← sum(h(a) × b) > 3\n".into(),
            PAIRS,
        ),
        (
            "two",
            pair.into(),
            &["[[[1,2]],[[3,4],[5,6]],[1,2],[3],\"s\"]", "[[[1,2]],[[3,4],[5,6]],[1],[3],\"s\"]"],
        ),
    ]);
}

/// The array evaluator lacks these constructs, so the helper goes to the scalar
/// one, on every backend (bn-1tsaq).
#[test]
fn a_numeric_helper_can_use_what_only_scalars_have() {
    let calls = |helper: &str, result: &str| {
        format!("{helper}\nmain(a, s) : Vec Int n × String → ({result}, String) ← (h(a), s)\n")
    };
    let keeps = "h(a) : Vec Int n → Vec Int n ← stack(map(x ↦ if x > 1 then x else 0, a))\nmain(a, b, s) : Vec Int n × Vec Int n × String → (Int, String) ← (sum(h(a) × b), s)\n";
    let filter = "h(a) : Vec Int n → Vec Int _ ← filter(x ↦ x > 1, a)";
    let choice = "h(a) : Vec Int n → Vec Int n ← if sum(a) > 1 then a else a + a";
    let item = calls("h(a) : Vec Int n → Int ← a[0]", "Int");
    // Only the inner helper needs the scalar evaluator.
    let nested = "g(a) : Vec Int n → Vec Int _ ← filter(x ↦ x > 1, a)\nh(a) : Vec Int n → Int ← sum(g(a)) + 1";
    give(&[
        (
            "keeps",
            keeps.into(),
            &[
                ("[[1,2],[3,4],\"x\"]", "(8, \"x\")"),
                ("[[],[],\"\"]", "(0, \"\")"),
            ],
        ),
        (
            "filter",
            calls(filter, "Vec Int _"),
            &[
                ("[[1,2],\"x\"]", "([2], \"x\")"),
                ("[[],\"\"]", "([], \"\")"),
            ],
        ),
        (
            "sort",
            calls("h(a) : Vec Int n → Vec Int _ ← sort(a)", "Vec Int _"),
            &[("[[2,1],\"x\"]", "([1, 2], \"x\")")],
        ),
        (
            "choice",
            calls(choice, "Vec Int _"),
            &[
                ("[[2,1],\"x\"]", "([2, 1], \"x\")"),
                ("[[1],\"x\"]", "([2], \"x\")"),
            ],
        ),
        ("item", item.clone(), &[("[[7],\"x\"]", "(7, \"x\")")]),
        (
            "nested",
            calls(nested, "Int"),
            &[("[[1,2,3],\"x\"]", "(6, \"x\")")],
        ),
    ]);
    // These fail, in the same way everywhere.
    agree(&[
        (
            "overflow",
            keeps.into(),
            &["[[2,3],[9223372036854775807,1],\"x\"]"],
        ),
        ("no-item", item, &["[[],\"x\"]"]),
    ]);
}
