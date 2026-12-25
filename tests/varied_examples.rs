//! `test --examples` with properties: inputs made by varying the examples.
use std::{fs, path::Path, process::Command, time::Instant};

/// Stock keeping. `take` has a mistake: it lets the last one go below zero.
const STOCK: &str = r#"use std.collections as collections
use std.text as text

number(word: String) → Result Int String ← match text.parseInt(word)
  Ok(n) if n ≥ 0 → Ok(n)
  _ → Err(f"bad number {word}")

step(stock: Map String Int, line: String) → Result (Map String Int) String ←
  match text.words(line)
    ["add", name, word] → Ok(mapInsert(name, getOr(collections.mapLookup(name, stock), 0) + number(word)?, stock))
    ["take", name, word] →
      n ← number(word)?
      have ← getOr(collections.mapLookup(name, stock), 0)
      if n > have + 1 then Err(f"only {have} {name}")
      else Ok(mapInsert(name, have - n, stock))
    ["burn", name] → Ok(mapInsert(name, 0, stock))
    _ → Err(f"cannot read {line}")

pub main(input: String) → Result String String ←
  empty : Map String Int ← mapFromEntries([])
  stock ← tryFold(step, empty, text.lines(input))?
  Ok(text.joinWith("\n", map(((name, n)) ↦ f"{name} {n}", mapEntries(stock))))
"#;

const RULES: &str = r#"
okText(r: Result String String) → String ← match r
  Ok(t) → t
  Err(_) → ""

property "no stock is negative"
  for input: String
    assert not(text.contains(okText(main(input)), " -"))

property "sums"
  for a: Int, b: Int
    assert a - b = 0 - (b - a)
"#;

const CASES: &str = r#"[
  {"input": "add nails 40\nadd bolts 7\ntake nails 12\n", "output": "nails 28\nbolts 7"},
  {"input": "add glue 3\ntake glue 9\n", "output": {"err": "only 3 glue"}}
]"#;

fn folder(files: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for (name, text) in files {
        fs::write(dir.path().join(name), text).unwrap();
    }
    dir
}

fn test(dir: &Path, args: &[&str]) -> (Option<i32>, String, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .current_dir(dir)
        .arg("test")
        .args(args)
        .output()
        .unwrap();
    let text = |bytes| String::from_utf8(bytes).unwrap();
    (
        output.status.code(),
        text(output.stdout),
        text(output.stderr),
    )
}

#[test]
fn a_property_fails_on_a_varied_example_and_shows_it_as_text() {
    let program = format!("{STOCK}{RULES}");
    let dir = folder(&[("stock.tes", &program), ("cases.json", CASES)]);
    let (code, out, err) = test(dir.path(), &["stock.tes", "--examples", "cases.json"]);
    assert_eq!(code, Some(1), "{out}{err}");
    // Reduced to a line or two, with real line breaks.
    let start = "FAIL src/stock::property \"no stock is negative\"\n  input:\n    ";
    let input = out.strip_prefix(start).unwrap_or_else(|| panic!("{out}"));
    let (input, rest) = input.split_once("\n  main returns:\n").unwrap();
    assert!(
        input.lines().count() < 4 && input.contains("take "),
        "{out}"
    );
    assert!(rest.contains(" -1\n  stock.tes:"), "{out}");
    let last = out.lines().last().unwrap();
    assert_eq!(
        last,
        "examples of main: 2 passed; 0 failed; properties on 1000 varied inputs (seed 0): 0 passed; 1 failed; test blocks not run: 1"
    );
    // The same seed gives the same run.
    let again = test(
        dir.path(),
        &["stock.tes", "--examples", "cases.json", "--seed", "0"],
    );
    assert_eq!(again.1, out);
}

#[test]
fn json_has_the_input_the_output_and_the_seed() {
    let program = format!("{STOCK}{RULES}");
    let dir = folder(&[("stock.tes", &program), ("cases.json", CASES)]);
    let args = [
        "stock.tes",
        "--examples",
        "cases.json",
        "--json",
        "--seed",
        "7",
        "--inputs",
        "300",
    ];
    let (code, out, _) = test(dir.path(), &args);
    assert_eq!(code, Some(1));
    let report: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(report["tests_not_run"], 1);
    let varied = &report["varied"];
    assert_eq!(
        (&varied["seed"], &varied["inputs"]),
        (&7.into(), &300.into())
    );
    let property = &varied["properties"][0];
    assert_eq!(property["status"], "failed");
    let example = &property["counterexample"];
    assert_eq!(example["names"], serde_json::json!(["input"]));
    assert!(example["input"][0].as_str().unwrap().contains("take "));
    assert!(example["output"]["ok"].as_str().unwrap().contains(" -1"));
}

