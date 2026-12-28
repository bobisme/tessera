//! The small text, sequence and number functions that ports of real code had
//! to write themselves (bn-vzas6), in the interpreter and a native build.
#[path = "support/builds.rs"]
mod builds;

use std::{fs, process::Command};

fn run(command: &mut Command) -> String {
    let output = command.output().unwrap();
    let text = String::from_utf8([output.stdout, output.stderr].concat()).unwrap();
    assert!(output.status.success(), "{text}");
    text.trim().into()
}

/// Every expression reads `xs`, which is `[4, 9, 2]`. All share one program.
fn assert_all(imports: &str, cases: &[(&str, &str)]) {
    let dir = tempfile::tempdir().unwrap();
    let mut source = format!("{imports}\n");
    let mut calls = vec![];
    for (i, (body, _)) in cases.iter().enumerate() {
        source +=
            &format!("case{i}(xs: Seq Int) → String ←\n  found ← {body}\n  f\"{{found}}\"\n\n");
        calls.push(format!("case{i}(xs)"));
    }
    source += &format!("main(xs: Seq Int) → Seq String ← [{}]\n", calls.join(", "));
    fs::write(dir.path().join("main.tes"), &source).unwrap();
    fs::write(dir.path().join("input"), "[[4, 9, 2]]").unwrap();
    let tessera = |args: &[&str]| {
        run(Command::new(env!("CARGO_BIN_EXE_tessera"))
            .current_dir(dir.path())
            .args(args))
    };
    let expected: Vec<_> = cases
        .iter()
        .map(|(_, found)| format!("{found:?}"))
        .collect();
    let expected = format!("⟨result: [{}]⟩", expected.join(", "));
    assert_eq!(tessera(&["run", "main.tes", "input"]), expected);
    for backend in builds::backends() {
        tessera(&["build", "--backend", backend, "main.tes", "-o", backend]);
        let input = fs::File::open(dir.path().join("input")).unwrap();
        let native = run(Command::new(dir.path().join(backend)).stdin(input));
        assert_eq!(native, expected);
    }
}

