//! `filter` with a function instead of a mask.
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
fn keeps_what_the_function_accepts() {
    for (source, input, expected) in [
        (
            "main(xs: Seq Int) → Seq Int ← filter(x ↦ x ≠ 2, xs)\n",
            "[[1, 2, 3, 2]]",
            "[1, 3]",
        ),
        (
            "main(xs: Seq String) → Seq String ← xs → filter(x ↦ x ≠ \"\")\n",
            r#"[["a", "", "b"]]"#,
            r#"["a", "b"]"#,
        ),
        (
            "big(x: Int) → Bool ← x > 2\nmain(xs: Seq Int) → Seq Int ← filter(big, xs)\n",
            "[[1, 2, 3, 4]]",
            "[3, 4]",
        ),
        (
            "above(low: Int, x: Int) → Bool ← x > low\nmain(xs: Seq Int) → Seq Int ← filter(above(length(xs)), xs)\n",
            "[[1, 2, 3, 4, 9]]",
            "[9]",
        ),
        (
            "keep(test: (Int → Bool), xs: Seq Int) → Seq Int ← filter(test, xs)\nmain(xs: Seq Int) → Seq Int ← keep(x ↦ x < 0, xs)\n",
            "[[1, -2, 3, -4]]",
            "[-2, -4]",
        ),
        (
            "f(xs: Vec Int 3) → Int ← sum(filter(x ↦ x > 1, xs))\nmain(u: Int) → Int ← f([1, 2, u])\n",
            "3",
            "5",
        ),
        (
            "main(xs: Seq Int) → Seq Int ← filter([true, false], xs)\n",
            "[[1, 2]]",
            "[1]",
        ),
        (
            "main(xs: Seq Int) → Seq Int ← filter(x ↦ quotient(6, x) > 1, xs)\n",
            "[[]]",
            "[]",
        ),
    ] {
        assert_result(source, input, expected);
    }
}

#[test]
fn mistakes_are_explained() {
    for (keep, expected) in [
        (
            "x ↦ x + 1",
            "filter expects a function that returns a Bool, or a mask with one Bool per item",
        ),
        (
            "(a, b) ↦ a > b",
            "expected a callback accepting 1 arguments",
        ),
    ] {
        let message = refused(&format!("main(x: Int) → Seq Int ← filter({keep}, [x])\n"));
        assert!(message.contains(expected), "{keep}: {message}");
    }
    let message = refused("main(x: Int) → Seq Int ← filter(y ↦ quotient(1, y - 3) = 0, [x])\n");
    assert!(message.contains("division by zero"), "{message}");
}
