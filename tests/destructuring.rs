//! `(a, b) ← value` where only type checking knows the shape of the value.
#[path = "support/builds.rs"]
mod builds;

use std::{fs, path::Path, process::Command};

fn cli(command: &str, entry: &Path, args: &[&str]) -> (bool, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .arg(command)
        .arg(entry)
        .args(args)
        .output()
        .unwrap();
    let text = [output.stdout, output.stderr].concat();
    (
        output.status.success(),
        String::from_utf8(text).unwrap().trim().into(),
    )
}

/// What a program prints in the interpreter, and in every build.
fn results(source: &str, input: &str) -> [String; 2] {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("main.tes");
    let file = dir.path().join("input");
    fs::write(&entry, source).unwrap();
    fs::write(&file, input).unwrap();
    let (ran, found) = cli("run", &entry, &[file.to_str().unwrap()]);
    assert!(ran, "{source}: {found}");
    let mut printed = String::new();
    for backend in builds::backends() {
        let program = dir.path().join(backend);
        let (built, message) = cli(
            "build",
            &entry,
            &["--backend", backend, "-o", program.to_str().unwrap()],
        );
        assert!(built, "{source}: {message}");
        let output = Command::new(&program)
            .stdin(fs::File::open(&file).unwrap())
            .output()
            .unwrap();
        let text = String::from_utf8([output.stdout, output.stderr].concat()).unwrap();
        if printed.is_empty() {
            printed = text.trim().into();
        }
        assert_eq!(text.trim(), printed, "{backend}: {source}");
    }
    [found, printed]
}

fn assert_result(source: &str, input: &str, expected: &str) {
    let expected = format!("⟨result: {expected}⟩");
    assert_eq!(results(source, input), [&*expected, &*expected], "{source}");
}

/// Check a program that must be refused, and return the message.
fn refused(source: &str) -> String {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("main.tes");
    let file = dir.path().join("input");
    fs::write(&entry, source).unwrap();
    fs::write(&file, "3").unwrap();
    let (ran, message) = cli("run", &entry, &[file.to_str().unwrap()]);
    assert!(!ran, "{source}: {message}");
    message
}

#[test]
fn values_of_known_type_are_taken_apart() {
    for (body, expected) in [
        (
            "f(x: Int) → Int ←\n  (total, _) ← fold((s, y) ↦ (s.0 + y, s.1 + 1), (0, 0), [x, 4])\n  total",
            "7",
        ),
        (
            "both(x: Int) → (Int, Int) ← (x + 1, x * 2)\nf(x: Int) → Int ←\n  (a, b) ← both(x)\n  a * 100 + b",
            "406",
        ),
        (
            "ends(x: Int) → ⟨low: Int ∥ high: Int⟩ ← ⟨low: x ∥ high: x + 1⟩\nf(x: Int) → Int ←\n  ⟨low: a ∥ high: b⟩ ← ends(x)\n  a * 100 + b",
            "304",
        ),
        (
            "deep(x: Int) → (Int, (String, Seq Int)) ← (x, (\"q\", [x, 9]))\nf(x: Int) → Int ←\n  (a, (s, ys)) ← deep(x)\n  a + length(s) + ys[1]",
            "13",
        ),
        (
            "g(p: (Int, Int), qs: Seq (Int, String)) → Int ←\n  (a, b) ← p\n  (c, text) ← qs[0]\n  a - b + c * length(text)\nf(x: Int) → Int ← g((x, 1), [(x, \"zz\")])",
            "8",
        ),
        (
            "half(x: Int) → Result (Int, Int) String ← if x > 9 then Err(\"big\") else Ok((x, 2))\ng(x: Int) → Result Int String ←\n  (a, b) ← half(x)?\n  Ok(a * b)\nf(x: Int) → Int ← getOr(g(x), 0) * 10 + getOr(g(x + 9), 5)",
            "65",
        ),
    ] {
        assert_result(
            &format!("{body}\nmain(x: Int) → Int ← f(x)\n"),
            "3",
            expected,
        );
    }
}

#[test]
fn a_pattern_must_name_every_part() {
    for (kind, value, pattern) in [
        ("(Int, Int, Int)", "(x, x, x)", "(a, b)"),
        ("(Int, Int)", "(x, x)", "(a, b, c)"),
        (
            "⟨low: Int ∥ high: Int⟩",
            "⟨low: x ∥ high: x⟩",
            "⟨high: a ∥ low: b⟩",
        ),
        ("⟨low: Int ∥ high: Int⟩", "⟨low: x ∥ high: x⟩", "(a, b)"),
        ("Seq Int", "[x, x]", "(a, b)"),
        ("Int", "x", "(a, b)"),
    ] {
        let message = refused(&format!(
            "g(x: Int) → {kind} ← {value}\nf(x: Int) → Int ←\n  {pattern} ← g(x)\n  a\nmain(x: Int) → Int ← f(x)\n"
        ));
        assert!(
            message.contains("line 3: destructuring pattern does not match")
                && message.contains(kind),
            "{kind} {pattern}: {message}"
        );
    }
}
