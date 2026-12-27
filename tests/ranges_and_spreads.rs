//! `a..<b`, `a..=b` and `[..xs, x]` are calls of `std.seq` (bn-1iw7l,
//! bn-35s9c).
use std::{fs, path::Path, process::Command};

#[cfg(all(
    feature = "native-cranelift",
    target_os = "linux",
    target_arch = "x86_64",
    target_env = "gnu"
))]
#[path = "support/packaged.rs"]
mod packaged;

fn tessera(dir: &Path, args: &[&str]) -> (bool, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    let text = String::from_utf8([output.stdout, output.stderr].concat()).unwrap();
    // Diagnostics give the whole path.
    let text = text.replace(&format!("{}/", dir.display()), "");
    (output.status.success(), text)
}

fn run(source: &str, input: &str) -> (bool, String) {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("p.tes"), source).unwrap();
    fs::write(dir.path().join("in"), input).unwrap();
    tessera(dir.path(), &["run", "p.tes", "in"])
}

/// The result of an expression over `n = 4`.
fn value(kind: &str, expression: &str) -> String {
    let (ok, text) = run(&format!("main(n: Int) → {kind} ← {expression}\n"), "4");
    assert!(ok, "{expression}: {text}");
    let text = text.trim().strip_prefix("⟨result: ").unwrap();
    text.strip_suffix('⟩').unwrap().into()
}

#[test]
fn ranges_have_these_values() {
    let last = i64::MAX;
    let first = i64::MIN;
    for (expression, expected) in [
        ("0..<n", "[0, 1, 2, 3]".to_owned()),
        ("0..=n", "[0, 1, 2, 3, 4]".into()),
        ("n..<n", "[]".into()),
        ("n..=n", "[4]".into()),
        ("n..<0", "[]".into()),
        ("n..=0", "[]".into()),
        ("n..=3", "[]".into()),
        ("-1..<1", "[-1, 0]".into()),
        // Arithmetic binds tighter and the pipeline looser.
        ("n - 2..=n + 1", "[2, 3, 4, 5]".into()),
        ("0..<n → map(i ↦ i × 2)", "[0, 2, 4, 6]".into()),
        ("(0..<n)", "[0, 1, 2, 3]".into()),
        // The largest Int is a valid end.
        (
            &format!("{}..={last}", last - 1),
            format!("[{}, {last}]", last - 1),
        ),
        (&format!("{last}..={last}"), format!("[{last}]")),
        (&format!("{last}..<{last}"), "[]".into()),
        (&format!("{last}..={first}"), "[]".into()),
        (&format!("{first}..={first}"), format!("[{first}]")),
        (&format!("{first}..<{}", first + 1), format!("[{first}]")),
    ] {
        assert_eq!(value("Seq Int", expression), expected, "{expression}");
    }
    assert_eq!(value("Int", "sum(1..=n)"), "10");
    assert_eq!(value("Bool", "0..<n = 0..=n - 1"), "true");
}

#[test]
fn lists_take_sequences_at_any_place() {
    for (expression, expected) in [
        ("[..[n]]", "[4]"),
        ("[..[n], 1]", "[4, 1]"),
        ("[1, ..[n]]", "[1, 4]"),
        ("[..[n], ..[5, 6], ..[]]", "[4, 5, 6]"),
        ("[1, 2, ..[n], 3, 5, ..[6], 7,]", "[1, 2, 4, 3, 5, 6, 7]"),
        ("[..0..<3]", "[0, 1, 2]"),
        ("[9, ..0..<2, ..1..=n - 2, 9]", "[9, 0, 1, 1, 2, 9]"),
        ("[..[1, ..[2, ..[3]]], n]", "[1, 2, 3, 4]"),
        ("[..if n > 3 then [1] else [2], 0]", "[1, 0]"),
    ] {
        assert_eq!(value("Seq Int", expression), expected, "{expression}");
    }
    let nested = value("Seq (Seq Int)", "[[..[n]], ..[[1]], []]");
    assert_eq!(nested, "[[4], [1], []]");
}

const PROGRAM: &str = r#"type Item ← ⟨start: Int ∥ stop: Int⟩

years(s: Item) → Seq Int ← s.start..=s.stop

middle(xs: Seq Int) → Seq Int ← match xs
  [a, ..rest] → [..rest, a]
  _ → [..xs]

