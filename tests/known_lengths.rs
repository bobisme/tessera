//! Where a signature declares a `Vec`, a `Seq` fits if the compiler knows that it
//! has that length, as after `map` over a `Vec` (bn-3tfoh).
#![cfg(all(
    feature = "native-cranelift",
    target_os = "linux",
    target_env = "gnu",
    target_arch = "x86_64"
))]

#[path = "support/packaged.rs"]
mod packaged;

use packaged::{Packaged, text};
use std::{fs, process::Command};

const RELU: &str = "relu(xs: Vec F64 n) → Vec F64 n ← map(x ↦ if x > 0.0 then x else 0.0, xs)\n";

/// Run and build each program, and compare everything with `run`. The first
/// input has to give the result.
fn agree(programs: &[(&str, String, &[&str], &str)]) {
    let packaged = Packaged::new();
    packaged::each(programs, |(name, source, inputs, expected)| {
        let mut program = packaged.program(name, source);
        // The Rust backend has no F64 functions.
        program.stock = !source.contains("std.math");
        let cases: Vec<_> = inputs.iter().map(|input| ("", *input)).collect();
        let runs = packaged.compare(&program, &cases);
        let shown = format!("⟨result: {expected}⟩\n");
        assert_eq!(text(&runs[0].stdout), shown, "{name}: {:?}", runs[0]);
    });
}

fn main(result: &str, body: &str) -> String {
    format!("main(xs: Vec F64 n) → {result} ← {body}\n")
}

#[test]
fn map_fills_a_declared_vec() {
    const RELU_OF: &str = "map(x ↦ if x > 0.0 then x else 0.0, xs)";
    let given: &[&str] = &["[[1.5,-1.0]]", "[[]]", "[[-0.0,1e300,2.0]]"];
    agree(&[
        ("relu", main("Vec F64 n", RELU_OF), given, "[1.5, 0]"),
        (
            "pipeline",
            main("Vec F64 n", "xs → map(x ↦ if x > 0.0 then x else 0.0)"),
            given,
            "[1.5, 0]",
        ),
        (
            "function",
            format!("use std.math as math\n{}", main("Vec F64 n", "map(math.tanh, xs)")),
            &["[[0.0,1e300]]", "[[]]"],
            "[0, 1]",
        ),
        (
            "failing",
            format!("use std.math as math\n{}", main("Vec F64 n", "map(math.ln, xs)")),
            &["[[1.0]]", "[[1.0,0.0,-1.0]]"],
            "[0]",
        ),
        (
            "other items",
            main("Vec Bool n", "map(x ↦ x > 0.0, xs)"),
            given,
            "[true, false]",
        ),
        ("any length", main("Vec F64 _", RELU_OF), given, "[1.5, 0]"),
        (
            "map of map",
            main("Vec F64 n", "map(x ↦ x + 1.0, map(x ↦ if x > 0.0 then x else 0.0, xs))"),
            given,
            "[2.5, 1]",
        ),
        (
            "named",
            main("Vec F64 n", "\n  ys ← map(x ↦ if x > 0.0 then x else 0.0, xs)\n  ys"),
            given,
            "[1.5, 0]",
        ),
        (
            "sorted",
            main("Vec F64 n", "sort(map(x ↦ if x > 0.0 then x else 0.0, xs))"),
            given,
            "[0, 1.5]",
        ),
        (
            "of a sum",
            main("Vec F64 n", "map(x ↦ if x > 0.0 then x else 0.0, xs + xs)"),
            given,
            "[3, 0]",
        ),
        (
            "products",
            main("(Vec F64 n, ⟨ys: Vec F64 n ∥ n: Int⟩)", "(xs, ⟨ys: map(x ↦ if x > 0.0 then x else 0.0, xs) ∥ n: length(xs)⟩)"),
            given,
            "([1.5, -1], ⟨ys: [1.5, 0] ∥ n: 2⟩)",
        ),
        (
            "one arm",
            "main(xs: Vec Int n, k: Int) → Vec Int n ← if k > 0 then map(x ↦ if x > 0 then x else 0, xs) else map(x ↦ x + k, xs)\n".into(),
            &["[[5,-1],1]", "[[5,-1],0]", "[[],0]", "[[9223372036854775807],-1]"],
            "[5, 0]",
        ),
        (
            "fixed",
            "main(xs: Vec Int 2) → Vec Int 2 ← map(x ↦ if x > 0 then x else 0, xs)\n".into(),
            &["[[5,-1]]", "[[5]]"],
            "[5, 0]",
        ),
    ]);
}