#[test]
fn properties_of_a_file_beside_the_tool_run_and_reach_is_reported() {
    let right = STOCK.replace("have + 1", "have");
    let rules = format!("use stock (main)\nuse std.text as text\n{RULES}");
    let dir = folder(&[
        ("stock.tes", &right),
        ("stock_rules.tes", &rules),
        (
            "other.tes",
            "property \"broken\"\n  for input: String\n    assert nothing(input)\n",
        ),
        ("cases.json", CASES),
    ]);
    let (code, out, err) = test(dir.path(), &["stock.tes", "--examples", "cases.json"]);
    assert_eq!(code, Some(0), "{out}{err}");
    assert!(err.is_empty(), "{err}");
    // No example says `burn`, and nothing in them leads to it.
    let line = 1 + STOCK
        .lines()
        .position(|line| line.contains("burn"))
        .unwrap();
    let reach = format!("branches that no input reached: stock.tes:{line}\n");
    assert!(out.starts_with(&reach), "{out}");
    assert!(
        out.contains("properties on 1000 varied inputs (seed 0): 1 passed; 0 failed"),
        "{out}"
    );
}

#[test]
fn without_a_fitting_property_only_the_examples_run() {
    let program = format!(
        "{STOCK}{}",
        RULES
            .replace("input: String", "input: Bool")
            .replace("main(input)", "Ok(f\"{input}\")")
    );
    let dir = folder(&[("stock.tes", &program), ("cases.json", CASES)]);
    let (code, out, err) = test(dir.path(), &["stock.tes", "--examples", "cases.json"]);
    assert_eq!(code, Some(0), "{out}{err}");
    assert_eq!(
        out,
        "examples of main: 2 passed; 0 failed; test blocks not run: 2\n"
    );
}

#[test]
fn several_parameters_vary_in_their_own_shape() {
    let program = r#"
main(words: Seq String, k: Int) → Int ← length(words) + (if k > 40 then 0 - 100 else k)

property "at least the words"
  for words: Seq String, k: Int
    requires k ≥ 0
    assert main(words, k) ≥ length(words)
"#;
    let cases =
        r#"[{"input": [["a", "b"], 3], "output": 5}, {"input": [["c"], 40], "output": 41}]"#;
    let dir = folder(&[("p.tes", program), ("cases.json", cases)]);
    let (code, out, err) = test(dir.path(), &["p.tes", "--examples", "cases.json"]);
    assert_eq!(code, Some(1), "{out}{err}");
    assert!(
        out.contains("\n  words: []\n  k: 41\n  main returns: -100\n"),
        "{out}"
    );
}

#[test]
fn a_loop_as_long_as_a_number_in_the_input_ends() {
    let program = r#"use std.text as text

main(input: String) → Int ← match text.parseInt(text.trim(input))
  Ok(n) if n ≤ 9000000000000000000 → sum(filter(i ↦ quotient(i, 2) × 2 = i, map(i ↦ i × 3, 0..<n)))
  _ → 0

property "not negative"
  for input: String
    assert main(input) ≥ 0
"#;
    let cases = r#"[{"input": "10\n", "output": 60}]"#;
    let dir = folder(&[("p.tes", program), ("cases.json", cases)]);
    let start = Instant::now();
    let (code, out, err) = test(dir.path(), &["p.tes", "--examples", "cases.json"]);
    assert_eq!(code, Some(0), "{out}{err}");
    assert!(start.elapsed().as_secs() < 20, "{:?}", start.elapsed());
}

/// Refuses a minute before the last one. A sixth visit is a mistake.
const DOOR: &str = r#"use std.text as text

step((last, inside, visits): (Int, Bool, Int), line: String) → Result (Int, Bool, Int) String ←
  match text.words(line)
    [word, action] →
      now ← mapErr(_ ↦ "bad minute", text.parseInt(word))?
      if now < last then Err("too early")
      else if action = "in" and not(inside) then Ok((now, true, visits + 1))
      else if action = "out" and inside then Ok((now, false, visits))
      else Err("cannot do that")
    _ → Err("cannot read")

pub main(input: String) → Result Int String ←
  (_, _, visits) ← tryFold(step, (0, false, 0), text.lines(input))?
  Ok(visits)

property "at most five visits"
  for input: String
    assert match main(input)
      Ok(n) → n < 6
      Err(_) → true
"#;

#[test]
fn a_longer_log_keeps_its_minutes_in_order() {
    let cases = r#"[
  {"input": "485 in\n500 out\n730 in\n1010 out\n", "output": 2},
  {"input": "600 in\n615 out\n", "output": 1},
  {"input": "700 in\n650 out\n", "output": {"err": "too early"}}
]"#;
    let dir = folder(&[("door.tes", DOOR), ("cases.json", cases)]);
    for seed in ["0", "1", "2"] {
        let args = ["door.tes", "--examples", "cases.json", "--seed", seed];
        let (code, out, err) = test(dir.path(), &args);
        assert_eq!(code, Some(1), "{out}{err}");
        assert!(out.contains("examples of main: 3 passed"), "{out}");
    }
}
