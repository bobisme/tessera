//! `tessera test` over text, variants, records and typed helpers.

use serde_json::Value;
use std::{fs, path::Path, process::Command};

fn run(path: &Path, args: &[&str]) -> (bool, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .arg("test")
        .arg(path)
        .args(args)
        .output()
        .unwrap();
    let text = [output.stdout, output.stderr].concat();
    (output.status.success(), String::from_utf8(text).unwrap())
}

fn cases(source: &str) -> Vec<(String, String)> {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("values.tes");
    fs::write(&file, format!("{HELPERS}\n{source}")).unwrap();
    let (_, text) = run(&file, &["--json"]);
    let report: Value = serde_json::from_str(&text).unwrap_or_else(|_| panic!("{text}"));
    let message = |case: &Value| {
        case["failure"]["message"]
            .as_str()
            .or(case["detail"].as_str())
            .unwrap_or_default()
            .to_owned()
    };
    report["cases"]
        .as_array()
        .unwrap()
        .iter()
        .map(|case| (case["status"].as_str().unwrap().to_owned(), message(case)))
        .collect()
}

const HELPERS: &str = r#"
use std.test (assertNear, expectFailure)
type Shape ← Dot | Box(⟨w: Int ∥ h: Int⟩)

area(shape) : Shape → Int ←
  match shape
    Dot → 0
    Box(size) → size.w × size.h

first(words) : Seq String → Option String ← if length(words) = 0 then None() else Some(words[0])
sizes(words) : Seq String → Seq Int ← map(length, words)
kept(words) : Seq String → Result (Seq Int) String ← Ok(sizes(words))
counted(words) : Seq String → Map String Int ← mapFromEntries(map(word ↦ (word, length(word)), words))
checked(n) : Int → Result Int String ← if n < 0 then Err(f"{n} is negative") else Ok(n)
grow(n) : Int → Int
  spec
    requires n > 0
    ensures result > n
  ← n + 1
"#;

#[test]
fn values_of_every_kind_can_pass() {
    let found = cases(
        r#"
test "variants, records and options"
  assert area(Box(⟨w: 3 ∥ h: 4⟩)) = 12
  assert ⟨a: 1 ∥ b: "x"⟩ = ⟨a: 1 ∥ b: "x"⟩
  assert first(["a", "b"]) = Some("a")
  assert checked(-1) = Err("-1 is negative")
  assert counted(["bb", "a"]) = counted(["a", "bb"])

test "a match can compute a value"
  found ← match first(["q"])
    Some(word) → f"{word}!"
    None → "none"
  assert found = "q!"

test "a literal on the right can be a sequence"
  assert sizes(["a", "bb"]) = [1, 2]
  assert sizes(slice(0, 0, ["a"])) = []
  assert Some(sizes(["a"])) = Some([1])
  assert ⟨sizes: sizes(["a"]) ∥ kept: kept(["a"])⟩ = ⟨sizes: [1] ∥ kept: Ok([1])⟩

test first
  "some": ["a"] ⇒ Some("a")

test grow
  1 ⇒ 2
"#,
    );
    assert_eq!(found.len(), 5);
    assert!(
        found.iter().all(|(status, _)| status == "passed"),
        "{found:?}"
    );
}

#[test]
fn failures_show_both_values() {
    for (assertion, message) in [
        (
            "Box(⟨w: 3 ∥ h: 4⟩) = Dot",
            "assertion was false: left Box(⟨w: 3 ∥ h: 4⟩), right Dot()",
        ),
        (
            "⟨a: 1 ∥ b: \"x\"⟩ = ⟨a: 1 ∥ b: \"y\"⟩",
            "assertion was false: left ⟨a: 1 ∥ b: \"x\"⟩, right ⟨a: 1 ∥ b: \"y\"⟩",
        ),
        (
            "first([\"a\"]) = None()",
            "assertion was false: left Some(\"a\"), right None",
        ),
        (
            "checked(2) = Err(\"no\")",
            "assertion was false: left Ok(2), right Err(\"no\")",
        ),
        (
            "sizes([\"a\"]) = [2]",
            "assertion was false: left [1], right [2]",
        ),
        (
            "counted([\"a\"]) = counted([\"b\"])",
            "assertion was false: left Map [(\"a\", 1)], right Map [(\"b\", 1)]",
        ),
        (
            "length(\"ab\") = 2 and \"a\" ≠ \"a\"",
            "assertion was false",
        ),
        ("grow(0) = 1", "precondition was false"),
    ] {
        let found = cases(&format!("test \"fails\"\n  assert {assertion}\n"));
        assert_eq!(found, [("failed".into(), message.into())], "{assertion}");
    }
}

