//! One run reports all errors that do not follow from each other (bn-2qphe).
use std::{fs, path::Path, process::Command};
use tessera::language::Language;

fn tessera(dir: &Path, args: &[&str]) -> (Option<i32>, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    let text = String::from_utf8([output.stdout, output.stderr].concat()).unwrap();
    let text = text.replace(&format!("{}/", dir.display()), "");
    (output.status.code(), text.trim_end().to_owned())
}

fn on(args: &[&str], source: &str) -> (Option<i32>, String) {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("p.tes"), source).unwrap();
    fs::write(dir.path().join("in"), "[3]").unwrap();
    tessera(dir.path(), args)
}

fn run(source: &str) -> String {
    let (code, text) = on(&["run", "p.tes", "in"], source);
    assert_eq!(code, Some(1), "{text}");
    text
}

fn check(source: &str) -> String {
    let (code, text) = on(&["check", "p.tes", "--no-lean"], source);
    assert_eq!(code, Some(1), "{text}");
    text
}

const NAMES: &str = "use std.seq (nope)
a(x: Int) → Int ← gone(x) + modulo(x, 2) + nope(x)
main(n: Int) → Int ← a(n) + length(range(0, n)) + gone(n)
";

#[test]
fn unknown_names_and_their_imports() {
    let expected = "p.tes:1:5: no export 'nope' in tessera-std:/0.1.0/1/seq.tes
p.tes:2:23: unknown name 'gone'
p.tes:2:33: unknown name 'modulo'; import it with 'use std.math (modulo)'
p.tes:3:40: unknown name 'range'; import it with 'use std.seq (range)'
`tessera fmt` adds the missing imports";
    assert_eq!(run(NAMES), expected);
    let checked = check(NAMES);
    assert!(checked.contains(expected), "{checked}");
}

#[test]
fn a_single_error_stands_alone() {
    let source = "main(n: Int) → Seq Int ← range(0, n)\n";
    let expected = "p.tes:1:30: unknown name 'range'; import it with 'use std.seq (range)'";
    assert_eq!(run(source), expected);
    let (_, json) = on(&["run", "--json", "p.tes", "in"], source);
    let json: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(json.as_object().unwrap().len(), 2, "{json}");
    assert_eq!(json["message"], expected);
}

#[test]
fn json_keeps_the_first_error_in_message() {
    let (_, json) = on(&["run", "--json", "p.tes", "in"], NAMES);
    let json: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(json["class"], "diagnostic");
    let message = json["message"].as_str().unwrap();
    assert!(message.contains("no export 'nope'"), "{json}");
    assert_eq!(json["others"].as_array().unwrap().len(), 3);
    assert_eq!(json["notes"].as_array().unwrap().len(), 1);
}