#[test]
fn the_signature_of_a_helper_declares_it_too() {
    let given: &[&str] = &["[[1.5,-1.0]]", "[[]]"];
    agree(&[
        (
            "result",
            format!("{RELU}{}", main("Vec F64 n", "relu(relu(xs) + xs)")),
            given,
            "[3, 0]",
        ),
        // The evaluator for arrays compiles `twice`.
        (
            "argument",
            format!(
                "twice(xs: Vec F64 n) → Vec F64 n ← xs + xs\n{}",
                main("Vec F64 n", "\n  ys ← map(x ↦ if x > 0.0 then x else 0.0, xs)\n  twice(ys)")
            ),
            given,
            "[3, 0]",
        ),
        (
            "argument of a scalar helper",
            format!(
                "total(xs: Vec F64 n) → F64 ← if length(xs) = 0 then 0.0 else sum(xs)\n{}",
                main("F64", "total(map(x ↦ if x > 0.0 then x else 0.0, xs))")
            ),
            given,
            "1.5",
        ),
        (
            "tuple",
            format!(
                "split(xs: Vec F64 n) → (Vec F64 n, Int) ← (map(x ↦ if x > 0.0 then x else 0.0, xs), length(xs))\n{}",
                main("Vec F64 n", "\n  (ys, k) ← split(xs)\n  ys + xs")
            ),
            given,
            "[3, -1]",
        ),
        (
            "record",
            "type Row ← ⟨v: Vec F64 2 ∥ k: Int⟩\nrow(xs: Vec F64 2) → Row ← ⟨v: map(x ↦ if x > 0.0 then x else 0.0, xs) ∥ k: 3⟩\nmain(xs: Vec F64 2) → Row ← row(xs)\n".into(),
            &["[[1.5,-1.0]]"],
            "⟨v: [1.5, 0] ∥ k: 3⟩",
        ),
        (
            // The helper has a name for a length that the caller knows.
            "fixed length",
            format!("{RELU}main(xs: Vec F64 2) → Vec F64 2 ← relu(xs)\n"),
            &["[[1.5,-1.0]]"],
            "[1.5, 0]",
        ),
        (
            "loop",
            format!("{RELU}main(xs: Vec F64 n) → Vec F64 n ← iterate(h ↦ relu(h - xs), 3, xs)\n"),
            given,
            "[0, 2]",
        ),
        (
            "layer",
            format!(
                "{RELU}affine(w: Matrix F64 n k, x: Vec F64 k) → Vec F64 n ← w × x → sumAxis(1)\nmain(w: Matrix F64 n k, x: Vec F64 k, b: Vec F64 n) → Vec F64 n ← relu(affine(w, x) + b)\n"
            ),
            &["[[[1.0,2.0],[4.0,3.0]],[1.0,-1.0],[0.5,0.5]]"],
            "[0, 1.5]",
        ),
    ]);
}

fn refusal(source: &str) -> String {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("x.tes");
    fs::write(&path, source).unwrap();
    let mut said = Vec::new();
    for command in ["type", "run", "build"] {
        let mut tessera = Command::new(env!("CARGO_BIN_EXE_tessera"));
        tessera.arg(command).arg(&path);
        if command == "build" {
            tessera.arg("-o").arg(folder.path().join("x"));
        }
        let output = tessera.output().unwrap();
        assert!(!output.status.success(), "{command}: {source}");
        // Some commands also repeat it for the call.
        said.push(text(&output.stderr).lines().next().unwrap().to_owned());
    }
    said.dedup();
    assert_eq!(said.len(), 1, "{said:?}");
    said.remove(0)
}