#[test]
fn long_values_are_shortened() {
    let found = cases(
        "test \"long\"\n  assert fold((all, step) ↦ f\"{all}{all}\", \"éa\", [1, 2, 3, 4, 5, 6, 7, 8, 9]) = \"\"\n",
    );
    let message = &found[0].1;
    assert!(
        message.contains("… (1026 characters), right \"\""),
        "{message}"
    );
    assert!(message.chars().count() < 500);
}

#[test]
fn mistakes_name_the_problem() {
    for (body, expected) in [
        ("assert first([\"a\"]) = 3", "got Option String and Int"),
        (
            "assertNear(first([\"a\"]), 1, 0, 0)",
            "assertNear compares two numbers or two lists of numbers, got Option String and Int",
        ),
        (
            "expectFailure(Overflow, () ↦ first([\"a\"]))",
            "unknown checked failure class",
        ),
    ] {
        let found = cases(&format!("test \"wrong\"\n  {body}\n"));
        assert_eq!(found[0].0, "failed");
        assert!(found[0].1.contains(expected), "{found:?}");
    }
}

#[test]
fn near_and_expected_failures_work_with_typed_code() {
    let found = cases(
        r#"
at(words, index) : Seq String × Int → String ← words[index]
share(words) : Seq String → Seq F64 ← map(word ↦ length(word) ÷ 3, words)

test "near"
  assertNear(share(["a", "bb"]), [0.333, 0.667], 0.001, 0)
  assertNear(length("abc"), 3.01, 0, 0.01)

test "expected"
  expectFailure(Bounds, () ↦ at(["a"], 1))
  expectFailure(Bounds, at, () ↦ at(["a"], 1))
  expectFailure(Precondition, grow, () ↦ grow(length("")))
  word ← at(["a"], 0)
  assert word = "a"

property "out of range"
  for words: Seq String, past: Int
    requires past ≥ 0
    requires past < 1000
    expectFailure(Bounds, () ↦ at(words, length(words) + past))
"#,
    );
    assert_eq!(found, vec![("passed".into(), String::new()); 3]);
}

#[test]
fn near_and_expected_failures_explain_a_mismatch() {
    for (body, message) in [
        (
            "assertNear(sizes([\"a\", \"bb\"]), [1, 3], 0.5, 0)",
            "values differ at index [1]: actual 2, expected 3",
        ),
        (
            "assertNear(sizes([\"a\"]), [1, 3], 0.5, 0)",
            "lists have 1 and 2 items",
        ),
        (
            "expectFailure(Bounds, () ↦ first([\"a\"]))",
            "expected Bounds, but the expression returned",
        ),
        (
            "expectFailure(Bounds, () ↦ grow(length(\"\")))",
            "expected Bounds, got Precondition: precondition was false",
        ),
        (
            "expectFailure(Precondition, area, () ↦ grow(length(\"\")))",
            "Precondition came from a different declaration: precondition was false",
        ),
    ] {
        let found = cases(&format!("test \"wrong\"\n  {body}\n"));
        assert_eq!(found[0].0, "failed", "{body}");
        assert!(found[0].1.contains(message), "{body}: {found:?}");
    }
}

#[test]
fn unit_tests_cannot_reach_a_provider() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("effects.tes");
    fs::write(
        &file,
        "use std.io (print)\nshout(x) : String → Bool ← isOk(print(x))\n\ntest \"prints\"\n  assert shout(\"hush\")\n",
    )
    .unwrap();
    let (passed, text) = run(&file, &[]);
    assert!(!passed);
    assert!(
        text.contains("a unit test cannot use io.stdout; move it to tests/integration"),
        "{text}"
    );
    assert!(!text.contains("hush"), "{text}");
}

