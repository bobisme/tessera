//! Match arms that name text, runes and lists, at any depth of a pattern.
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

fn refused_arms(parameter: &str, arms: &[&str]) -> String {
    let arms = arms.join("\n    ");
    refused(&format!(
        "f(x: {parameter}) → Int ←\n  match x\n    {arms}\nmain(x: {parameter}) → Int ← f(x)\n"
    ))
}

#[test]
fn text_and_runes() {
    assert_result(
        "f(s: Option String, n: Int) → Int ←\n  match (s, n)\n    (Some(\"--by\"), _) → 1\n    (Some(\"sum\"), 3) → 2\n    (Some(x), _) if length(x) = 1 → 3\n    (Some(_), _) → 4\n    (None, _) → 5\nmain(xs: Seq String) → Seq Int ← map(s ↦ f(Some(s), length(s)), xs)\n",
        r#"[["--by", "sum", "x", "", "--b"]]"#,
        "[1, 2, 3, 4, 4]",
    );
    assert_result(
        "f(c: Rune) → Int ←\n  match c\n    'a'..'z' → 1\n    '0'..'9' → 2\n    'é' → 3\n    _ → 0\nmain(xs: Seq String) → Seq (Seq Int) ← map(s ↦ map(f, toRunes(s)), xs)\n",
        r#"[["az09", "`{/:é"]]"#,
        "[[1, 1, 2, 2], [0, 0, 0, 0, 3]]",
    );
}

#[test]
fn lists() {
    assert_result(
        "f(xs: Seq Int) → Int ←\n  match xs\n    [] → 0\n    [a] → a\n    [a, b] if a > b → a - b\n    [1, b, ..] → b * 100\n    [a, ..rest] → a + sum(rest)\nmain(xss: Seq (Seq Int)) → Seq Int ← map(f, xss)\n",
        "[[[], [7], [5, 3], [3, 5], [1, 2], [1, 2, 3], [4, 5, 6]]]",
        "[0, 7, 2, 8, 200, 200, 15]",
    );
    assert_result(
        "f(xs: Seq String) → Seq String ←\n  match xs\n    [\"add\", x, ..] → [x]\n    [a, b, ..rest] if length(rest) > 0 → [rest[0], b, a]\n    [_, ..rest] → rest\n    all → all\nmain(xss: Seq (Seq String)) → Seq (Seq String) ← map(f, xss)\n",
        r#"[[[], ["add", "q", "r"], ["add"], ["x", "y", "z"], ["x", "y"]]]"#,
        r#"[[], ["q"], [], ["z", "y", "x"], ["y"]]"#,
    );
}

#[test]
fn an_array_of_known_length() {
    assert_result(
        "f(xs: Vec Int 2) → Int ←\n  match xs\n    [3, b] → b * 9\n    [a, b] → a + b\nmain(u: Int) → Seq Int ← [f([u, 2]), f([2, u])]\n",
        "3",
        "[18, 5]",
    );
}

#[test]
fn patterns_inside_lists() {
    assert_result(
        "type Shape ← Dot | Line(Seq Int)\nf(xs: Seq (Option Shape)) → Int ←\n  match xs\n    [Some(Line([a, b])), None, ..] → a + b\n    [Some(Dot), None] → 1\n    [Some(Line(ys)), ..] → sum(ys)\n    _ → 0\nmain(n: Int) → Seq Int ← [f([Some(Line([n, 2])), None]), f([Some(Dot), None]), f([Some(Dot), Some(Dot)]), f([Some(Line([n, n, n]))]), f([])]\n",
        "3",
        "[5, 1, 0, 9, 0]",
    );
    assert_result(
        "f(xs: Seq (String, Int)) → Int ←\n  match xs\n    [(\"a\", n), ..] → n\n    [(_, 5..6), (k, m)] → m + length(k)\n    _ → -1\nmain(n: Int) → Seq Int ← [f([(\"a\", n)]), f([(\"b\", 5), (\"zz\", n)]), f([(\"b\", 4), (\"zz\", n)]), f([])]\n",
        "3",
        "[3, 5, -1, -1]",
    );
    assert_result(
        "f(r: Result (Seq String) String) → String ←\n  match r\n    Ok([a, ..rest]) if length(rest) > 0 → rest[0]\n    Ok([a]) → a\n    Ok(_) → \"none\"\n    Err(\"x\") → \"known\"\n    Err(m) → m\nmain(n: Int) → Seq String ← [f(Ok([\"p\", \"q\"])), f(Ok([\"p\"])), f(Ok([])), f(Err(\"x\")), f(Err(\"yy\"))]\n",
        "3",
        r#"["q", "p", "none", "known", "yy"]"#,
    );
}

