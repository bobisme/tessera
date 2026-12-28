//! How an entry with one vector reads its input.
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

/// Build a program once, then run it on each input here and in the interpreter.
fn results(source: &str, inputs: &[&str]) -> Vec<[String; 2]> {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("main.tes");
    let file = dir.path().join("input");
    fs::write(&entry, source).unwrap();
    let programs: Vec<_> = builds::backends()
        .into_iter()
        .map(|backend| {
            let program = dir.path().join(backend);
            let (built, message) = cli(
                "build",
                &entry,
                &["--backend", backend, "-o", program.to_str().unwrap()],
            );
            assert!(built, "{source}: {message}");
            program
        })
        .collect();
    let run = |input: &&str| {
        fs::write(&file, input).unwrap();
        let (_, found) = cli("run", &entry, &[file.to_str().unwrap()]);
        let mut printed: Vec<String> = (programs.iter())
            .map(|program| {
                let output = Command::new(program)
                    .stdin(fs::File::open(&file).unwrap())
                    .output()
                    .unwrap();
                let text = [output.stdout, output.stderr].concat();
                String::from_utf8(text).unwrap().trim().into()
            })
            .collect();
        assert!(
            printed.iter().all(|text| *text == printed[0]),
            "{printed:?}"
        );
        [found, printed.remove(0)]
    };
    inputs.iter().map(run).collect()
}

fn assert_results(source: &str, inputs: &[&str], expected: &str) {
    for (input, found) in inputs.iter().zip(results(source, inputs)) {
        assert_eq!(found, [expected; 2], "{source}{input:?}");
    }
}

#[test]
fn a_known_length() {
    for body in [
        "sum(xs)",
        "fold((a, b) ↦ a + b, 0, xs)",
        "\n  match xs\n    [a, b, c] → a + b + c",
    ] {
        assert_results(
            &format!("main(xs: Vec Int 3) → Int ← {body}\n"),
            &["1 2 3", "1\n2\n3\n", "[[1,2,3]]", " [ [1, 2,\n3] ] "],
            "⟨result: 6⟩",
        );
    }
}

#[test]
fn a_named_length() {
    for body in ["sum(xs)", "fold((a, b) ↦ a + b, 0.0, xs)"] {
        let source = format!("main(xs: Vec F64 n) → F64 ← {body}\n");
        assert_results(&source, &["0.5 2", "[[0.5, 2]]"], "⟨result: 2.5⟩");
        assert_results(&source, &["", "[[]]"], "⟨result: 0⟩");
    }
}

/// The body needs the interpreter's types, so the names bind from the JSON.
#[test]
fn a_named_length_is_shared_by_arguments() {
    let source = "main(a: Vec Int n, b: Vec Int n) → Vec Int n ← a → map(x ↦ fold((s, y) ↦ s + y, x, b)) → stack\n";
    assert_results(source, &["[[1,2],[10,20]]"], "⟨result: [31, 32]⟩");
    for [ran, native] in results(source, &["[[1,2],[10]]"]) {
        assert!(ran.contains("n"), "{ran}");
        assert_eq!(ran, native);
    }
}

#[test]
fn other_lists_are_not_read_as_one_vector() {
    for (source, input) in [
        ("main(xs: Vec Int 4) → Int ← sum(xs)\n", "[[1,2],[3,4]]"),
        ("main(xs: Vec Int 3) → Int ← sum(xs)\n", "[[1 2 3]]"),
        ("main(xs: Vec Int 3) → Int ← sum(xs)\n", "[1,2,3]"),
        (
            "main(a: Vec F64 n, b: Vec F64 n) → F64 ← sum(a * b)\n",
            "[[1,2,3,4]]",
        ),
        (
            "main(xs: Vec Int 3) → Int ← fold((a, b) ↦ a + b, 0, xs)\n",
            "1 2 x",
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let entry = dir.path().join("main.tes");
        let file = dir.path().join("input");
        fs::write(&entry, source).unwrap();
        fs::write(&file, input).unwrap();
        let (ran, message) = cli("run", &entry, &[file.to_str().unwrap()]);
        assert!(!ran, "{source}{input:?}: {message}");
    }
}

/// `distinct` moves this program to the scalar evaluator, because it is also
/// the name of a function there. It read plain numbers before that.
#[test]
fn a_program_that_changed_evaluators_reads_both_forms() {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("main.tes");
    let file = dir.path().join("input");
    let source =
        "main(a: Vec Int n, b: Vec Int n) → Int ←\n  distinct ← sum(a)\n  distinct + sum(b)\n";
    fs::write(&entry, source).unwrap();
    for input in ["1 2 3 4", "[[1,2],[3,4]]"] {
        fs::write(&file, input).unwrap();
        let (ran, message) = cli("run", &entry, &[file.to_str().unwrap()]);
        assert!(ran && message.starts_with("⟨result: 10⟩"), "{message}");
    }
}
