//! One run reports all errors that do not follow from each other (bn-2qphe).
use std::{fs, path::Path, process::Command};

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