/// The guard of an arm must not run, or fail, for a list of another length.
#[test]
fn a_guard_waits_for_the_pattern() {
    assert_result(
        "f(xs: Seq Int) → Int ←\n  match xs\n    [2, b] if quotient(6, b) = 2 → 1\n    [a, ..] if xs[a] = 0 → 2\n    _ → 0\nmain(xss: Seq (Seq Int)) → Seq Int ← map(f, xss)\n",
        "[[[], [1, 0], [2, 3], [1, 5]]]",
        "[0, 2, 1, 0]",
    );
}

#[test]
fn arms_must_cover_every_value() {
    for (parameter, arms, missing) in [
        ("String", &["\"a\" → 1"][..], "_"),
        ("Rune", &["'\\u{0}'..'y' → 1", "'{' → 2"], "'z'"),
        ("Seq Int", &["[] → 1", "[x] → 1"], "[_, _, ..]"),
        ("Seq Int", &["[_, ..] → 1"], "[]"),
        ("Seq Bool", &["[] → 1", "[true, ..] → 1"], "[false]"),
        ("Option String", &["None → 1", "Some(\"a\") → 1"], "Some(_)"),
        ("Seq Int", &["[] → 1", "[x, ..] if x > 0 → 1"], "[_, ..]"),
    ] {
        let message = refused_arms(parameter, arms);
        assert!(
            message.contains(&format!("non-exhaustive match; missing {missing}")),
            "{parameter} {arms:?}: {message}"
        );
    }
}

#[test]
fn mistakes_are_explained() {
    for (parameter, arms, expected) in [
        (
            "String",
            &["\"a\" → 1", "\"a\" → 2", "_ → 3"][..],
            "line 4: unreachable match arm",
        ),
        (
            "Seq Int",
            &["[_, ..] → 1", "[1, 2] → 2", "_ → 3"],
            "line 4: unreachable match arm",
        ),
        (
            "Seq Int",
            &["[.., 1] → 1", "_ → 3"],
            "'..' must come last in a list pattern",
        ),
        (
            "Seq Int",
            &["[x, ..x] → 1", "_ → 3"],
            "repeated pattern binder 'x'",
        ),
        (
            "Rune",
            &["'z'..'a' → 1", "_ → 3"],
            "expected an ascending pattern range",
        ),
        (
            "String",
            &["f\"a\" → 1", "_ → 3"],
            "a pattern needs fixed text",
        ),
        ("Int", &["\"a\" → 1", "_ → 3"], "got Int and String"),
        (
            "String",
            &["[] → 1", "_ → 3"],
            "pattern does not match subject type String",
        ),
    ] {
        let message = refused_arms(parameter, arms);
        assert!(
            message.contains(expected),
            "{parameter} {arms:?}: {message}"
        );
    }
}

/// Mutation testing changes what the source says, not how a pattern is tested.
#[test]
fn only_written_operators_are_mutated() {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("main.tes");
    fs::write(
        &entry,
        "f(xs: Seq String) → Int ←\n  match xs\n    [\"add\", x, ..] if length(x) = 1 → 1\n    _ → 0\n\ntest f\n  \"one\": [\"add\", \"q\"] ⇒ 1\n  \"none\": [] ⇒ 0\n",
    )
    .unwrap();
    let (_, report) = cli("test", &entry, &["--mutate"]);
    assert!(
        report.contains("mutation: 1 killed; 0 surviving"),
        "{report}"
    );
}