/// A map that is updated later must stay intact for the message.
#[test]
fn a_failure_shows_a_map_that_was_updated_after_the_comparison() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("map.tes");
    fs::write(
        &file,
        "test \"map\"\n  m ← mapInsert(1, 2, mapFromEntries([(3, 4)]))\n  same ← m = mapInsert(5, 6, m)\n  more ← mapInsert(9, 9, m)\n  assert length(more) = 3\n  assert same\n",
    )
    .unwrap();
    let (passed, text) = run(&file, &[]);
    assert!(!passed);
    assert!(
        text.contains("left Map [(3, 4), (1, 2)], right Map [(3, 4), (1, 2), (5, 6)]"),
        "{text}"
    );
}

#[test]
fn text_reports_give_the_line() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("line.tes");
    fs::write(
        &file,
        "test \"text\"\n  assert \"a\" = \"a\"\n  assert \"a\" = \"b\"\n",
    )
    .unwrap();
    let (passed, text) = run(&file, &[]);
    assert!(!passed);
    assert!(
        text.contains("line.tes:3: assertion was false: left \"a\", right \"b\""),
        "{text}"
    );
}

#[test]
fn missing_tests_are_written_once_and_catch_their_changes() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("write.tes");
    let source = r#"type Order ← Before | Same | After
order(a, b) : String × String → Order ← if a < b then Before() else if a = b then Same() else After()
crlf(line) : Bytes → Bool ← length(line) > 0 and line[0] = 13
size(n) : Int → Int ← if n < 0 then 0 - n else n

test "order case 1"
  assert order("a", "b") = Before()
test "typical"
  assert crlf(encodeUtf8("\r"))
  assert not crlf(encodeUtf8("a"))
  assert size(-1) = 1"#;
    fs::write(&file, source).unwrap();
    let (_, text) = run(&file, &["--mutate", "--write"]);
    let written = fs::read_to_string(&file).unwrap();
    let added = written.strip_prefix(source).expect("only appends");
    // One test covers both comparisons. The name "order case 1" was taken.
    assert_eq!(
        added,
        r#"

# Unreviewed: no other test notices `≤` instead of `<` on line 2, or `≠` instead of `=` on line 2.
# This is the answer now. If it is right, delete this comment.
test "order case 2"
  assert order("", "") = Same()

# Unreviewed: no other test notices `≥` instead of `>` on line 3.
# This is the answer now. If it is right, delete this comment.
test "crlf case 1"
  assert not crlf(encodeUtf8(""))
"#,
        "{text}"
    );
    assert!(
        text.contains("added tests: 2, which catch 3 of the 4 surviving changes"),
        "{text}"
    );
    assert!(run(&file, &[]).0);
    // Only the harmless change is left, so nothing more is added.
    let (_, text) = run(&file, &["--mutate", "--write"]);
    assert!(text.contains("added tests: 0"), "{text}");
    assert_eq!(fs::read_to_string(&file).unwrap(), written);
}