#[test]
fn text() {
    assert_all(
        "use std.text as text",
        &[
            (r#"text.startsWith("HTTPie/2", "HTTPie/")"#, "true"),
            (r#"text.startsWith("HTTP", "HTTPie/")"#, "false"),
            (r#"text.startsWith("é", "")"#, "true"),
            (r#"text.endsWith("naïve é", " é")"#, "true"),
            (r#"text.endsWith("e", "é")"#, "false"),
            (r#"text.contains("a, b", ", ")"#, "true"),
            (r#"text.contains("", "x")"#, "false"),
            (r#"text.removePrefix("éa.é", "é")"#, "a.é"),
            (r#"text.removeSuffix("ab.é", ".é")"#, "ab"),
            (r#"text.removeSuffix("ab", "abc")"#, "ab"),
            (
                r#"getOr(text.cut("é=b=c", "="), ("", ""))"#,
                r#"("é", "b=c")"#,
            ),
            (
                r#"getOr(text.cutLast("é=b=c", "="), ("", ""))"#,
                r#"("é=b", "c")"#,
            ),
            (
                r#"getOr(text.cutLast("ab=", "="), ("", "none"))"#,
                r#"("ab", "")"#,
            ),
            (
                r#"getOr(text.cutLast("ab", "="), ("", "none"))"#,
                r#"("", "none")"#,
            ),
            (
                r#"getOr(text.cut("ab", ""), ("", "none"))"#,
                r#"("", "ab")"#,
            ),
            (
                r#"getOr(text.cutLast("ab", ""), ("", "none"))"#,
                r#"("ab", "")"#,
            ),
            (r#"text.span(r ↦ r ≠ ';', "é&;x")"#, r#"("é&", ";x")"#),
            (r#"text.splitOn(",é,", ",")"#, r#"["", "é", ""]"#),
            (r#"text.joinWith(", ", ["a", "é", ""])"#, "a, é, "),
            (r#"text.joinWith("", ["a", "b"])"#, "ab"),
            (r#"text.replaceAll("éa", "", "-")"#, "-é-a-"),
            (r#"text.joinWith(", ", text.splitOn("a", ","))"#, "a"),
            (r#"text.replaceAll("aXbX", "X", "éX")"#, "aéXbéX"),
            (r#"text.replaceAll("aXbX", "X", "")"#, "ab"),
            (r#"text.span(r ↦ true, "ab")"#, r#"("ab", "")"#),
        ],
    );
}

#[test]
fn sequences() {
    assert_all(
        "use std.seq as seq",
        &[
            ("seq.any(x ↦ x > 8, xs)", "true"),
            ("seq.any(x ↦ x > 9, xs)", "false"),
            ("seq.all(x ↦ x > 1, xs)", "true"),
            ("seq.all(x ↦ x > 2, xs)", "false"),
            ("seq.all(x ↦ x > 2, slice(0, 0, xs))", "true"),
            ("seq.contains(9, xs)", "true"),
            ("seq.contains(\"b\", [\"a\"])", "false"),
            (
                "getOr(seq.first(xs), 0) * 10 + getOr(seq.last(xs), 0)",
                "42",
            ),
            ("getOr(seq.last(slice(0, 0, xs)), 7)", "7"),
            ("getOr(seq.find(x ↦ x > 4, xs), 0)", "9"),
            ("getOr(seq.find(x ↦ x > 9, xs), 0)", "0"),
            ("getOr(seq.min(xs), 0) * 10 + getOr(seq.max(xs), 0)", "29"),
            ("getOr(seq.max(slice(0, 0, xs)), 7)", "7"),
            ("getOr(seq.min([\"b\", \"a\"]), \"\")", "a"),
            (
                "getOr(seq.max(map(x ↦ (x, 1.5), xs)), (0, 0.0))",
                "(9, 1.5)",
            ),
            ("seq.take(2, xs)", "[4, 9]"),
            ("seq.take(5, xs)", "[4, 9, 2]"),
            ("seq.take(-1, xs)", "[]"),
            ("seq.drop(2, xs)", "[2]"),
            ("seq.drop(5, xs)", "[]"),
            ("seq.drop(-1, xs)", "[4, 9, 2]"),
            ("seq.takeWhile(x ↦ x > 2, xs)", "[4, 9]"),
            ("seq.flatMap(x ↦ [x, x + 1], xs)", "[4, 5, 9, 10, 2, 3]"),
            ("seq.flatMap(x ↦ filter(y ↦ y > 4, [x]), xs)", "[9]"),
            (
                "getOr(seq.findMap(x ↦ if x > 4 then Some(f\"{x}\") else None(), xs), \"none\")",
                "9",
            ),
            (
                "getOr(seq.findMap(x ↦ if x > 9 then Some(x) else None(), xs), 0)",
                "0",
            ),
            (
                "getOr(seq.findMap(x ↦ if 1 ÷ toF64(x - 9) < 1.0 then Some(x) else None(), xs), 0)",
                "4",
            ),
            (
                "seq.chunkBy(x ↦ x > 3, xs)",
                "[(true, [4, 9]), (false, [2])]",
            ),
            ("seq.chunkBy(x ↦ x, filter(x ↦ x > 9, xs))", "[]"),
            (
                "map(((digit, run)) ↦ (digit, fromRunes(run)), seq.chunkBy(r ↦ r ≥ '0' and r ≤ '9', toRunes(\"1.20rc3\")))",
                "[(true, \"1\"), (false, \".\"), (true, \"20\"), (false, \"rc\"), (true, \"3\")]",
            ),
            ("seq.dropWhile(x ↦ x > 2, xs)", "[2]"),
            ("seq.countWhile(x ↦ x > 0, xs)", "3"),
            ("seq.range(2, 5)", "[2, 3, 4]"),
            ("seq.range(5, 2)", "[]"),
        ],
    );
}

#[test]
fn numbers() {
    assert_all(
        "use std.math as math",
        &[
            ("math.abs(xs[0] - 9)", "5"),
            ("math.abs(-2.5)", "2.5"),
            ("1.0 ÷ (math.abs(-0.0) + 0.5)", "2"),
            ("math.sign(xs[2] - 9) * 10 + math.sign(0)", "-10"),
            ("math.sign(0.25)", "1"),
            ("math.min(xs[0], xs[2]) * 10 + math.max(xs[0], xs[2])", "24"),
            ("math.max(1.5, 2.5)", "2.5"),
            ("math.clamp(xs[1], 0, 5)", "5"),
            ("math.clamp(-1.5, 0.0, 1.0)", "0"),
            ("math.clamp(xs[0], 0, 5)", "4"),
        ],
    );
}

/// The built-in names cover some array programs, so say where the library ones are.
#[test]
fn an_array_name_used_on_other_values_names_the_library() {
    let dir = tempfile::tempdir().unwrap();
    for (source, expected) in [
        ("main(x: Int) → Int ← abs(x)", "`math.abs`"),
        ("main(x: F64) → Int ← sign(x)", "`math.sign`"),
        ("main(x: Seq Int) → Seq Int ← take(2, x)", "`seq.take`"),
    ] {
        fs::write(dir.path().join("main.tes"), source).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_tessera"))
            .current_dir(dir.path())
            .args(["check", "main.tes", "--no-lean"])
            .output()
            .unwrap();
        let text = String::from_utf8([output.stdout, output.stderr].concat()).unwrap();
        assert!(
            !output.status.success() && text.contains(expected),
            "{text}"
        );
    }
}

#[test]
fn a_long_range_takes_linear_time() {
    let dir = tempfile::tempdir().unwrap();
    let source = "use std.seq\nmain(n: Int) → Int ← length(seq.range(0, n))\n";
    fs::write(dir.path().join("main.tes"), source).unwrap();
    fs::write(dir.path().join("input"), "300000").unwrap();
    let started = std::time::Instant::now();
    let found = run(Command::new(env!("CARGO_BIN_EXE_tessera"))
        .current_dir(dir.path())
        .args(["run", "main.tes", "input"]));
    assert_eq!(found, "⟨result: 300000⟩");
    // Copying the list at each step would move 45 billion items.
    assert!(started.elapsed().as_secs() < 5, "{:?}", started.elapsed());
}

#[test]
fn options_and_maps() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let source = r##"use std.option (mapSome, andThen, orElse, okOr, toOption)
use std.collections as c
use std.text
use std.seq

type Bad ← Missing | Other(Int)

nothing() → Option Int ← None()

twice(n: Option Int) → Option Int ← mapSome(x ↦ x * 2, n)

need(n: Option Int) → Result Int Bad ←
  x ← okOr(n, Missing)?
  Ok(x + 1)

mark(key: String) → String ← f"{key}!"

main(n: Int) → Seq String ←
  half ← x ↦ if x > 2 then Some(quotient(x, 2)) else None()
  table ← c.mapFromEntries([("a", n), ("b", 2)])
  [
    f"{twice(Some(n)) = Some(10)}{twice(None()) = None()}",
    f"{andThen(half, Some(n)) = Some(2)}{andThen(half, nothing()) = None()}{(Some(n) → andThen(half)) = Some(2)}",
    f"{orElse(nothing(), Some(n)) = Some(n)}{orElse(Some(1), Some(n)) = Some(1)}",
    f"{need(None()) = Err(Missing)}{need(Some(n)) = Ok(6)}",
    f"{toOption(text.parseInt("7")) = Some(7)}{toOption(text.parseInt("x")) = None()}",
    f"{c.mapEntries(c.mapValues(v ↦ v * 10, table)) = [("a", 50), ("b", 20)]}",
    f"{c.mapEntries(c.mapKeys(mark, table)) = [("a!", 5), ("b!", 2)]}",
    f"{c.mapEntries(c.mapKeys(_ ↦ 1, table)) = [(1, 2)]}"
  ]
"##;
    fs::write(dir.join("main.tes"), source).unwrap();
    fs::write(dir.join("input"), "5").unwrap();
    let tessera = |args: &[&str]| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_tessera"));
        run(command.current_dir(dir).args(args))
    };
    let found = tessera(&["run", "main.tes", "input"]);
    assert!(
        found.contains("true") && !found.contains("false"),
        "{found}"
    );
    for backend in builds::backends() {
        tessera(&["build", "--backend", backend, "main.tes", "-o", backend]);
        let input = fs::File::open(dir.join("input")).unwrap();
        let native = run(Command::new(dir.join(backend)).stdin(input));
        assert_eq!(native, found);
    }

    // An unknown name says which module has it.
    fs::write(
        dir.join("main.tes"),
        "main(n: Int) → Int ← getOr(orElse(Some(n), None()), 0)\n",
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .current_dir(dir)
        .args(["run", "main.tes", "input"])
        .output()
        .unwrap();
    let text = String::from_utf8([output.stdout, output.stderr].concat()).unwrap();
    assert!(text.contains("use std.option (orElse)"), "{text}");
}
