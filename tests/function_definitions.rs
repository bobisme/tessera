//! `double ← x ↦ x × 2` and `inc ← add(1)` at top level are functions that
//! can be called, passed on and imported (bn-2d3l2).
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

fn on(args: &[&str], source: &str, input: &str) -> (bool, String) {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("p.tes"), source).unwrap();
    fs::write(dir.path().join("in"), input).unwrap();
    tessera(dir.path(), args)
}

fn run(source: &str, input: &str) -> (bool, String) {
    on(&["run", "p.tes", "in"], source, input)
}

const PROGRAM: &str = "double ← x ↦ x × 2
add(a, b) ← a + b
inc ← add(1)
both ← (a, b) ↦ a × 10 + b
swap ← ((a, b)) ↦ (b, a)
scaled ←
  k ← 3
  x ↦
    y ← x × k
    y + 1
again ← double
typed : Int → Int ← x ↦ x - 1
less : Int × Int → Int ← (a, b) ↦ a - b
share ← quotient(60)
total ← sum
doubles ← map(double)

main(n: Int) → (Int, Int, Seq Int, Int, (Int, Int), Int, Int) ←
  many ← doubles([n, 4])
  digits ← fold(both, 0, [1, 2, n])
  one ← n → inc → double → scaled
  (double(n), one, many, digits, swap((n, share(n))), again(typed(n)) + less(9, n), total(map(inc, many)))
";

const INPUTS: [&str; 3] = ["[3]", "[5]", "[0]"];

#[test]
fn they_can_be_called_and_passed_on() {
    let (ok, text) = run(PROGRAM, "[3]");
    assert!(ok, "{text}");
    assert_eq!(
        text.trim(),
        "⟨result: (6, 25, [6, 8], 123, (20, 3), 10, 16)⟩"
    );
    let (ok, text) = run(PROGRAM, "[0]");
    assert!(!ok && text.contains("division by zero"), "{text}");
    let (ok, text) = on(&["check", "p.tes", "--no-lean"], PROGRAM, "");
    assert!(ok, "{text}");
    assert!(
        text.contains("p.tes:double: checked at call sites"),
        "{text}"
    );
    for (source, input, expected) in [
        // The array evaluator, and entries.
        (
            "ordered ← xs ↦ xs → sort\nf(xs) ← ordered(xs)",
            "[[3, 1]]",
            "[1, 3]",
        ),
        ("low ← take 2\nf(xs) ← low(xs)", "[[3, 1, 2]]", "[3, 1]"),
        ("main ← xs ↦ sort(xs)", "[[3, 1]]", "[1, 3]"),
        ("main : Int → Int ← x ↦ x + 1", "[3]", "4"),
        (
            "twice(f, x) ← f(f(x))\ngo ← twice(x ↦ x + 1)\nmain : Int → Int ← go",
            "[3]",
            "5",
        ),
        // A lambda that ends in a function takes one argument at a time.
        (
            "curry ← a ↦ b ↦ a - b\nmain(n: Int) → Int ← curry(9)(n)",
            "[3]",
            "6",
        ),
    ] {
        let (ok, text) = run(source, input);
        assert!(ok, "{source}\n{text}");
        assert_eq!(text.trim(), format!("⟨result: {expected}⟩"), "{source}");
    }
}