#[test]
fn a_surviving_change_comes_with_an_input_that_shows_it() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("gaps.tes");
    fs::write(
        &file,
        r#"
long(word) : String → Bool ← length(word) > 3
label(word) : String → String ← if long(word) then "long" else "short"
size(n) : Int → Int ← if n < 0 then 0 - n else n
trimmed(line) : Seq Int → Seq Int ←
  last ← length(line) - 1
  if last ≥ 0 and line[last] = 13 then slice(0, last, line) else line
clean(line) : Seq Int → Result (Seq Int) String ←
  if line[0] = 13 and length(line) > 1 then Err("starts with a return") else Ok(trimmed(line))

test "typical"
  assert label("abcde") = "long"
  assert label("a") = "short"
  assert size(-2) = 2
  assert size(3) = 3
  assert clean([1, 13]) = Ok([1])
  assert clean([1, 2]) = Ok([1, 2])
  assert not isOk(clean([13, 1]))
"#,
    )
    .unwrap();
    let (_, text) = run(&file, &["--mutate", "--json"]);
    let report: Value = serde_json::from_str(&text).unwrap_or_else(|_| panic!("{text}"));
    let survivors: Vec<_> = report["mutants"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|mutant| mutant["status"] == "surviving")
        .map(|mutant| (mutant["site"]["line"].as_u64().unwrap(), &mutant["search"]))
        .collect();
    let lines: Vec<_> = survivors.iter().map(|(line, _)| *line).collect();
    assert_eq!(lines, [2, 4, 7, 9], "{text}");
    // Shown through the caller, not only in the function that has the operator.
    let long = &survivors[0].1["difference"];
    assert_eq!(long["function"], "label");
    assert_eq!(long["input"], "word = \"aaa\"");
    assert_eq!(long["original"], "\"short\"");
    assert_eq!(long["changed"], "\"long\"");
    // -0 is 0, so the change does nothing, although it was reached.
    let size = survivors[1].1;
    assert!(size.get("difference").is_none(), "{text}");
    assert!(size["reached"].as_u64().unwrap() > 0);
    // Only a single return shows this one.
    let trimmed = &survivors[2].1["difference"];
    assert_eq!(trimmed["input"], "line = [13]");
    let (_, text) = run(&file, &["--mutate"]);
    assert!(
        text.contains("  no test covers label: word = \"aaa\"\n    original: \"short\"\n    changed:  \"long\"\n"),
        "{text}"
    );
    assert!(
        text.contains("no difference found through size: "),
        "{text}"
    );
}

#[test]
fn mutation_changes_typed_code_and_runs_properties() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("typed.tes");
    fs::write(
        &file,
        r#"
add(x, y) ← x + y
long(word) : String → Bool ← length(word) > 3
flag(word) : String → Bool ← word = "-a" or word = "-b"
count(words) : Seq String → Int ← fold((n, word) ↦ n + length(word), 0, words)
last(n) : Int → Result Int Int ← loopFuel(i ↦ if i < n then Continue(i + 1) else Stop(i), 100000000, 0)
short(word) : String → Bool ← length(word) < 2

test "numbers"
  assert add(1, 2) = 3
  assert last(3) = Ok(3)

test "text"
  assert long("abcd")
  assert not long("ab")
  assert flag("-a")
  assert flag("-b")
  assert fold((n, word) ↦ n + length(word), 0, ["a"]) = 1

property "count"
  for word: String
    assert count([word, "x"]) = length(word) + 1

property "a helper that requires uses"
  for word: String
    requires short(word)
    assert length(word) ≤ 1
"#,
    )
    .unwrap();
    let (passed, text) = run(&file, &["--mutate", "--json"]);
    let report: Value = serde_json::from_str(&text).unwrap_or_else(|_| panic!("{text}"));
    assert!(!passed, "{text}");
    assert_eq!(report["baseline_cases"], 4);
    assert_eq!(report["excluded_properties"], 0);
    let found: Vec<_> = report["mutants"]
        .as_array()
        .unwrap()
        .iter()
        .map(|mutant| {
            let text = |key: &str| mutant[key].as_str().unwrap().to_owned();
            let line = mutant["site"]["line"].as_u64().unwrap();
            (line, text("original"), text("replacement"), text("status"))
        })
        .collect();
    let expected = [
        (2, "add", "subtract", "killed"),
        // No test uses a word of exactly three letters.
        (3, "greater", "greater_or_equal", "surviving"),
        (4, "equal", "unequal", "killed"),
        (4, "or", "and", "killed"),
        (4, "equal", "unequal", "killed"),
        (5, "add", "subtract", "killed"),
        (6, "less", "less_or_equal", "killed"),
        // Counting down never reaches the end.
        (6, "add", "subtract", "timed_out"),
        // The change lets through words that the original rejects.
        (7, "less", "less_or_equal", "killed"),
    ]
    .map(|(line, from, to, status)| (line, from.into(), to.into(), status.into()));
    assert_eq!(found, expected, "{text}");
}

