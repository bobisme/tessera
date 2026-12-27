//! `f(x: Int) → Int` means the same as `f(x) : Int → Int`.
use std::{fs, path::Path, process::Command};

fn tessera(dir: &Path, args: &[&str]) -> (bool, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    let text = String::from_utf8([output.stdout, output.stderr].concat()).unwrap();
    (output.status.success(), text)
}

const BESIDE: &str = r#"zero() → Int ← 0

pick(both: (Int, Int), r: ⟨a: Int ∥ b: String⟩)
  → Int
  spec
    ensures result ≥ 1
  ← if r.a > 1 then r.a else 1

grow(x: Int, n: Int) → Int ← x + n + zero()

dot(xs: Vec Int n, ys: Vec Int n) → Int ← sum (xs * ys)

main(n: Int) → Int ← grow(n, pick((1, 2), ⟨a: 3 ∥ b: "x"⟩))

test "grow"
  assert grow(1, 2) = 3
"#;

const AFTER: &str = r#"zero() : () → Int ← 0

pick(both, r) : (Int, Int) × ⟨a: Int ∥ b: String⟩
  → Int
  spec
    ensures result ≥ 1
  ← if r.a > 1 then r.a else 1

grow(x, n) : Int × Int → Int ← x + n + zero()

dot(xs, ys) : Vec Int n × Vec Int n → Int ← sum (xs * ys)

main(n) : Int → Int ← grow(n, pick((1, 2), ⟨a: 3 ∥ b: "x"⟩))

test "grow"
  assert grow(1, 2) = 3
"#;

#[test]
fn both_forms_check_run_and_test_alike() {
    let dirs = [BESIDE, AFTER].map(|source| {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("x.tes"), source).unwrap();
        fs::write(dir.path().join("in"), "4").unwrap();
        dir
    });
    for (args, expected) in [
        (
            &["check", "x.tes"][..],
            "pick: no counterexample in 256 inputs",
        ),
        (&["run", "x.tes", "in"], "7"),
        (&["test", "x.tes"], "1 passed"),
        (&["effects", "x.tes"], "pick\n"),
        (&["fmt", "--check", "x.tes"], ""),
    ] {
        let [beside, after] = dirs.each_ref().map(|dir| {
            let (ok, text) = tessera(dir.path(), args);
            let text = text.replace(dir.path().to_str().unwrap(), "");
            assert!(ok, "{args:?}: {text}");
            text
        });
        assert!(beside.contains(expected), "{args:?}: {beside}");
        assert_eq!(beside, after, "{args:?}");
    }
}

#[test]
fn exports_show_types_beside_names() {
    let dir = tempfile::tempdir().unwrap();
    let source = "pub dot(xs, ys) : Vec Int n × Vec Int n → Int ← sum (xs * ys)\npub zero() : () → Int ← 0\n";
    fs::write(dir.path().join("x.tes"), source).unwrap();
    let (ok, text) = tessera(dir.path(), &["exports", "x.tes"]);
    assert!(ok, "{text}");
    assert!(
        text.contains("pub dot(xs: Vec Int n, ys: Vec Int n) → Int\n"),
        "{text}"
    );
    assert!(text.contains("pub zero() → Int\n"), "{text}");
}

#[test]
fn formatting_and_renaming_follow_the_parameter() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("x.tes");
    fs::write(
        &file,
        "f(count:Int , r : ⟨count: Int⟩)→Int←count + r.count\n",
    )
    .unwrap();
    assert!(tessera(dir.path(), &["fmt", "x.tes"]).0);
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "f(count: Int, r: ⟨count: Int⟩) → Int ← count + r.count\n"
    );
    assert!(tessera(dir.path(), &["rename", "x.tes", "1:3", "total"]).0);
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "f(total: Int, r: ⟨count: Int⟩) → Int ← total + r.count\n"
    );
}

#[test]
fn mistakes_are_explained_where_they_are() {
    let dir = tempfile::tempdir().unwrap();
    for (source, message) in [
        (
            "f(a: Int, b) → Int ← a",
            "1:11: give every parameter a type, or none of them",
        ),
        (
            "f(a: Int) ← a",
            "1:11: expected '→' and a result type after typed parameters",
        ),
        (
            "f(a: Int) : Int → Int ← a",
            "1:11: expected '→' and a result type after typed parameters",
        ),
        (
            "f(a: Int × Int) → Int ← 1",
            "1:10: put parentheses around a parameter type that contains '×'",
        ),
        ("f(a: ) → Int ← 1", "1:6: expected a type after ':'"),
        ("f(a: Int) → ← 1", "1:11: missing type after '→'"),
        ("f(a: Int, a: Int) → Int ← 1", "1:11: duplicate parameter"),
    ] {
        fs::write(dir.path().join("x.tes"), source).unwrap();
        let (ok, text) = tessera(dir.path(), &["check", "x.tes"]);
        assert!(!ok && text.contains(message), "{source}: {text}");
    }
}

/// An alias inside another type keeps its grouping (bn-2k6y).
#[test]
fn an_alias_is_one_argument() {
    let dir = tempfile::tempdir().unwrap();
    let source = "type Rows ← Seq (Seq Int)\nf(n: Int) → Result Rows String ← Ok([[n]])\nmain(n: Int) → Option Rows ←\n  match f(n)\n    Ok(rows) → Some(rows)\n    Err(_) → None()\n";
    fs::write(dir.path().join("x.tes"), source).unwrap();
    fs::write(dir.path().join("in"), "4").unwrap();
    let (ok, text) = tessera(dir.path(), &["run", "x.tes", "in"]);
    assert!(ok && text.contains("Some([[4]])"), "{text}");
}

/// The forms that `tessera::rewrite` replaces mean the same until they go (bn-3lzjl).
// rewrite:keep, this is about the text itself.
#[test]
fn older_forms_mean_what_the_newer_ones_do() {
    let dir = tempfile::tempdir().unwrap();
    let old = "use std.seq as seq

less(a, b) : Int × Int → Int ← b - a

apply(f, x)
  : (Int → Int) × Int
  → Int
  ← f(x)

nothing() : () → Int ← 4

main(xs) : Seq Int → (Int, Int, Int, Bool) ←
  total ← sum xs
  (total → less(1), apply(x ↦ x + 1, length xs), nothing(), xs → seq.contains(3))
";
    let new = tessera::rewrite::rewrite(old).unwrap();
    assert!(new.left.is_empty(), "{:?}", new.left);
    for form in [" as seq", ") :", "sum xs", "length xs", "less(1)", ": ()"] {
        assert!(
            old.contains(form) && !new.text.contains(form),
            "{form}: {}",
            new.text
        );
    }
    let file = dir.path().join("x.tes");
    for text in [old, &new.text] {
        fs::write(&file, text).unwrap();
        fs::write(dir.path().join("in.json"), "[[1, 2, 3]]").unwrap();
        let (ok, out) = tessera(dir.path(), &["run", "x.tes", "in.json"]);
        assert!(
            ok && out.trim() == "⟨result: (5, 4, 4, true)⟩",
            "{text}{out}"
        );
    }
}
