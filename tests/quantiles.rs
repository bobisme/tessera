//! `std.stats.quantile` and `median` against NumPy's default quantiles.
//! `tests/fixtures/quantiles.py` regenerates the expected values.

use serde_json::{Value, json};
use std::{
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

fn pipe(command: &mut Command, input: &str) -> Output {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
    child.wait_with_output().unwrap()
}

fn tessera(command: &str, file: &Path) -> Command {
    let mut child = Command::new(env!("CARGO_BIN_EXE_tessera"));
    child.arg(command).arg(file);
    child
}

/// Combined output of `run` for a program using `std.stats as stats`.
fn run(source: &str, input: &str) -> String {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("main.tes");
    std::fs::write(&file, format!("use std.stats as stats\n\n{source}\n")).unwrap();
    let output = pipe(tessera("run", &file).arg("-"), input);
    let text = String::from_utf8([output.stdout, output.stderr].concat()).unwrap();
    text.trim()
        .replace(&format!("{}/", dir.path().display()), "")
}

#[test]
fn quantiles_match_numpy_exactly() {
    let reference: Value =
        serde_json::from_str(&std::fs::read_to_string(fixture("quantiles.json")).unwrap()).unwrap();
    let cases = reference["cases"].as_array().unwrap();
    let columns: Vec<&Value> = cases.iter().map(|case| &case["xs"]).collect();
    let input = json!([reference["ps"], columns]).to_string();
    let half = reference["ps"]
        .as_array()
        .unwrap()
        .iter()
        .position(|p| p == 0.5)
        .unwrap();
    let expected: Vec<String> = cases
        .iter()
        .map(|case| {
            let quantiles: Vec<String> = case["quantiles"]
                .as_array()
                .unwrap()
                .iter()
                .map(|q| q.as_f64().unwrap().to_string())
                .collect();
            format!(
                "⟨quantiles: [{}] ∥ median: {}⟩",
                quantiles.join(", "),
                quantiles[half]
            )
        })
        .collect();

    let file = fixture("quantiles.tes");
    let dir = tempfile::tempdir().unwrap();
    let binary = dir.path().join("quantiles");
    let built = tessera("build", &file).arg("-o").arg(&binary).output();
    assert!(built.unwrap().status.success());
    for (backend, output) in [
        ("interpreter", pipe(tessera("run", &file).arg("-"), &input)),
        ("native", pipe(&mut Command::new(&binary), &input)),
    ] {
        assert!(
            output.status.success(),
            "{backend}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let text = String::from_utf8(output.stdout).unwrap();
        let found: Vec<String> = text
            .split("⟨quantiles: ")
            .skip(1)
            .map(|part| format!("⟨quantiles: {}⟩", part.split('⟩').next().unwrap()))
            .collect();
        assert_eq!(found.len(), expected.len(), "{backend}");
        for ((found, expected), case) in found.iter().zip(&expected).zip(cases) {
            assert_eq!(found, expected, "{backend}: {}", case["xs"]);
        }
    }
}

#[test]
fn middle_of_extreme_values_does_not_overflow() {
    let median = "main(xs) : Seq Real → Real ← stats.median(xs)";
    assert_eq!(run(median, "[[-1.7e308, 1.7e308]]"), "⟨result: 0⟩");
    let largest = format!("⟨result: {}⟩", 1.7e308);
    assert_eq!(run(median, "[[1.7e308, 1.7e308]]"), largest);
    // Int extremes: 2^63 - 1 and -2^63, whose difference does not fit in Int.
    assert_eq!(
        run(
            "main(xs) : Seq Int → Real ← stats.median(xs)",
            "[[9223372036854775807, -9223372036854775808]]"
        ),
        "⟨result: 0⟩"
    );
}

#[test]
fn quantile_rejects_empty_input_and_fractions_outside_the_range() {
    let source = "main(xs, p) : Seq Real × Real → Real ← stats.quantile(xs, p)";
    for input in [
        "[[], 0.5]",
        "[[], 0]",
        "[[], 1]",
        "[[1, 2, 3], -0.001]",
        "[[1, 2, 3], 1.001]",
        "[[1, 2, 3], 2]",
        "[[1, 2, 3], -1]",
    ] {
        assert!(run(source, input).contains("out of bounds"), "{input}");
    }
}

#[test]
fn index_errors_say_what_to_write() {
    let half = run("main(xs) : Seq Real → Real ← xs[length(xs) ÷ 2]", "[[1]]");
    assert!(
        half.contains("divide whole numbers with quotient(a, b)"),
        "{half}"
    );
    for element in ["Real", "Int"] {
        let item = run(
            &format!("main(xs) : Vec {element} n → {element} ← xs[1]"),
            "1 2",
        );
        assert!(item.contains("declare the input as a Seq"), "{item}");
    }
}
