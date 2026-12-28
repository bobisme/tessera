//! Reductions, elementwise arithmetic and `std.stats` on `Seq`, which text and
//! collection functions produce, agree with the same operations on `Vec`.

#[path = "support/builds.rs"]
mod builds;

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
    for backend in builds::backends() {
        let binary = dir.path().join(backend);
        ok(tessera(&["build", "--backend", backend], &file)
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
                "use std.stats (stddev)\n\nmain(xs: Vec F64 n) → F64 ← stddev(xs)\n",
                &reals.replace(',', ""),
            );
            let stddev = mean
                .strip_prefix("⟨result: ")
                .and_then(|rest| rest.strip_suffix('⟩'))
                .unwrap();
            assert!(records[0].ends_with(&format!("stddev: {stddev}")), "{mean}");
        }
    }
}

#[test]
fn empty_and_failing_sequences_behave_like_vectors() {
    for (body, element, input, expected) in [
        ("sum(xs)", "F64", "[[]]", "⟨result: 0⟩"),
        ("product(xs)", "I64", "[[]]", "⟨result: 1⟩"),
        ("sum(xs)", "F64", "[[-0.0]]", "⟨result: 0⟩"),
        (
            "sum(xs)",
            "I64",
            "[[9223372036854775807, 1, -1]]",
            "⟨result: 9223372036854775807⟩",
        ),
        (
            "sum(xs)",
            "I64",
            "[[9223372036854775807, 1]]",
            "sum overflow",
        ),
        (
            "product(xs)",
            "F64",
            "[[1e200, 1e200]]",
            "product overflow at logical index 1",
        ),
    ] {
        let source = format!("main(xs: Seq {element}) → {element} ← {body}\n");
        assert_eq!(run(&source, input), expected, "{body} {input}");
    }
    let mean = "use std.stats (mean)\n\nmain(xs: Seq F64) → F64 ← mean(xs)\n";
    assert_eq!(run(mean, "[[]]"), "division by zero");
    let add = "main(xs: Seq I64, ys: Seq I64) → Seq I64 ← xs + ys\n";
    assert_eq!(run(add, "[[1, 2], [3, 4]]"), "⟨result: [4, 6]⟩");
    assert_eq!(
        run(add, "[[1, 2], [3]]"),
        "elementwise arithmetic needs equal lengths, got 2 and 1"
    );
}