kind(r: Rune) → Int ← match r
  'a'..'z' → sum(0..<3)
  _ → 0

main(xs: Seq Int, a: Int, b: Int) → (Seq (Seq Int), String, Int) ←
  all ← [
    ..xs,   # the first
    a,
    ..a
      ..<b,
    ..a..=b
  ]
  ([all, years(⟨start: a ∥ stop: b⟩), middle(xs), all → map(i ↦ i × 2)], f"{sum(a..=b)}", kind('b'))
"#;

const INPUTS: [&str; 4] = [
    "[[7,8],2,4]",
    "[[],4,2]",
    "[[1],9223372036854775806,9223372036854775807]",
    "[[1,2,3],0,0]",
];

#[test]
fn lists_and_ranges_span_lines() {
    let (ok, text) = run(PROGRAM, INPUTS[0]);
    assert!(ok, "{text}");
    let all = "[7, 8, 2, 2, 3, 2, 3, 4]";
    let doubled = "[14, 16, 4, 4, 6, 4, 6, 8]";
    let lists = format!("[{all}, [2, 3, 4], [8, 7], {doubled}]");
    assert_eq!(text.trim(), format!("⟨result: ({lists}, \"9\", 3)⟩"));
}

#[test]
fn expressions_continue_over_lines() {
    for (body, expected) in [
        ("sum(0..<n) +\n    1", "7"),
        ("sum(0..<n)\n    + 1", "7"),
        ("sum(\n    0..<n)", "6"),
        ("0\n    ..<n\n    → sum", "6"),
        ("0..<\n    n → sum", "6"),
    ] {
        let source = format!("main(n: Int) → Int ←\n  x ← {body}\n  x\n");
        let (ok, text) = run(&source, "4");
        assert!(ok, "{body}: {text}");
        assert_eq!(text.trim(), format!("⟨result: {expected}⟩"), "{body}");
    }
}

#[test]
fn stock_builds_agree() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("p.tes"), PROGRAM).unwrap();
    let (ok, text) = tessera(
        dir.path(),
        &["build", "--backend", "rust", "p.tes", "-o", "p"],
    );
    assert!(ok, "{text}");
    for input in INPUTS {
        let mut built = Command::new(dir.path().join("p"));
        let file = dir.path().join("in");
        fs::write(&file, input).unwrap();
        let output = built
            .stdin(fs::File::open(&file).unwrap())
            .output()
            .unwrap();
        let (ok, expected) = tessera(dir.path(), &["run", "p.tes", "in"]);
        // Twice the largest I64 needs more than 64 bits, which only `run` has.
        if input.contains("9223372036854775807") {
            assert!(
                ok && expected.contains("18446744073709551614"),
                "{expected}"
            );
            let error = String::from_utf8(output.stderr).unwrap();
            assert!(
                error.contains("this Int needs more than 64 bits"),
                "{error}"
            );
            continue;
        }
        assert_eq!(output.status.success(), ok, "{input}: {output:?}");
        if ok {
            assert_eq!(String::from_utf8(output.stdout).unwrap(), expected);
        }
    }
}

#[test]
fn the_functions_of_a_file_do_not_take_their_place() {
    let source = "range(a, b) ← 0
append(a, b) ← 0
copied(a) ← 0
rangeThrough(a, b) ← 0
main(n: Int) → Seq Int ←
  range ← 1
  append ← 2
  [..range..=append, ..0..<n, range(0, 0)]
";
    // The last item uses the local value, so it is refused in the user's words.
    let (ok, text) = run(source, "4");
    assert!(!ok, "{text}");
    let (ok, text) = run(&source.replace(", range(0, 0)]", "]"), "3");
    assert!(ok, "{text}");
    assert_eq!(text.trim(), "⟨result: [1, 2, 0, 1, 2]⟩");
}