#[test]
fn alternatives() {
    for (body, input, expected) in [
        (
            "f(x: String) → Int ← match x\n  \"true\" | \"false\" | \"null\" → 1\n  _ → 2\nmain(x: Int) → Int ← f(\"null\") * 100 + f(\"true\") * 10 + f(\"no\")",
            "0",
            "112",
        ),
        (
            "f(x: Int) → Int ← match x\n  1 | 3 | 5..9 → 1\n  _ if x > 90 → 3\n  _ → 2\nmain(x: Int) → Int ← f(1) * 1000 + f(7) * 100 + f(x) * 10 + f(99)",
            "4",
            "1123",
        ),
        // At any depth, with names bound outside the alternatives.
        (
            "f(x: Option (Int, String)) → Int ← match x\n  Some((n, \"a\" | \"b\")) → n\n  None | Some((0 | 1, _)) → 50\n  Some(_) → 60\nmain(x: Int) → Int ← f(Some((x, \"b\"))) * 1000000 + f(Some((x, \"c\"))) * 10000 + f(Some((1, \"c\"))) * 100 + f(None())",
            "4",
            "4605050",
        ),
        (
            "type Shape ← Circle(Int) | Square(Int) | Dot\nf(xs: Seq Shape) → Int ← match xs\n  [] | [Dot] → 1\n  [Circle(_) | Square(1..5), ..rest] → 10 + f2(rest)\n  _ → 3\nf2(xs: Seq Shape) → Int ← length(xs)\nmain(x: Int) → Int ← f([Square(x), Dot]) * 10000 + f([Square(9)]) * 100 + f([Dot])",
            "4",
            "110301",
        ),
        // Parentheses group, and every case is covered without a last `_`.
        (
            "type Color ← Red | Green | Blue\nf(x: Color, y: Bool) → Int ← match (x, y)\n  ((Red | Green), true) → 1\n  (Blue, _) | (_, false) → 2\nmain(x: Int) → Int ← f(Green, x > 1) * 100 + f(Red, false) * 10 + f(Blue, true)",
            "4",
            "122",
        ),
    ] {
        assert_result(&format!("{body}\n"), input, expected);
    }
}

#[test]
fn mistakes_in_alternatives_are_explained() {
    for (parameter, arms, expected) in [
        (
            "Option Int",
            &["Some(n) | None → 1"][..],
            "cannot bind names; use '_' or write an arm for each",
        ),
        (
            "Int",
            &["1 | 2 | 1 → 1", "_ → 2"],
            "an alternative of this arm can never match",
        ),
        (
            "Int",
            &["1..5 → 1", "2 | 7 → 1", "_ → 2"],
            "an alternative of this arm can never match",
        ),
        (
            "(Int, String)",
            &["(_, \"a\" | \"b\" | \"a\") → 1", "_ → 2"],
            "an alternative of this arm can never match",
        ),
        (
            "Int",
            &["1 | 2 → 1", "2 | 1 → 3", "_ → 2"],
            "unreachable match arm",
        ),
        ("Bool", &["true | \"a\" → 1", "_ → 2"], "String"),
        (
            "Option Int",
            &["None | Some(0) → 1", "Some(1..9) → 2"],
            "non-exhaustive match; missing Some(",
        ),
        ("Int", &["1 | → 1", "_ → 2"], "expected a name, found '→'"),
    ] {
        let message = refused_arms(parameter, arms);
        assert!(message.contains(expected), "{arms:?}: {message}");
    }
}

#[test]
fn a_number_in_a_function_without_types_is_explained() {
    let message = refused("up(xs) ← xs + 1\n");
    let expected = "line 1: the number 1 needs a function with declared types";
    assert!(message.contains(expected), "{message}");
}