/// Never at run time, where the lengths could be equal by chance.
#[test]
fn a_length_that_is_not_known_is_refused() {
    let clamp = "map(x ↦ if x > 0 then x else 0, xs)";
    let map = |signature: &str| format!("main{signature} ← {clamp}\n");
    let some = "pick(xs: Vec Int n) → Vec Int n ← map(x ↦ if x > 0 then x else 0, xs)\n";
    for (source, expected) in [
        (
            map("(xs: Vec Int n) → Vec Int 3"),
            "expected Vec Int 3, got Seq Int, whose length is not known to be 3",
        ),
        (
            map("(xs: Vec Int 2) → Vec Int 3"),
            "expected Vec Int 3, got Seq Int, whose length is not known to be 3",
        ),
        (
            map("(xs: Vec Int n, ys: Vec Int m) → Vec Int m"),
            "expected Vec Int m, got Seq Int, whose length is not known to be m",
        ),
        (
            map("(xs: Seq Int) → Vec Int 2"),
            "expected Vec Int 2, got Seq Int, whose length does not come from an array",
        ),
        (
            map("(xs: Seq Int) → Vec Int _"),
            "expected Vec Int _, got Seq Int, whose length does not come from an array",
        ),
        (
            // Concatenation makes a length of its own.
            "use std.seq (append)\nmain(xs: Vec Int n) → Vec Int n ← append(map(x ↦ if x > 0 then x else 0, xs), [])\n".into(),
            "whose length does not come from an array",
        ),
        (
            "main(xs: Vec Int n, ys: Vec Int m, k: Int) → Vec Int n ← if k > 0 then map(x ↦ x + 1, xs) else map(x ↦ x + 1, ys)\n".into(),
            "whose length does not come from an array",
        ),
        (
            format!("{some}main(xs: Seq Int) → Int ← sum(pick(map(x ↦ x + 1, xs)))\n"),
            "whose length does not come from an array",
        ),
        (
            "wrong(xs: Vec Int n, ys: Vec Int m) → Vec Int n ← map(y ↦ if y > 0 then y else 0, ys)\nmain(xs: Vec Int n, ys: Vec Int m, s: String) → (Vec Int n, String) ← (wrong(xs, ys), s)\n".into(),
            "'n' needs equal lengths, but",
        ),
        (
            // The type of the items still has to fit.
            map("(xs: Vec Int n) → Vec F64 n"),
            "expected result: Vec F64 _, inferred result: Seq Int",
        ),
        (
            // `if` is not what is wrong here.
            "main(xs: Vec F64 n) → Vec F64 n ← map(x ↦ if x > 0.0 then x else 0.0, xs) + xs\n".into(),
            "add cannot mix a Seq with an array",
        ),
    ] {
        let said = refusal(&source);
        assert!(said.contains(expected), "{source}{said}");
    }
}

/// Everywhere else, `map` gives a `Seq` as before.
#[test]
fn no_other_type_changes() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("x.tes");
    for (body, expected) in [
        ("map(x ↦ if x > 0 then x else 0, xs)", "Seq Int"),
        ("\n  ys ← map(x ↦ x + 1, xs)\n  [..ys, 1]", "Seq Int"),
        ("(map(x ↦ x > 0, xs), 1)", "(Seq Bool, Int)"),
    ] {
        fs::write(
            &path,
            format!("main(xs: Vec Int n) → {expected} ← {body}\n"),
        )
        .unwrap();
        let mut tessera = Command::new(env!("CARGO_BIN_EXE_tessera"));
        let output = tessera.arg("type").arg(&path).output().unwrap();
        assert!(output.status.success(), "{body}: {output:?}");
        let shown = text(&output.stdout);
        assert!(
            shown.contains(expected) && !shown.contains("stack"),
            "{shown}"
        );
    }
}