#[test]
fn they_equal_the_functions_of_std_seq() {
    let imports = "use std.seq (range, append)\n";
    for (short, long) in [
        ("0..<n", "range(0, n)"),
        ("[..0..<n, n]", "append(range(0, n), [n])"),
        ("[n, ..[1], 2]", "append(append([n], [1]), [2])"),
        // Failures, and which of two comes first.
        (
            "-9223372036854775808..<9223372036854775807",
            "range(-9223372036854775808, 9223372036854775807)",
        ),
        (
            "quotient(1, n - 4)..<[1][n]",
            "range(quotient(1, n - 4), [1][n])",
        ),
        (
            "[1][n]..<quotient(1, n - 4)",
            "range([1][n], quotient(1, n - 4))",
        ),
        (
            "[..[quotient(1, n - 4)], [1][n]]",
            "append([quotient(1, n - 4)], [[1][n]])",
        ),
        (
            "[[1][n], ..[quotient(1, n - 4)]]",
            "append([[1][n]], [quotient(1, n - 4)])",
        ),
        ("\"a\"..<n", "range(\"a\", n)"),
    ] {
        let run = |e: &str| run(&format!("{imports}main(n: Int) → Seq Int ← {e}\n"), "4");
        assert_eq!(run(short), run(long), "{short}");
    }
}

/// They have no short form, so they must stop before their list is made.
#[test]
fn wide_ranges_beyond_64_bits_stop_at_once() {
    let last = "(n + 9223372036854775803)";
    for expression in [
        "length(-9223372036854775808..<9223372036854775807)".into(),
        format!("length(0..<{last} × 4)"),
        format!("length({last}..<{last} + 100000000)"),
        format!("sum({last} × 8..<{last} × 9)"),
    ] {
        let output = run(&format!("main(n: Int) → Int ← {expression}\n"), "4");
        let output = format!("{output:?}");
        assert!(
            output.contains("at most 4194304 items"),
            "{expression}: {output}"
        );
    }
    // Each part is allowed, and together they are too long.
    for expression in [
        "length([..0..<60000000, ..0..<60000000])",
        "length(concat(map(i ↦ 0..<60000000, 0..<1000)))",
        "length(flatMap(i ↦ repeat(1000000, i), 0..<1000000))",
        "length(concat(parMap(i ↦ repeat(1000000, i), 0..<1000000)))",
        "length(iterate(xs ↦ append(xs, xs), 40, [1]))",
    ] {
        let imports = "use std.seq (append, concat, flatMap, repeat)\n";
        let output = run(
            &format!("{imports}main(n: Int) → Int ← {expression}\n"),
            "4",
        );
        let output = format!("{output:?}");
        let limit = "items, more than the limit of 67108864";
        assert!(output.contains(limit), "{expression}: {output}");
    }
    for (expression, expected) in [
        (format!("sum({last}..={last} + 2)"), "27670116110564327424"),
        (format!("length({last} × 4..<{last})"), "0"),
        (format!("length({last} × 4..<{last} × 4 + 3)"), "3"),
    ] {
        assert_eq!(value("Int", &expression), expected, "{expression}");
    }
}

#[test]
fn other_spellings_are_refused() {
    let plain = "'..' does not say whether the end is included; \
                 write a..<b to leave it out or a..=b to include it";
    let lone = "'..' inserts the items of a sequence only inside a list, as in [..xs, x]";
    for (expression, at, message) in [
        ("0..n", 27, plain),
        ("sum(0..n)", 31, plain),
        ("[0, ..n..5]", 33, plain),
        ("[1, 2][0..1]", 34, plain),
        ("sum(..[n])", 30, lone),
        ("0..<n..<3", 31, "a range has one start and one end"),
        ("0..<", 30, "expected an expression"),
    ] {
        let (ok, text) = run(&format!("main(n: Int) → Int ← {expression}\n"), "4");
        assert!(!ok, "{expression}: {text}");
        assert_eq!(
            text.trim(),
            format!("p.tes:1:{at}: {message}"),
            "{expression}"
        );
    }
    let (ok, text) = run("main(n: Int) → Int ← range(0, n)\n", "4");
    assert!(!ok);
    assert!(
        text.contains("import it with 'use std.seq (range)'"),
        "{text}"
    );
}

#[test]
fn tests_and_contracts_use_them() {
    let dir = tempfile::tempdir().unwrap();
    let source = "f(xs: Seq Int) → Seq Int
  spec
    requires length([..0..<2, 1]) = 3
    ensures length(result) = sum(0..<3) + length(xs)
  ← [..xs, ..0..<3]

test \"a\"
  xs ← [..1..<3, 9]
  assert f(xs) = [..xs,
    0, ..1..=2]
  assert 0..=2 = [0, 1, 2]

test f
  [..0..<2, 5] ⇒ [0, 1, 5, ..0..<3]
  (1..=1) ⇒ [..[1], 0, 1, 2]

property \"twice\"
  for xs : Seq Int[1..3]
    assert length([..xs, ..xs]) = 2 × length(xs)
";
    fs::write(dir.path().join("p.tes"), source).unwrap();
    let (ok, text) = tessera(dir.path(), &["test", "p.tes"]);
    assert!(ok, "{text}");
    assert!(text.contains("4 passed; 0 failed"), "{text}");
    let (ok, text) = tessera(dir.path(), &["check", "p.tes"]);
    assert!(ok, "{text}");
}