#[test]
fn wrong_elements_are_reported_at_the_callers_line() {
    let output = run(
        "use std.stats\n\naverage(xs) ← stats.mean(xs)\n\nmain(words: Seq String) → F64 ←\n  average(words)\n",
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
    let source = "main(x: F64) → F64 ← sqrt(x)\n";
    assert_eq!(run(source, "2"), "⟨result: 1.4142135623730951⟩");
    assert_eq!(run(source, "-1"), "sqrt of a negative number");
    let output = run("main(n: Int) → F64 ← sqrt(n)\n", "4");
    assert_eq!(
        output,
        "main.tes:line 1: sqrt needs an F64 or F32, got Int; use toF64"
    );
}

/// `sum` adds every cell of a matrix and `length` counts its rows, so their
/// quotient is no mean (bn-318up). Another input selects the scalar evaluator.
#[test]
fn statistics_refuse_a_matrix() {
    for function in ["mean", "variance", "stddev"] {
        for element in ["Int", "F64", "F32"] {
            let result = if element == "F32" { "F32" } else { "F64" };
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
    let output = run("main(x: Seq Int) → Int ← vectorOnly(x)\n", "[[1]]");
    assert!(output.contains("unknown name 'vectorOnly'"), "{output}");
    let own = "vectorOnly(x: Int) → Int ← x + 1\n\nmain(x: Int) → Int ← vectorOnly(x)\n";
    assert_eq!(run(own, "1"), "⟨result: 2⟩");
}

/// Another input selects the scalar evaluator, which must accept the element
/// types that `std.stats` documents and give the same numbers (bn-yz7qo).
#[test]
fn statistics_of_every_number_type() {
    for (function, element, result) in [
        ("mean", "F32", "F32"),
        ("variance", "F32", "F32"),
        ("stddev", "F32", "F32"),
        ("mean", "Int", "F64"),
        ("variance", "Int", "F64"),
        ("variance", "F64", "F64"),
    ] {
        let program =
            |entry| format!("use std.stats ({function})\n\n{entry} → {result} ← {function}(x)\n");
        let array = program(format!("main(x) : Vec {element} n"));
        for (numbers, array_input) in [("[3, 1, 4, 1, 5, 9, 2]", "3 1 4 1 5 9 2"), ("[7]", "7")] {
            let expected = run(&array, array_input);
            assert!(expected.starts_with("⟨result: "), "{array}{expected}");
            for (inputs, extra) in [
                (format!("main(x, s) : Vec {element} n × String"), ", \"s\""),
                (format!("main(x) : Seq {element}"), ""),
            ] {
                let source = program(inputs);
                let output = run(&source, &format!("[{numbers}{extra}]"));
                assert_eq!(output, expected, "{source}");
            }
        }
    }
}

/// Only `length` itself takes F32 from the other operand, as a literal does.
#[test]
fn a_length_divides_an_f32_and_another_int_does_not() {
    for (body, expected) in [
        ("sum(x) ÷ length(x)", "⟨result: 2.5⟩"),
        ("length(x) × sum(x)", "⟨result: 40⟩"),
        ("sum(x ÷ length(x))", "⟨result: 2.5⟩"),
        ("sum(x) ÷ toF32(length(x) - 1)", "⟨result: 3.3333333⟩"),
        (
            "sum(x) ÷ (length(x) - 1)",
            "main.tes:line 1: cannot mix typed F32 with Int; use an explicit numeric conversion",
        ),
        (
            "sum(x) ÷ k",
            "main.tes:line 1: cannot mix typed F32 with Int; use an explicit numeric conversion",
        ),
    ] {
        let source = format!("main(x: Seq F32, k: Int) → F32 ← {body}\n");
        assert_eq!(run(&source, "[[1, 2, 3, 4], 2]"), expected, "{body}");
    }
}

/// An Int array widens beside F64 as an Int sequence does, if the shapes fit.
#[test]
fn arrays_of_int_and_real_combine() {
    for (types, input, expected) in [
        (
            "Vec Int n × Vec F64 n × String → Vec F64 n",
            "[[1, 2], [0.5, 4], \"s\"]",
            "⟨result: [1.5, 6]⟩",
        ),
        (
            "Matrix Int a b × Vec F64 b × String → Matrix F64 a b",
            "[[[1, 2], [3, 4]], [0.5, 1], \"s\"]",
            "⟨result: [[1.5, 3], [3.5, 5]]⟩",
        ),
        (
            "Vec Int n × F64 × String → Vec F64 n",
            "[[1, 2], 0.5, \"s\"]",
            "⟨result: [1.5, 2.5]⟩",
        ),
        (
            "Vec Int 3 × Vec F64 2 × String → Vec F64 3",
            "[[1, 2, 3], [0.5, 1], \"s\"]",
            "main.tes:line 1: expected result: Vec F64 3, inferred result: Vec F64 2",
        ),
    ] {
        let items = if types.starts_with("Matrix") {
            "map(i ↦ map(toF64, x[i]), 0..<length(x))"
        } else {
            "map(toF64, x)"
        };
        let source = format!("main(x, y, s) : {types} ← stack({items}) + y\n");
        assert_eq!(run(&source, input), expected, "{types}");
        // The message names this conversion.
        let mixed = run(&source.replace(&format!("stack({items})"), "x"), input);
        assert!(
            mixed.contains("cannot") && !mixed.contains("result"),
            "{mixed}"
        );
    }
}
