//! `Continue` and `Stop` in packaged programs: as results, inside of other
//! values, and in loops whose `Stop` has another type than their state
//! (bn-476ov, bn-2ay8t). Each case is compared with the interpreter and stock
//! Rust, with a checking allocator.
#![cfg(all(
    feature = "native-cranelift",
    target_os = "linux",
    target_arch = "x86_64",
    target_env = "gnu"
))]

#[path = "support/packaged.rs"]
mod packaged;

use packaged::{Packaged, each, text};
use std::process::Command;

/// A name, a program, its inputs, and what the first of them prints.
type Case = (
    &'static str,
    &'static str,
    &'static [&'static str],
    &'static str,
);

const RESULTS: &[Case] = &[
    (
        "types",
        "step(n) : Int → Transition Int String ← if n > 9 then Stop(f\"{n} is large\") else Continue(n + 1)
main(a, b) : Int × Int → (Transition Int String, Transition Int String) ← (step(a), step(b))\n",
        &["[1,10]", "[12,-200]"],
        "⟨result: (Continue(2), Stop(\"10 is large\"))⟩\n",
    ),
    (
        // Both cases hold owners, and one of them is inactive in each item.
        "items",
        "step(n) : Int → Transition (Seq String) ⟨why: String ∥ at: Option Int⟩ ← if n > 2 then Stop(⟨why: f\"stopped at {n}\" ∥ at: Some(n)⟩) else Continue([f\"{n}\", \"a text that is not stored inline\"])
main(xs) : Seq Int → Seq (Transition (Seq String) ⟨why: String ∥ at: Option Int⟩) ← map(step, xs)\n",
        &["[[1,3,2,9]]", "[[]]"],
        "⟨result: [Continue([\"1\", \"a text that is not stored inline\"]), Stop(⟨why: \"stopped at 3\" ∥ at: Some(3)⟩), Continue([\"2\", \"a text that is not stored inline\"]), Stop(⟨why: \"stopped at 9\" ∥ at: Some(9)⟩)]⟩\n",
    ),
    (
        // Only one case is ever made, so nothing says what the other holds.
        "one-case",
        "main(n, s) : Int × String → (Transition Int, Transition String) ← (if n > 3 then Continue(n) else Continue(0), Stop(s))\n",
        &["[11,\"a\"]", "[2,\"\"]"],
        "⟨result: (Continue(11), Stop(\"a\"))⟩\n",
    ),
    (
        "nested",
        "main(n) : Int → Result (Option (Transition Int (Transition String Bool))) String ← if n = 0 then Err(\"none\") else if n < 0 then Ok(None()) else if n < 5 then Ok(Some(Continue(n))) else if n < 9 then Ok(Some(Stop(Continue(f\"{n}\")))) else Ok(Some(Stop(Stop(n = 9))))\n",
        &["[7]", "[9]", "[10]", "[3]", "[-1]", "[0]"],
        "⟨result: Ok(Some(Stop(Continue(\"7\"))))⟩\n",
    ),
    (
        "hidden-list",
        "type Many ← Many(Seq (Transition Int))
step(n) : Int → Transition Int ← if n > 9 then Stop(n) else Continue(n + 1)
main(n) : Int → Many ← Many(map(step, [n, n + 5]))\n",
        &["[5]", "[1]"],
        "⟨result: Many([Continue(6), Stop(10)])⟩\n",
    ),
    (
        // Only a constructor holds it, whose type does not say so.
        "hidden",
        "type Box ← Kept(Transition Int) | Empty
step(n) : Int → Transition Int ← if n > 9 then Stop(n) else Continue(n + 1)
main(n) : Int → (Box, Seq Box, Int) ← (Kept(step(n)), [Empty(), Kept(step(n + 5))], foldWhile((s, x) ↦ step(s + x), n, [1, 2, 3]))\n",
        &["[5]", "[10]", "[-3]"],
        "⟨result: (Kept(Continue(6)), [Empty(), Kept(Stop(10))], 13)⟩\n",
    ),
];