#[cfg(all(
    feature = "native-cranelift",
    target_os = "linux",
    target_arch = "x86_64",
    target_env = "gnu"
))]
#[test]
fn native_builds_agree() {
    let packaged = packaged::Packaged::new();
    let mut program = packaged.program("forms", PROGRAM);
    program.stock = false;
    let inputs = INPUTS.map(|input| ("", input));
    let (runs, limited) = packaged.compare_counted(&program, &inputs);
    assert!(runs.iter().all(|run| run.status.success()));
    // Only a build stops at twice the largest I64.
    assert_eq!(limited, 1);
}

/// A piece that is an `if` on constants. The pieces are known before the
/// program runs, and so is the arm, but a value of an arm exists only in it
/// (bn-2faoo).
#[cfg(all(
    feature = "native-cranelift",
    target_os = "linux",
    target_arch = "x86_64",
    target_env = "gnu"
))]
#[test]
fn a_piece_can_be_a_choice_between_constants() {
    const CHOICES: &str = r#"limit ← 5

kept(s, i) : Seq (String, Int) × Int → Seq (String, Int) ← [..if limit > 3 then s else [("c", 2)], ("a", i)]
fresh(s, i) : Seq (String, Int) × Int → Seq (String, Int) ← [..if limit < 3 then s else [("c", i)], ("a", i)]
last(s, i) : Seq (String, Int) × Int → Seq (String, Int) ← [("a", i), ..if limit ≠ 5 then [("c", 2)] else s]
alone(s, i) : Seq (String, Int) × Int → Seq (String, Int) ← [..if limit = 5 then s else [("c", i)]]
nested(s, i) : Seq (String, Int) × Int → Seq (String, Int) ←
  x ← 5
  [..if limit ≥ 3 then if x > x then [("d", i)] else s else [("c", 2)], ("a", i), ..if x ≤ x then s else []]
inArm(s, i) : Seq (String, Int) × Int → Seq (String, Int) ← if i > 1 then fresh(kept(s, i), i) else kept(s, i)
twice(s, i) : Seq Int × Int → Seq Int ← [..if limit > 3 then s else [2], i, ..if limit > 3 then [i] else s]

main(n) : Int → (Seq Seq (String, Int), Seq Int) ←
  start ← [("b", 1)]
  chosen ← [
    fold(kept, start, 0..<n),
    fold(fresh, start, 0..<n),
    fold(last, start, 0..<n),
    fold(alone, start, 0..<n),
    fold(nested, start, 0..<n),
    fold(inArm, start, 0..<n),
    kept(start, n),
  ]
  (chosen, fold(twice, [1], 0..<n))
"#;
    let packaged = packaged::Packaged::new();
    let program = packaged.program("choices", CHOICES);
    let runs = packaged.compare(&program, &[("", "0"), ("", "1"), ("", "4")]);
    assert!(runs.iter().all(|run| run.status.success()));
}

/// The native graph behind documentation tests does not take the signatures
/// of `std.seq` yet, whichever way a program calls it.
#[test]
fn documentation_examples_treat_them_as_calls() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("src")).unwrap();
    let manifest = "[package]\nname = 'app'\nversion = '1.0.0'\n";
    fs::write(dir.path().join("tessera.toml"), manifest).unwrap();
    let test = |import: &str, expression: &str| {
        let source = format!(
            "## Same.\n## ```tes\n## use package (same)\n## {import}\n## test \"a\"\n\
             ##   assert {expression} = [1, 2]\n## ```\npub same(xs) ← xs\n"
        );
        fs::write(dir.path().join("src/lib.tes"), source).unwrap();
        tessera(dir.path(), &["test", ".", "--doc"])
    };
    assert!(test("", "same([1, 2])").0);
    assert_eq!(
        test("", "1..<3"),
        test("use std.seq (range)", "range(1, 3)")
    );
    assert_eq!(
        test("", "[..[1], 2]"),
        test("use std.seq (append)", "append([1], [2])")
    );
    let (ok, text) = test("", "1..2");
    assert!(!ok && text.contains(":6 (Syntax)"), "{text}");
}

