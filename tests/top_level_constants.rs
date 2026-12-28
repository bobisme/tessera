//! `limit ← 100` at top level is a value, and `total ← sum` a function
//! (bn-3gtxq).
use std::{fs, path::Path, process::Command};
use tessera::language::Language;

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

fn value(source: &str, input: &str) -> String {
    let (ok, text) = run(source, input);
    assert!(ok, "{source}\n{text}");
    // A warning can come after the result.
    let result = text.lines().next().unwrap();
    let result = result.strip_prefix("⟨result: ").unwrap();
    result.strip_suffix('⟩').unwrap().to_owned()
}

const PROGRAM: &str = r#"type Color ← Red | Green | Mix(Int)

limit ← 100
typed : Int ← limit × 2
names : Seq String ← ["a","b"]
base : Color ← Mix(3)
plain ← Green
config ← ⟨size: 3 ∥ label: "x"⟩
size ← match config.size
  3 → "three"
  _ → "other"
squares ←
  xs ← [1,2,3]
  map(x ↦ x × x, xs)
broken ← quotient(1, 0)
older() ← 7
total ← sum

isBase(c: Color) → Bool ← c = base or c = plain

main(n: Int) → (Int, Seq String, String, Bool, Int) ←
  first ← if n > 5 then broken else n + limit + typed + older()
  (first, names, size, isBase(Mix(n)), total(squares) + sum(map(x ↦ x + limit, [n])))
"#;

const INPUTS: [&str; 3] = ["[3]", "[5]", "[6]"];

#[test]
fn they_are_values() {
    assert_eq!(
        value(PROGRAM, "[3]"),
        r#"(310, ["a", "b"], "three", true, 117)"#
    );
    // A constant that fails does so where it is used.
    let (ok, text) = run(PROGRAM, "[6]");
    assert!(!ok && text.contains("division by zero"), "{text}");
    let (ok, text) = on(&["check", "p.tes", "--no-lean"], PROGRAM, "");
    assert!(ok, "{text}");
    assert_eq!(
        tessera::format::format(PROGRAM, Language::Today).unwrap(),
        PROGRAM
    );
    let tree = tessera::syntax_tree::parse(PROGRAM, Language::Today);
    assert!(tree.problems.is_empty(), "{:?}", tree.problems);
}

#[test]
fn the_body_decides() {
    // The input is one vector, or an argument list with one.
    for (source, input, expected) in [
        ("total ← sum\nf(xs) ← total(xs)", "[[1, 2, 3]]", "6"),
        (
            "low ← take(2)\nf(xs) ← low(sort(xs))",
            "[[3, 1, 2]]",
            "[1, 2]",
        ),
        ("all ← sum\nsame ← all\nf(xs) ← same(xs)", "[[1, 3]]", "4"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("p.tes"), source).unwrap();
        fs::write(dir.path().join("in"), input).unwrap();
        let (ok, text) = tessera(dir.path(), &["run", "p.tes", "in"]);
        assert!(ok, "{source}\n{text}");
        assert_eq!(text.trim(), format!("⟨result: {expected}⟩"), "{source}");
    }
    // Functions are not combined without a name for their input (bn-ym6f9).
    for (source, message) in [
        (
            "mean ← sum ÷ length",
            "p.tes:1:1: 'mean' combines functions without a name for their input; write mean(xs) ← sum(xs) ÷ length(xs)",
        ),
        (
            "f(xs) ← low(xs)\nlow ← sort → take(2)",
            "p.tes:2:1: 'low' combines functions without a name for their input; write low(xs) ← xs → sort → take(2)",
        ),
        (
            "f ← ⟨a: sum ∥ b: length⟩",
            "write f(xs) ← ⟨a: sum(xs) ∥ b: length(xs)⟩",
        ),
        ("mean ←\n  s ← sum\n  s ÷ length", "write mean(xs) ← …"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("p.tes"), source).unwrap();
        fs::write(dir.path().join("in"), "1 2 3").unwrap();
        for command in [
            &["run", "p.tes", "in"][..],
            &["check", "p.tes", "--no-lean"],
        ] {
            let (ok, text) = tessera(dir.path(), command);
            assert!(!ok && text.contains(message), "{source}\n{text}");
        }
    }
    for (constant, expected) in [
        ("c ← [3, 1] → sort → sum", "4"),
        ("c ← length([1, 2])", "2"),
        ("add(a, b) ← a + b\nc ← add(1, 2)", "3"),
        ("twice(f, x) ← f(f(x))\nc ← twice(x ↦ x + 1, 3)", "5"),
        ("now() ← 7\nc ← now()", "7"),
        ("c ←\n  (length, rest) ← (4, 5)\n  length + rest", "9"),
        ("b ← 2\nc ← if b > 1 then b else 0", "2"),
        ("c ← sum(1..=4)", "10"),
        ("c : Int\n  spec\n    ensures result > 0\n  ← 100", "100"),
        ("type Id ← Int\nc : Id ← 1", "1"),
    ] {
        let source = format!("{constant}\n\nmain(n: Int) → Int ← c + n\n");
        assert_eq!(value(&source, "[0]"), expected, "{source}");
    }
}