/// Built-in functions with syntax of their own can wait for arguments too
/// (bn-sx1vw).
#[test]
fn built_in_functions_can_miss_arguments() {
    let dir = tempfile::tempdir().unwrap();
    let write = |name: &str, text: &str| fs::write(dir.path().join(name), text).unwrap();
    for (body, input, result, value, expected) in [
        ("map(double)", "Seq Int", "Seq Int", "[1, 2]", "[2, 4]"),
        (
            "map(map(double))",
            "Seq (Seq Int)",
            "Seq (Seq Int)",
            "[[1], [2]]",
            "[[2], [4]]",
        ),
        (
            "map(Some)",
            "Seq Int",
            "Seq (Option Int)",
            "[1]",
            "[Some(1)]",
        ),
        ("parMap(double)", "Seq Int", "Seq Int", "[1]", "[2]"),
        ("filter(x ↦ x > 1)", "Seq Int", "Seq Int", "[1, 2]", "[2]"),
        ("quotient(100)", "Int", "Int", "7", "14"),
        ("getOr(Some(3))", "Int", "Int", "4", "3"),
        ("where(false, 3)", "Int", "Int", "5", "5"),
        (
            "tryFold((s, x) ↦ if x > 2 then Err(x) else Ok(s + x), 0)",
            "Seq Int",
            "Result Int Int",
            "[1, 2]",
            "Ok(3)",
        ),
    ] {
        let double = "double(x: Int) → Int ← x × 2\n";
        write("in", &format!("[{value}]"));
        for program in [
            format!("{double}f ← {body}\nmain(x: {input}) → {result} ← f(x)\n"),
            format!("{double}main(x: {input}) → {result} ←\n  f ← {body}\n  x → f\n"),
            format!("{double}main : {input} → {result} ← {body}\n"),
        ] {
            write("p.tes", &program);
            let (ok, text) = tessera(dir.path(), &["run", "p.tes", "in"]);
            assert!(ok, "{program}\n{text}");
            assert_eq!(text.trim(), format!("⟨result: {expected}⟩"), "{program}");
        }
    }
    for (body, message) in [
        (
            "map(x ↦ x + \"a\")",
            "p.tes:line 1: add needs numbers, got Int and String\n  called from p.tes:line 2",
        ),
        (
            "map((a, b) ↦ a)",
            "p.tes:line 1: expected a callback accepting 1 arguments",
        ),
    ] {
        let source = format!("f ← {body}\nmain(x: Seq Int) → Seq Int ← f(x)\n");
        let (ok, text) = run(&source, "[[1]]");
        assert!(!ok && text.contains(message), "{source}\n{text}");
    }
    let source = "double(x: Int) → Int ← x × 2
pub half ← quotient(100)
twice ← map(double)

test \"calls\"
  assert half(7) = 14
  assert twice([1]) = [2]
  assert map(double)([1]) = [2]

test twice
  [1, 2] ⇒ [2, 4]
";
    let (ok, text) = on(&["test", "p.tes"], source, "");
    assert!(ok && text.contains("2 passed; 0 failed"), "{text}");
}

#[test]
fn errors_name_the_place() {
    for (source, message) in [
        (
            "double ← x ↦ x × \"a\"\nmain(n: Int) → Int ←\n  double(n)",
            "p.tes:line 1: multiply needs numbers, got Int and String\n  called from p.tes:line 3",
        ),
        (
            "add(a, b) ← a + b\nput ← add(\"a\")\nmain(n: Int) → Int ←\n  put(n)",
            "p.tes:line 1: add needs numbers, got String and Int\n  called from p.tes:line 2\n  called from p.tes:line 4",
        ),
        (
            "double ← x ↦ x\nmain(n: Int) → Int ← double()",
            "p.tes:line 2: double expects 1 arguments, got 0; missing arguments",
        ),
        (
            "double ← x ↦ x\nmain(n: Int) → Int ← double(n, 1)",
            "p.tes:line 2, byte 36: double: extra argument 2",
        ),
        (
            "both ← (a, b) ↦ a\nmain(n: Int) → Int ← both(n)",
            "p.tes:line 2: ",
        ),
        (
            "double : Int ← x ↦ x\nmain(n: Int) → Int ← n",
            "p.tes:1:1: the type of 'double' has no '→'",
        ),
        (
            "double : Int → Int ← (a, b) ↦ a\nmain(n: Int) → Int ← double(n)",
            "signature requires 1 arguments, declaration has 2",
        ),
        (
            "use std.time as time\nclock ← x ↦ x + length([time.monotonicNow()])\nstart ← clock(1)\nmain(n: Int) → Int ← n",
            "p.tes:3:1: 'start' is a value, so it cannot have the effect 'time.monotonic'",
        ),
    ] {
        let (ok, text) = run(source, "[1]");
        assert!(!ok && text.contains(message), "{source}\n{text}");
    }
    // A failure names the operation and the call.
    let source = "add(a, b) ← quotient(a, b)\nhalf ← x ↦ quotient(10, x)\nten ← add(10)\n\nmain(n: Int, which: Bool) → Int ←\n  if which then half(n)\n  else ten(n)\n";
    for (which, places) in [("true", [2, 6]), ("false", [1, 3])] {
        let input = format!("[0, {which}]");
        let (ok, text) = on(&["run", "--json", "p.tes", "in"], source, &input);
        assert!(!ok, "{text}");
        let start = text.find('{').unwrap();
        let mut values = serde_json::Deserializer::from_str(&text[start..]).into_iter();
        let failure: serde_json::Value = values.next().unwrap().unwrap();
        let failure = failure.get("failure").unwrap_or(&failure);
        let line = |key: &str| failure[key]["line"].as_u64().unwrap();
        assert_eq!(
            [line("declaration"), line("call")],
            places,
            "{which}: {text}"
        );
    }
}

