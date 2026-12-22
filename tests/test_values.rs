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
use std.test (assertNear)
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
            "assertNear(1.0, if first([\"a\"]) = None() then 0.0 else 1.0, 0.1, 0.1)",
            "std.test.assertNear is unavailable",
        ),
    ] {
        let found = cases(&format!("test \"wrong\"\n  {body}\n"));
        assert_eq!(found[0].0, "failed");
        assert!(found[0].1.contains(expected), "{found:?}");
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
fn mutation_skips_text_cases() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("mixed.tes");
    fs::write(
        &file,
        "add(x, y) ← x + y\n\ntest \"numbers\"\n  assert add(1, 2) = 3\n\ntest \"text\"\n  assert \"a\" = \"a\"\n",
    )
    .unwrap();
    let (passed, text) = run(&file, &["--mutate", "--json"]);
    let report: Value = serde_json::from_str(&text).unwrap_or_else(|_| panic!("{text}"));
    assert!(passed, "{text}");
    assert_eq!(report["baseline_cases"], 1);
    assert_eq!(report["excluded_values"], 1);
    assert_eq!(report["counts"]["killed"], 1);
}