#[test]
fn mistakes_are_explained() {
    let called = "'limit' is a value, not a function; write 'limit' without parentheses";
    let now = "'now' is a function; write 'now()' to call it";
    let time = "use std.time as time\n";
    for (source, message) in [
        ("limit ← 100\nmain(n: Int) → Int ← limit(n)", format!("p.tes:2:26: {called}")),
        ("limit ← 100\nmain(n: Int) → Int ← limit()", format!("p.tes:2:26: {called}")),
        ("limit : Int ← 100\nmain(n: Int) → Int ← n → limit", format!("p.tes:2:32: {called}")),
        ("limit ← 100\nf(xs) ← limit(xs)", format!("p.tes:2:11: {called}")),
        ("now() ← 7\nmain(n: Int) → Int ← n + now", format!("p.tes:2:30: {now}")),
        ("now() → Int ← 7\nmain(n: Int) → Int ← now", format!("p.tes:line 2: {now}")),
        ("now() → Int ← 7\nadd(a: Int, b: Int) → Int ← a + b\nmain(n: Int) → Int ← add(n, now)", format!("p.tes:line 3: {now}")),
        ("now() → Seq Int ← [7]\nmain(n: Int) → Int ← length(now)", format!("p.tes:line 2: {now}")),
        ("now() ← 7\nlater ← now\nmain(n: Int) → Int ← later", format!("p.tes:2:11: {now}")),
        ("total : Int ← sum\nmain(n: Int) → Int ← n", "p.tes:1:1: the type of 'total' has no '→', so it names a value, but its body is a function".into()),
        ("a ← b + 1\nb ← a + 1\nmain(n: Int) → Int ← a", "recursive call cycle: a at p.tes:1:7 → b at p.tes:2:7 → a".into()),
        (&format!("{time}start ← time.monotonicNow()\nmain(n: Int) → Int ← n"), "p.tes:2:1: 'start' is a value, so it cannot have the effect 'time.monotonic'; write 'start() ← …' to make it a function: time.monotonicNow at p.tes:2:11".into()),
        (&format!("{time}clock() ← time.monotonicNow()\nstart ← clock()\nmain(n: Int) → Int ← n"), "p.tes:3:1: 'start' is a value, so it cannot have the effect 'time.monotonic'".into()),
    ] {
        let (ok, text) = run(source, "[1]");
        assert!(!ok && text.contains(&message), "{source}\n{text}");
    }
    let (ok, text) = run("main ← 5", "");
    assert!(
        !ok && text.contains("needs a result type, as in main() → Int ← …"),
        "{text}"
    );
    assert_eq!(value("main : Int ← 5", "[]"), "5");
    let (ok, text) = on(
        &["check", "p.tes"],
        "limit : Int ← \"x\"\nmain(n: Int) → Int ← n",
        "",
    );
    assert!(
        !ok && text.contains("p.tes:limit: p.tes:line 1: expected result: Int"),
        "{text}"
    );
}

#[test]
fn other_modules_and_tests_can_use_them() {
    let dir = tempfile::tempdir().unwrap();
    let write = |name: &str, text: &str| fs::write(dir.path().join(name), text).unwrap();
    write(
        "shared.tes",
        "pub type Color ← Red | Green\npub limit ← 100\npub base : Color ← Green\npub total ← sum\n",
    );
    write(
        "p.tes",
        "use shared (limit, base)\nuse shared as s\n\npub main(n: Int) → (Int, Bool) ← (n + limit + s.limit + s.total([1, 2]), base = s.Green)\n",
    );
    write("in", "[1]");
    let (ok, text) = tessera(dir.path(), &["run", "p.tes", "in"]);
    assert!(ok, "{text}");
    assert_eq!(text.trim(), "⟨result: (204, true)⟩");
    write(
        "p.tes",
        "use shared as s\nmain(n: Int) → Int ← s.limit(n)\n",
    );
    let (ok, text) = tessera(dir.path(), &["run", "p.tes", "in"]);
    assert!(!ok, "{text}");
    assert!(
        text.contains("p.tes:2:26: 's.limit' is a value, not a function"),
        "{text}"
    );
    let (ok, text) = tessera(dir.path(), &["exports", "shared.tes"]);
    assert!(ok && text.contains("base : Color"), "{text}");

    let source = "limit ← 100
name ← \"x\"

under(n: Int) → Int
  spec
    requires n < limit
    ensures result ≤ limit
  ← n

add(n) ← n + limit

test \"values\"
  assert add(1) = 101
  assert limit = 100

test \"text\"
  assert name = \"x\"

test under
  (limit - 1) ⇒ 99

property \"add\"
  for a : Int[0..9]
    assert add(a) = a + limit
";
    let (ok, text) = on(&["test", "p.tes"], source, "");
    assert!(ok && text.contains("4 passed; 0 failed"), "{text}");
    for wrong in [
        "test \"x\"\n  assert limit() = 100",
        "test limit\n  () ⇒ 100",
    ] {
        let (ok, text) = on(&["test", "p.tes"], &format!("limit ← 100\n\n{wrong}\n"), "");
        assert!(!ok && text.contains("'limit' is a value"), "{text}");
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
    let mut program = packaged.program("constants", PROGRAM);
    program.stock = false;
    let inputs = INPUTS.map(|input| ("", input));
    let runs = packaged.compare(&program, &inputs);
    let passed: Vec<_> = runs.iter().map(|run| run.status.success()).collect();
    assert_eq!(passed, [true, true, false]);
}