const HUGE: &str = "9000000000000000000";

/// Every form in which a program can walk part of a range.
#[test]
fn a_range_is_no_list_until_one_is_needed() {
    let source = "use std.seq (contains, first, last, countWhile, find, drop)
type Nest ← End | More(Nest)
upTo(k: Int, xs: Seq Int) → Int ←
  foldWhile((s, x) ↦ if x < k then Continue(s + 1) else Stop(s), 0, xs)
deep(d: Nest, xs: Seq Int) → Int ← match d
  End → upTo(5, xs)
  More(inner) → deep(inner, drop(1, xs))
tried(xs: Seq Int) → Int ← match tryFold((s, x) ↦ if x > 9 then Err(s) else Ok(s + x), 0, xs)
  Ok(s) → s
  Err(s) → s
main(n: Int) → Seq Int ←
  named ← 0..<n
  [ length(named), named[n - 1], length(1..=n), upTo(5, 0..<n), upTo(5, named)
  , length(slice(3, n, named)), slice(3, n, named)[0]
  , if contains(n - 1, named) then 1 else 0, if contains(n, named) then 1 else 0
  , getOr(first(named), -1), getOr(last(named), -1), if length(named) = 0 then 1 else 0
  , countWhile(x ↦ x < 7, named), getOr(find(x ↦ x > 8, named), -1)
  , if named = (0..<n) then 1 else 0, if named = (1..<n) then 1 else 0
  , deep(More(More(End)), named)
  , tried(named)
  , sum(slice(0, 5, named)), sum(map(x ↦ x × 2, slice(n - 2, n, named) - n))
  ]
";
    let expected = "⟨result: [9000000000000000000, 8999999999999999999, 9000000000000000000, 5, 5, \
        8999999999999999997, 3, 1, 0, 0, 8999999999999999999, 0, 7, 9, 1, 0, 3, 45, 10, -6]⟩\n";
    assert_eq!(run(source, HUGE), (true, expected.into()));
    // `inspect` shows the ends of a long range.
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("p.tes"),
        "main(n: Int) → Int ← length(0..<n)\n",
    )
    .unwrap();
    fs::write(dir.path().join("in"), HUGE).unwrap();
    let (ok, text) = tessera(dir.path(), &["inspect", "p.tes", "in"]);
    let shown = "[0, 1, …, 8999999999999999999] (9000000000000000000 numbers)";
    assert!(ok && text.contains(shown), "{text}");
}

/// In a large program `range` is a function that is called, not copied.
#[test]
fn a_called_range_is_no_list_either() {
    let lengths: Vec<_> = (0..400).map(|i| format!("length({i}..<n)")).collect();
    let source = format!(
        "main(n: Int) → Int ← quotient({}, 400)\n",
        lengths.join(" - n + ")
    );
    let (ok, text) = run(&source, "4000000000000000");
    assert!(ok, "{text}");
}

#[test]
fn a_list_of_a_huge_range_is_refused_before_it_is_made() {
    for (kind, expression, part) in [
        (
            "Seq Int",
            "0..<n",
            "result needs the numbers of 0..<9000000000000000000",
        ),
        (
            "Seq Int",
            "map(x ↦ x + 1, 0..<n)",
            "map over 0..<9000000000000000000",
        ),
        (
            "Seq Int",
            "scan((s, x) ↦ s + 1, 0, 3..=n)",
            "scan over 3..<9000000000000000001",
        ),
        (
            "Seq Int",
            "[..0..<n, 1]",
            "append or concat needs the numbers",
        ),
        ("Seq Int", "sort(0..<n)", "sort needs the numbers"),
        ("Seq Int", "(0..<n) + 1", "add needs the numbers"),
        (
            "String",
            "f\"{Some((1, 0..<n))}\"",
            "interpolation needs the numbers",
        ),
    ] {
        let (ok, text) = run(&format!("main(n: Int) → {kind} ← {expression}\n"), HUGE);
        assert!(!ok, "{expression}: {text}");
        assert!(text.contains(part), "{expression}: {text}");
        assert!(text.contains("more than the limit of 67108864"), "{text}");
    }
}