const LOOPS: &[Case] = &[
    (
        "fuel",
        "step(limit: Int, n: Int) → Transition Int String ←
  if n × n > limit then Stop(f\"{n} is the first\") else Continue(n + 1)
main(limit, fuel) : Int × Int → (Result String Int, Int) ← (loopFuel(step(limit), fuel, 0), limit)\n",
        &["[50,100]", "[50,8]", "[50,3]", "[-1,1]", "[5,0]", "[5,-1]"],
        "⟨result: (Ok(\"8 is the first\"), 50)⟩\n",
    ),
    (
        // The state owns a list, the result a part of it.
        "owners",
        "step(xs) : Seq String → Transition (Seq String) (Option String) ← if length(xs) > 3 then Stop(if xs[0] = \"\" then None() else Some(xs[0])) else Continue([f\"{length(xs)} items so far, longer than inline\", ..xs])
main(xs) : Seq String → Result (Option String) (Seq String) ← loopFuel(step, 2, xs)\n",
        &[
            "[[\"a\",\"b\"]]",
            "[[\"a\"]]",
            "[[\"\",\"b\",\"c\",\"d\",\"e\"]]",
            "[[]]",
        ],
        "",
    ),
    (
        // A state that is the same type inside of a record and beside it.
        "same-storage",
        "step(s) : (Int, String) → Transition (Int, String) ⟨n: Int ∥ s: String⟩ ← if s.0 = 0 then Stop(⟨n: length(s.1) ∥ s: s.1⟩) else Continue((s.0 - 1, f\"{s.1}{s.0}\"))
main(n) : Int → Result ⟨n: Int ∥ s: String⟩ (Int, String) ← loopFuel(step, 12, (n, \"\"))\n",
        &["[3]", "[11]", "[12]", "[-1]"],
        "⟨result: Ok(⟨n: 3 ∥ s: \"321\"⟩)⟩\n",
    ),
    (
        // The last value fails the step, before and after it would stop.
        "failures",
        "step(k, n) : Int × Int → Transition Int (Seq Int) ← if n > 5 then Stop([quotient(10, k)]) else Continue(n + quotient(6, k - 1))
main(k) : Int → Result (Seq Int) Int ← loopFuel(step(k), 9, 0)\n",
        &["[2]", "[0]", "[1]", "[-5]"],
        "⟨result: Ok([5])⟩\n",
    ),
    (
        "while",
        "main(xs) : Seq Int → (Int, String) ← foldWhile((s, x) ↦ if x < 0 then Stop((s.0, f\"{s.1} until {x}\")) else Continue((s.0 + x, f\"{s.1}{x}\")), (0, \"\"), xs)\n",
        &["[[1,2,-3,4]]", "[[1,2]]", "[[]]", "[[-1]]", "[[9223372036854775807,1,-1]]"],
        "⟨result: (3, \"12 until -3\")⟩\n",
    ),
    (
        // The type of the step fixes a length that its values do not prove.
        "declared-length",
        "step(s, x) : Vec Int 2 × Vec Int _ → Transition (Vec Int 2) ← if sum(x) = 9 then Stop(x) else Continue(x)
main(xs, z) : Seq (Vec Int _) × Vec Int 2 → Vec Int 2 ← foldWhile(step, z, xs)\n",
        &["[[[1,2],[9,0],[1]],[0,0]]", "[[[1,2],[9]],[0,0]]", "[[[1],[9,0]],[0,0]]"],
        "⟨result: [9, 0]⟩\n",
    ),
    (
        // Every step continues or every step stops, so one case has no type.
        "one-way",
        "main(n, s) : Int × String → (Result String String, Int) ← (loopFuel(t ↦ Continue(f\"{t}{n}\"), n, s), foldWhile((a, x) ↦ Stop(a + x), n, [4, 5]))\n",
        &["[3,\"a\"]", "[0,\"\"]"],
        "",
    ),
    (
        // A loop inside of the step of another one.
        "nested-loops",
        "inner(m) : Int → Transition Int Bool ← if m > 6 then Stop(m = 7) else Continue(m + 2)
outer(n) : Int → Transition Int String ← match loopFuel(inner, 3, n)
  Ok(odd) → Stop(f\"{n} {odd}\")
  Err(m) → Continue(m - 4)
main(n) : Int → Result String Int ← loopFuel(outer, 4, n)\n",
        &["[1]", "[-9]", "[2]", "[100]"],
        "",
    ),
];

fn verify(cases: &[Case]) {
    let packaged = Packaged::new();
    each(cases, |(name, source, inputs, printed)| {
        let program = packaged.program(name, source);
        let inputs: Vec<_> = inputs.iter().map(|&input| ("", input)).collect();
        let runs = packaged.compare(&program, &inputs);
        if !printed.is_empty() {
            assert_eq!(text(&runs[0].stdout), *printed, "{name}: {:?}", runs[0]);
        }
    });
}

#[test]
fn transitions_are_results_like_any_other_value() {
    verify(RESULTS);
}

#[test]
fn a_loop_can_stop_with_another_type_than_its_state() {
    verify(LOOPS);
}

/// If both cases of every step have one type and only loops see them, the state
/// crosses each branch once. Twice, it would add 10 KB to a program such as
/// `examples/packages/tstat`.
#[test]
fn a_loop_with_one_type_keeps_one_copy_of_its_state() {
    let packaged = Packaged::new();
    let program = packaged.program(
        "one-copy",
        "main(xs) : Seq Int → (String, String, Int) ← foldWhile((s, x) ↦ if x > 5 then Stop((s.1, s.0, x)) else Continue((f\"{s.0}{x}\", s.1, s.2 + x)), (\"\", \"b\", 0), xs)\n",
    );
    let root = packaged.dir.path();
    let dump = root.join("one-copy.ssa");
    let output = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .arg("build")
        .arg(&program.source)
        .args(["--backend", "cranelift", "-o"])
        .arg(root.join("one-copy-app"))
        .arg("--dump-ssa")
        .arg(&dump)
        .arg("--runtime-dir")
        .arg(root.join("runtime"))
        .arg("--runtime-requirement")
        .arg(root.join("requirement.json"))
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let dump = std::fs::read_to_string(dump).unwrap();
    let texts = dump
        .lines()
        .filter(|line| line.starts_with("bb"))
        .map(|line| line.matches(": buffer<utf8>").count());
    assert_eq!(texts.max(), Some(2), "{dump}");
}