#[test]
fn syntax_errors_and_names_beside_them() {
    // `lost`, `Red` and `append` come from broken declarations.
    let text = run("use std.seq (range, (append)
type Color ← Red | Green |
lost(x: Int) Int ← x
main(n: Int) → Int ←
  a ← lost(n)
  b ← append([1], range(0, n))
  c ← Red
  d ← nowhere(n)
  a
");
    assert_eq!(
        text,
        "p.tes:1:21: expected an identifier (edition 1)
p.tes:2:16: expected a constructor name, got '' (edition 1)
p.tes:3:14: expected '→' and a result type after typed parameters (edition 1)
p.tes:8:9: unknown name 'nowhere'"
    );
}

#[test]
fn one_type_error_for_each_definition() {
    let source = "main(n: Int) → Int ← b(n) + a(n)
a(x: Int) → Int ← x + \"a\"
b(x: Int) → Int ← x + \"b\"
c(x: Int) → Int ← b(x) + \"c\"
unused(x: Int) → Int ← \"\"
";
    assert_eq!(
        run(source),
        "p.tes:line 3: add needs numbers, got Int and String
  called from p.tes:line 1
p.tes:line 2: add needs numbers, got Int and String"
    );
    let text = check(source);
    let lines: Vec<_> = text.lines().filter(|l| l.starts_with("p.tes:")).collect();
    assert_eq!(
        lines,
        [
            "p.tes:main: p.tes:line 3: add needs numbers, got Int and String",
            "p.tes:a: p.tes:line 2: add needs numbers, got Int and String",
            "p.tes:unused: p.tes:line 5: expected result: Int, inferred result: String",
        ]
    );
}

#[test]
fn a_run_only_reports_what_it_uses() {
    let text = run("bad(x: Int) → Int ← x + \"\"\nmain(n: Int) → Int ← quotient(n, 0)\n");
    assert_eq!(text, "division by zero");
}

#[test]
fn at_most_twenty() {
    let lines = (0..30).map(|i| format!("f{i}(x: Int) → Int ← missing{i}(x)\n"));
    let text = run(&(lines.collect::<String>() + "main(n: Int) → Int ← n\n"));
    assert_eq!(text.lines().count(), 21);
    assert!(text.ends_with("\nand 10 more errors"), "{text}");
}

#[test]
fn names_in_tests() {
    let source = "f(x: Int) → Int ← x

test \"one\"
  assert f(1) = missing(1)
  assert f(1) = other(2)

test f
  (gone) ⇒ 2
";
    let (code, text) = on(&["test", "p.tes"], source);
    assert_ne!(code, Some(0));
    assert_eq!(
        text,
        "p.tes:4:17: unknown name 'missing'
p.tes:5:17: unknown name 'other'
p.tes:8:4: unknown name 'gone'"
    );
}

/// The lines of a failed `check` that are errors of the file.
fn errors(source: &str) -> Vec<String> {
    let text = check(source);
    let lines = text.lines().filter(|line| {
        line.starts_with("p.tes:") && !line.ends_with("graph") || line.starts_with('`')
    });
    lines.map(str::to_owned).collect()
}

#[test]
fn an_assertion_inside_a_condition() {
    let source = "main(input: String) → String ← input

property \"q\"
  for input: String
    if input ≠ \"\" then
      assert main(input) = input

property \"numbers\"
  for xs: Vec Int n, k: Int
    k > 0

test \"if\"
  if main(\"a\") = \"a\" then
    assert true

test \"match\"
  match main(\"a\")
    _ → assert(true)

test \"requires\"
  requires true
  assert true
";
    let expected = [
        "p.tes:line 5: in a property, 'if' cannot hold an assert; to skip inputs, write 'requires CONDITION' as the first line; for a condition that uses a binding, write 'assert not (CONDITION) or …'",
        "p.tes:line 10: expected requires (first), a binding, assert, assertNear or expectFailure; write 'assert' before a condition",
        "p.tes:line 13: in a test, 'if' cannot hold an assert; choose the value first, as in 'ok ← if CONDITION then … else …', and then 'assert ok'",
        "p.tes:line 17: in a test, 'match' cannot hold an assert; choose the value first, as in 'ok ← match VALUE' with a Bool in each arm, and then 'assert ok'",
        "p.tes:line 21: only a property can have requires; a test states its inputs itself",
    ];
    assert_eq!(errors(source), expected);
    let (_, text) = on(&["test", "p.tes"], source);
    for error in expected {
        assert!(text.contains(error), "{text}");
    }
    // What the messages advise.
    let fixed = "main(input: String) → String ← input

property \"q\"
  for input: String, n: Int
    requires input ≠ \"\"
    m ← n
    assert not (m ≠ 0) or quotient(m, m) = 1

test \"if\"
  ok ← if main(\"a\") = \"a\" then true else false
  assert ok

test \"match\"
  ok ← match main(\"a\")
    \"a\" → true
    _ → false
  assert ok
";
    for args in [&["check", "p.tes", "--no-lean"][..], &["test", "p.tes"]] {
        let (code, text) = on(args, fixed);
        assert_eq!(code, Some(0), "{text}");
    }
}

#[test]
fn check_finds_errors_in_tests() {
    let source = "grow(a: Int, b: Int) → Int ← a + b
wrong(a: Int) → Int ← \"\"

test \"no assert\"
  grow(1, 2) = 3

test \"only a binding\"
  x ← grow(1, 2)

test \"unknown\"
  assert grow(1, 2) = gone(3)

bench \"unknown\"
  lost(1)

test \"follows\"
  x ← wrong(1)

test \"also wrong itself\"
  if wrong(1) = 2 then
    assert true
";
    assert_eq!(
        errors(source),
        [
            "p.tes:wrong: p.tes:line 2: expected result: Int, inferred result: String",
            "p.tes:line 5: expected a binding, assert, assertNear or expectFailure; write 'assert' before a condition",
            "p.tes:line 7: a test must contain an explicit assertion, such as 'assert f(1) = 2'",
            "p.tes:11:23: unknown name 'gone'",
            "p.tes:14:3: unknown name 'lost'",
            "p.tes:line 20: in a test, 'if' cannot hold an assert; choose the value first, as in 'ok ← if CONDITION then … else …', and then 'assert ok'",
        ]
    );
    // An older frontend checks this file, and no evaluator supports `Vec` here.
    let older = "grow(a) ← a + 1\n\ntest \"t\"\n  grow(1) = 2\n";
    assert_eq!(errors(older).len(), 1);
    let unsupported =
        "f(n: Int) → Int ← n\n\nproperty \"p\"\n  for xs: Vec Int n\n    length(xs) = n\n";
    let (code, text) = on(&["check", "p.tes", "--no-lean"], unsupported);
    assert_eq!(code, Some(0), "{text}");
}

/// `check` also reads the types of the values that a property draws (bn-ivi6p).
#[test]
fn check_finds_syntax_errors_in_tests() {
    let source = "main(n: Int) → Int ← n

test \"block\"
  assert main(1) = = 1

property \"values\"
  for n: Int
    assert main(n) = (n × )

test main
  \"fine\": 1 ⇒ 1
  \"argument\": 1 + ⇒ 1
  \"result\": 1 ⇒ [1, ,2][0]

property \"type\"
  for n: Nope, m: Seq (Option Int)
    assert length(m) ≥ 0
";
    let found = errors(source);
    let lines: Vec<_> = (found.iter())
        .map(|error| error.split(':').nth(1).unwrap().trim_start_matches("line "))
        .collect();
    assert_eq!(lines, ["16", "4", "8", "12", "13"], "{found:?}");
}

/// The shared tree looks at each body first. It must not refuse a form that
/// only the compiler knows.
#[test]
fn check_accepts_every_form_in_tests() {
    let source = "type P ← ⟨a: Int ∥ b: Int⟩
make(n: Int) → Result P String ← Ok(⟨a: n ∥ b: 2⟩)
first(n: Int) → Result Int String ← Ok(make(n)?.a)
second(n: Int) → Result Int String ← Ok(Ok([n])?[0])

test \"forms\"
  p ← ⟨a: 1 ∥ b: 2⟩
  q ← match p
    ⟨a: 1 ∥ b: _⟩ → ⟨p ∥ a: 7⟩
    _ → p
  xs : Seq Int ← [..1..=3, q.a]
  assert sum(map(x ↦ x², xs)) = 63
  assert not(1 < 0 ≤ 3) and xs[3] ≠ 0

property \"requires\"
  for n: Int[0..9], d: Int[1..9]
    requires n > d
    assert quotient(n, d) × d ≤ n

test first
  4 ⇒ Ok(4)
";
    let (code, text) = on(&["check", "p.tes", "--no-lean"], source);
    assert_eq!(code, Some(0), "{text}");
    let formatted = tessera::format::format_file(source, Language::Today).unwrap();
    for kept in ["Ok(make(n)?.a)", "Ok(Ok([n])?[0])"] {
        assert!(formatted.contains(kept), "{formatted}");
    }
}

#[test]
fn check_of_a_package_includes_its_tests_folder() {
    let dir = tempfile::tempdir().unwrap();
    let write = |file: &str, text: &str| fs::write(dir.path().join(file), text).unwrap();
    fs::create_dir(dir.path().join("src")).unwrap();
    fs::create_dir(dir.path().join("tests")).unwrap();
    write(
        "tessera.toml",
        "[package]\nname = \"p\"\nversion = \"0.1.0\"\nedition = \"1\"\n",
    );
    write("src/lib.tes", "pub grow(a: Int) → Int ← a + 1\n");
    write(
        "tests/api.tes",
        "use package (grow)\n\ntest \"t\"\n  grow(1) = 2\n",
    );
    let (code, text) = tessera(dir.path(), &["check", ".", "--no-lean"]);
    assert_eq!(code, Some(1), "{text}");
    assert!(
        text.contains("tests/api.tes:line 4: expected a binding"),
        "{text}"
    );
}

#[test]
fn a_module_without_its_import() {
    let source = "main(n: Int) → Option Int ← option.mapSome(x ↦ math.min(x, 1), Some(n))

test \"t\"
  assert text.trim(\" a\") = \"a\"
";
    let main = [
        "p.tes:1:33: unknown name 'option'; import it with 'use std.option as option'",
        "p.tes:1:54: unknown name 'math'; import it with 'use std.math as math'",
        "`tessera fmt` adds the missing imports",
    ];
    assert_eq!(errors(source), main);
    let imported = format!("use std.math as math\nuse std.option as option\n\n{source}");
    assert_eq!(
        errors(&imported),
        ["p.tes:7:10: unknown name 'text'; import it with 'use std.text as text'"]
    );
}

#[test]
fn the_type_of_a_loop_step() {
    let hint =
        "; a loop step returns 'Transition S R': S is the type of the state, R that of the result";
    let source = "step(n: Int) → Step Int Int ← if n > 9 then Stop(n) else Continue(n + 1)
other(n: Int) → Step ← n
main(n: Int) → Result Int Int ←
  go(k: Int) → Loop Int Int ← if k > 9 then Stop(k) else Continue(k + 1)
  loopFuel(go, 5, n)
";
    assert_eq!(
        errors(source),
        [
            format!("p.tes:1:18: unknown name 'Step'{hint}"),
            format!("p.tes:4:18: unknown name 'Loop'{hint}"),
        ]
    );
    let fixed = "step(n: Int) → Transition Int Int ← if n > 9 then Stop(n) else Continue(n + 1)
main(n: Int) → Result Int Int ← loopFuel(step, 50, n)
";
    let (code, text) = on(&["check", "p.tes", "--no-lean"], fixed);
    assert_eq!(code, Some(0), "{text}");
}

#[test]
fn a_function_that_an_option_calls_otherwise() {
    let source = "use std.option
main(n: Int) → Option Int ← option.map(x ↦ x, Some(n))
";
    assert_eq!(
        errors(source),
        [
            "p.tes:2:40: no export 'map' in tessera-std:/0.1.0/1/option.tes; std.option calls it 'mapSome'"
        ]
    );
}

#[test]
fn a_value_with_an_unknown_name_beside_a_missing_import() {
    // The older frontends are tried for a file like this (it once overflowed).
    for (call, import) in [
        ("remainder", "use std.math (remainder)"),
        ("math.min", "use std.math as math"),
    ] {
        let source = format!("limit ← {call}(gone, 4)\nother ← 1\n\nf(n) ← n + limit\n");
        let (code, text) = on(&["check", "p.tes", "--no-lean"], &source);
        assert_eq!(code, Some(1), "{text}");
        let formatted = tessera::format::format_file(&source, Language::Today).unwrap();
        assert_eq!(formatted, format!("{import}\n\n{source}"));
    }
}

/// Tests with a wrong type in their own line, among many that are right.
#[test]
fn wrong_types_in_tests() {
    let mut source = String::from(
        "type Shape ← Dot | Box(Int)
area(shape: Shape) → Int ← match shape
  Dot → 0
  Box(side) → side × side
double(n: Int) → Int ← n × 2
main(n: Int) → Int ← n

",
    );
    // Each body has names of its own, and these are the same in all.
    for i in 0..40 {
        source += &format!("test \"t{i}\"\n  side ← {i}\n  assert area(Box(side)) = side × side\n");
    }
    let start = source.lines().count();
    let (code, text) = on(&["check", "p.tes", "--no-lean"], &source);
    assert_eq!(code, Some(0), "{text}");
    source += "test \"text\"
  side ← \"4\"
  assert area(Box(side)) = 16
test \"number\"
  assert area(3) = 9
test area
  Dot ⇒ 0
  Box(2) ⇒ \"4\"
property \"p\"
  for n: Int
    assert double(n)
bench \"b\"
  area(1.5)
test \"other names\"
  side ← true
  assert if side then area(Dot) = 0 else false
";
    let found = errors(&source);
    let line = |error: &String| {
        let mut words = error.split([':', ' ']);
        words.find_map(|word| word.trim_end_matches(',').parse::<usize>().ok())
    };
    let lines: Vec<_> = found.iter().filter_map(line).map(|n| n - start).collect();
    assert_eq!(lines, [3, 5, 8, 11, 13], "{found:#?}");
}

/// One error in a function is reported there, and not again in its tests.
#[test]
fn a_function_that_only_a_test_calls() {
    let source = "f(p: (Int, String)) → Int ← p.0 + p.1
g(r: ⟨a: Int ∥ b: Int⟩) → Int ← r.a = 2
size(xs: Vec Int n) → String ← length(xs)
right(p: (Int, Int)) → Int ← p.0 + p.1
main(n: Int) → Int ← n
test \"t\"
  assert f((1, \"a\")) = 3
  assert size([1]) = \"1\"
  assert right((1, 2)) = 3
";
    let mut found = errors(source);
    found.retain(|line| !line.ends_with("checked at call sites"));
    found.sort();
    assert_eq!(
        found,
        [
            "p.tes:3: expected String, inferred Int",
            "p.tes:f: p.tes:line 1: add needs numbers, got Int and String",
            "p.tes:g: p.tes:line 2: expected result: Int, inferred result: Bool",
        ]
    );
}

/// A call can still give it types with which it works.
#[test]
fn a_generic_function_that_nothing_calls() {
    let source = "sum2(a: Type t, b: Type t) → Type t ← a + b
first(a: Type t, b: Type t) → Type t ← a
main(n: Int) → Int ← n
";
    let (code, text) = on(&["check", "p.tes", "--no-lean"], source);
    assert_eq!(code, Some(0), "{text}");
    assert_eq!(text.matches("was not checked").count(), 1, "{text}");
    assert!(
        text.contains("p.tes:1: warning: sum2 was not checked"),
        "{text}"
    );
}

#[test]
fn mistakes_in_a_simulation() {
    let source = "use std.fs (tryWriteText)
use std.sim

main(path: String, n: Int) → Result Unit IOError ← tryWriteText(path, f\"{n}\")

wrote(out: Option String) → Bool ← out ≠ None
count(out: Option String) → Int ← 1

sim \"writes\"
  setup
    sim.model(\"text-files/1\")
    sim.grantWrite(\"out\")
  run
    outcome ← main(\"out\", 3)
  expect
    outcome is Ok
    check wrote(sim.file(\"out\"))
";
    let (code, text) = on(&["check", "p.tes", "--no-lean"], source);
    assert_eq!(code, Some(0), "{text}");
    for (right, wrong, error) in [
        (
            "grantWrite",
            "grantWritten",
            "p.tes:12: unknown, repeated or malformed setup directive",
        ),
        (
            "(\"out\", 3)",
            "(\"out\")",
            "p.tes:14: main: expected 2 scalar arguments, got 1",
        ),
        (
            "(\"out\", 3)",
            "(\"out\", \"3\")",
            "p.tes:14: main: argument 2: expected Int",
        ),
        (
            "check wrote",
            "check wrotte",
            "p.tes:17: check wrotte: no function 'wrotte' in this file",
        ),
        (
            "check wrote",
            "check count",
            "p.tes:17: check count must return Bool",
        ),
        (
            "sim.file(\"out\"))",
            "sim.now())",
            "p.tes:17: check wrote: argument 1: expected Option String",
        ),
    ] {
        let changed = source.replace(right, wrong);
        assert_ne!(changed, source);
        assert_eq!(errors(&changed), [error]);
    }
}