fn property(generators: &str, body: &str) -> (String, String) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("rule.tes");
    fs::write(
        &file,
        format!("{HELPERS}\nproperty \"rule\"\n  for {generators}\n    {body}\n"),
    )
    .unwrap();
    let (_, text) = run(&file, &["--json"]);
    let report: Value = serde_json::from_str(&text).unwrap_or_else(|_| panic!("{text}"));
    let case = &report["cases"][0];
    (
        case["status"].as_str().unwrap().to_owned(),
        case["detail"].as_str().unwrap_or_default().to_owned(),
    )
}

#[test]
fn properties_draw_and_reduce_typed_values() {
    for (generators, body, detail) in [
        ("n : Int", "assert n < 10", "fails for n = 10"),
        (
            "s : String",
            "assert length(s) < 3",
            "fails for s = \"aaa\"",
        ),
        (
            "words : Seq String",
            "assert length(words) < 2",
            "fails for words = [\"\", \"\"]",
        ),
        (
            "shape : Shape",
            "assert area(shape) = 0",
            "fails for shape = Box(⟨w: 1 ∥ h: 1⟩)",
        ),
        (
            "item : ⟨name: String ∥ size: Option Int⟩",
            "assert item.size = None()",
            "fails for item = ⟨name: \"\" ∥ size: Some(0)⟩",
        ),
        (
            "pair : (Int, Bool), found : Result Int String",
            "assert isOk(found)",
            "fails for pair = (0, false), found = Err(\"\")",
        ),
        (
            "counts : Map String Int",
            "assert counts = counted([\"\"])",
            "fails for counts = Map []",
        ),
        ("x : F64", "assert x < 2.5", "fails for x = 3"),
    ] {
        let found = property(generators, body);
        assert_eq!(found, ("failed".into(), detail.into()), "{body}");
    }
}

#[test]
fn properties_try_the_words_in_the_program() {
    let (status, detail) = property("word : String", "assert word ≠ \"--verbose\"");
    assert_eq!(status, "failed");
    assert_eq!(detail, "fails for word = \"--verbose\"");
}

#[test]
fn requirements_reject_draws_and_survive_reduction() {
    let (status, detail) = property(
        "word : String, at : Int",
        "requires 0 ≤ at < length(word)\n    assert at < 2",
    );
    assert_eq!(status, "failed");
    assert_eq!(detail, "fails for word = \"aaa\", at = 2");

    let (status, _) = property(
        "word : String, at : Int",
        "requires 0 ≤ at ≤ length(word)\n    assert length(slice(0, at, word)) = at",
    );
    assert_eq!(status, "passed");

    // A failing requirement says nothing about the rule.
    let found = property(
        "words : Seq String",
        "requires words[0] = \"a\"\n    assert false",
    );
    assert_eq!(
        found,
        (
            "inconclusive".into(),
            "property requirement could not be evaluated".into()
        )
    );

    let (status, detail) = property("n : Int", "assert n = n\n    requires n > 0");
    assert_eq!(status, "failed");
    assert!(detail.contains("requires must come first"), "{detail}");
}

#[test]
fn properties_explain_what_they_cannot_draw() {
    let (status, detail) = property("xs : Vec Int n", "assert length(xs) = n");
    assert_eq!(status, "unsupported");
    assert!(detail.contains("use Seq"), "{detail}");

    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("opaque.tes");
    fs::write(
        &file,
        "use std.csv as csv\n\nproperty \"opaque\"\n  for reader : csv.Reader\n    assert true\n",
    )
    .unwrap();
    let (_, text) = run(&file, &[]);
    assert!(text.contains("Reader is opaque"), "{text}");
}

#[test]
fn a_seed_repeats_a_failure() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("seed.tes");
    for number in ["Int", "I64"] {
        let source = format!(
            "property \"sum\"\n  for a : {number}, b : {number}\n    assert a + b = b + a\n"
        );
        fs::write(&file, source).unwrap();
        let first = run(&file, &["--seed", "7"]);
        assert!(first.1.contains("integer overflow"), "{}", first.1);
        assert_eq!(run(&file, &["--seed", "7"]), first);
    }
}

#[test]
fn csv_rules_hold() {
    let rules = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/csv-rules.tes");
    for seed in ["0", "1", "2"] {
        let (passed, text) = run(&rules, &["--seed", seed]);
        assert!(passed && text.contains("unit: 2 passed"), "{text}");
    }
}
