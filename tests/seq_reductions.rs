//! Reductions, elementwise arithmetic and `std.stats` on `Seq`, which text and
//! collection functions produce, agree with the same operations on `Vec`.

use std::{
    io::Write,
    path::Path,
    process::{Command, Output, Stdio},
};

fn pipe(mut command: Command, input: &str) -> Output {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
    child.wait_with_output().unwrap()
}

fn tessera(args: &[&str], file: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_tessera"));
    command.args(args).arg(file);
    command
}

fn ok(output: Output) -> String {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().into()
}

/// What `run` prints for `source`, on either stream.
fn run(source: &str, input: &str) -> String {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("main.tes");
    std::fs::write(&file, source).unwrap();
    let mut command = tessera(&["run"], &file);
    command.arg("-");
    let output = pipe(command, input);
    let text = String::from_utf8([output.stdout, output.stderr].concat()).unwrap();
    text.trim()
        .replace(&format!("{}/", dir.path().display()), "")
}

#[test]
fn sequences_match_vectors_and_native_code() {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/seq-reductions.tes");
    ok(tessera(&["check", "--no-lean"], &file).output().unwrap());
    let dir = tempfile::tempdir().unwrap();
    let binary = dir.path().join("reductions");
    ok(tessera(&["build"], &file)
        .arg("-o")
        .arg(&binary)
        .output()
        .unwrap());
    for reals in [
        "0.1, 0.2, 0.3, 1e10, 7",
        "2.5",
        "-1e-300, 3e200, -7.25, 1e16, 1, -1e16",
    ] {
        let input = format!("[[{reals}], [{reals}], [3, 1, 4, 1, 5]]");
        let mut command = tessera(&["run"], &file);
        command.arg("-");
        let output = pipe(command, &input);
        if !output.status.success() {
            // Squaring 3e200 overflows, in native code too.
            let native = pipe(Command::new(&binary), &input);
            assert!(!native.status.success());
            let error = String::from_utf8(output.stderr).unwrap();
            let native = String::from_utf8(native.stderr).unwrap();
            assert!(native.contains(error.trim()), "{error}{native}");
            continue;
        }
        let output = ok(output);
        let native = ok(pipe(Command::new(&binary), &input));
        assert_eq!(output, native);
        // The same helper on a Seq and on a Vec prints the same record.
        let records: Vec<&str> = output
            .split('⟨')
            .filter(|part| part.starts_with("sum:"))
            .map(|part| part.split('⟩').next().unwrap())
            .collect();
        assert_eq!(records.len(), 2, "{output}");
        assert_eq!(records[0], records[1], "{reals}");
        assert!(output.contains("(14, 60, 2.8, 1.6)"), "{output}");
        assert!(output.contains("[12, 2, 20, 2, 30]"), "{output}");

        // And matches the array frontend, which runs different code.
        let mean = run(
            "use std.stats (stddev)\n\nmain(xs) : Vec Real n → Real ← stddev(xs)\n",
            &reals.replace(',', ""),
        );
        let stddev = mean
            .strip_prefix("⟨result: ")
            .and_then(|rest| rest.strip_suffix('⟩'))
            .unwrap();
        assert!(records[0].ends_with(&format!("stddev: {stddev}")), "{mean}");
    }
}

#[test]
fn empty_and_failing_sequences_behave_like_vectors() {
    for (body, element, input, expected) in [
        ("sum(xs)", "Real", "[[]]", "⟨result: 0⟩"),
        ("product(xs)", "Int", "[[]]", "⟨result: 1⟩"),
        ("sum(xs)", "Real", "[[-0.0]]", "⟨result: 0⟩"),
        (
            "sum(xs)",
            "Int",
            "[[9223372036854775807, 1, -1]]",
            "sum overflow at logical index 1",
        ),
        (
            "product(xs)",
            "Real",
            "[[1e200, 1e200]]",
            "product overflow at logical index 1",
        ),
    ] {
        let source = format!("main(xs) : Seq {element} → {element} ← {body}\n");
        assert_eq!(run(&source, input), expected, "{body} {input}");
    }
    let mean = "use std.stats (mean)\n\nmain(xs) : Seq Real → Real ← mean(xs)\n";
    assert_eq!(run(mean, "[[]]"), "division by zero");
    let add = "main(xs, ys) : Seq Int × Seq Int → Seq Int ← xs + ys\n";
    assert_eq!(run(add, "[[1, 2], [3, 4]]"), "⟨result: [4, 6]⟩");
    assert_eq!(
        run(add, "[[1, 2], [3]]"),
        "elementwise arithmetic needs equal lengths, got 2 and 1"
    );
}

#[test]
fn wrong_elements_are_reported_at_the_callers_line() {
    let output = run(
        "use std.stats as stats\n\naverage(xs) ← stats.mean(xs)\n\nmain(words) : Seq String → Real ←\n  average(words)\n",
        "[[\"a\"]]",
    );
    assert!(
        output.starts_with("main.tes:line 3: sum needs a Seq or Vec of numbers, got Seq String"),
        "{output}"
    );
    assert!(output.contains("reported by tessera-std:"), "{output}");
    assert!(output.ends_with("called from main.tes:line 6"), "{output}");
}

#[test]
fn square_roots_of_numbers() {
    let source = "main(x) : Real → Real ← sqrt(x)\n";
    assert_eq!(run(source, "2"), "⟨result: 1.4142135623730951⟩");
    assert_eq!(run(source, "-1"), "sqrt of a negative number");
    let output = run("main(n) : Int → Real ← sqrt(n)\n", "4");
    assert_eq!(
        output,
        "main.tes:line 1: sqrt needs a Real or F32, got Int; use toReal"
    );
}

/// `sum` adds every cell of a matrix and `length` counts its rows, so their
/// quotient is no mean (bn-318up). Another input selects the scalar evaluator.
#[test]
fn statistics_refuse_a_matrix() {
    for function in ["mean", "variance", "stddev"] {
        for element in ["Int", "Real", "F32"] {
            let result = if element == "F32" { "F32" } else { "Real" };
            for (shape, input) in [
                (format!("Matrix {element} m n"), "[[1, 2, 3], [4, 5, 6]]"),
                (format!("Matrix {element} 2 3"), "[[1, 2, 3], [4, 5, 6]]"),
                (format!("Array {element} [a,b,c]"), "[[[1, 2], [3, 4]]]"),
            ] {
                for (entry, input) in [
                    (format!("main(x) : {shape}"), format!("[{input}]")),
                    (
                        format!("main(x, s) : {shape} × String"),
                        format!("[{input}, \"s\"]"),
                    ),
                ] {
                    let source = format!(
                        "use std.stats ({function})\n\n{entry} → {result} ← {function}(x)\n"
                    );
                    let output = run(&source, &input);
                    assert!(
                        output.contains("std.stats needs a Vec or Seq of numbers, got "),
                        "{source}{output}"
                    );
                }
            }
        }
    }
    // The primitive behind it is not a name programs can use.
    let output = run("main(x) : Seq Int → Int ← vectorOnly(x)\n", "[[1]]");
    assert!(output.contains("unknown name 'vectorOnly'"), "{output}");
    let own = "vectorOnly(x) : Int → Int ← x + 1\n\nmain(x) : Int → Int ← vectorOnly(x)\n";
    assert_eq!(run(own, "1"), "⟨result: 2⟩");
}