#[test]
fn other_modules_and_tests_can_use_them() {
    let dir = tempfile::tempdir().unwrap();
    let write = |name: &str, text: &str| fs::write(dir.path().join(name), text).unwrap();
    write(
        "shared.tes",
        "add(a, b) ← a + b\npub double ← x ↦ x × 2\npub inc : Int → Int ← add(1)\n",
    );
    write(
        "p.tes",
        "use shared (double)\nuse shared as s\n\npub main(n: Int) → (Int, Seq Int) ← (s.inc(double(n)), map(s.double, [n]))\n",
    );
    write("in", "[4]");
    let (ok, text) = tessera(dir.path(), &["run", "p.tes", "in"]);
    assert!(ok, "{text}");
    assert_eq!(text.trim(), "⟨result: (9, [8])⟩");
    let (ok, text) = tessera(dir.path(), &["exports", "shared.tes"]);
    assert!(
        ok && text.contains("double") && text.contains("inc : Int → Int"),
        "{text}"
    );

    let source = "double ← x ↦ x × 2
add(a, b) ← a + b
inc ← add(1)
flip ← xs ↦ reverse(xs)

test \"calls\"
  assert double(3) = 6
  assert inc(3) = 4
  assert map(double, [1, 2]) = [2, 4]
  assert flip([1, 2]) = [2, 1]

test double
  (4) ⇒ 8

test flip
  [1, 2] ⇒ [2, 1]

property \"inc\"
  for a : Int[0..9]
    assert inc(a) = a + 1
";
    let (ok, text) = on(&["test", "p.tes"], source, "");
    assert!(ok && text.contains("4 passed; 0 failed"), "{text}");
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
        fs::write(dir.path().join("in"), input).unwrap();
        let output = Command::new(dir.path().join("p"))
            .stdin(fs::File::open(dir.path().join("in")).unwrap())
            .output()
            .unwrap();
        let (ok, expected) = tessera(dir.path(), &["run", "p.tes", "in"]);
        assert_eq!(output.status.success(), ok, "{input}: {output:?}");
        if ok {
            assert_eq!(String::from_utf8(output.stdout).unwrap(), expected);
        }
    }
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
    let mut program = packaged.program("functions", PROGRAM);
    program.stock = false;
    let inputs = INPUTS.map(|input| ("", input));
    let runs = packaged.compare(&program, &inputs);
    let passed: Vec<_> = runs.iter().map(|run| run.status.success()).collect();
    assert_eq!(passed, [true, true, false]);
}
