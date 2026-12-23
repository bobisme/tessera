//! Types over several lines, and checked calls on lines of their own.
use std::{fs, path::Path, process::Command};

fn tessera(dir: &Path, args: &[&str]) -> (bool, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    let text = String::from_utf8([output.stdout, output.stderr].concat()).unwrap();
    (output.status.success(), text.trim().into())
}

const TYPES: &str = r#"type Name ← String

type Shape ←
  | Circle(Int)
  # A comment between cases.
  | Named(⟨
      name: Name ∥  # and one inside
      parts: Seq Shape
    ⟩)

  | Empty

type Bounds ← ⟨
  low: Int ∥
  shape: Shape
⟩

type Old ← A(Int) |
  B(Name)
  | C

type Wrapper ←
  | Wrapper(Name)

size(shape: Shape) → Int ← match shape
  Circle(n) → n
  Named(r) → length(r.parts)
  Empty → 0

value(old: Old) → Int ← match old
  A(n) → n
  B(name) → length(name)
  C → 0

main(n: Int) → Int ←
  bounds ← ⟨low: n ∥ shape: Named(⟨name: "x" ∥ parts: [Circle(n), Empty]⟩)⟩
  word ← match Wrapper("four")
    Wrapper(w) → w
  size(bounds.shape) + value(B(word))
"#;

#[test]
fn types_continue_on_indented_lines() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    fs::write(dir.join("main.tes"), TYPES).unwrap();
    fs::write(dir.join("input"), "5").unwrap();
    let found = tessera(dir, &["run", "main.tes", "input"]);
    assert_eq!(found, (true, "⟨result: 6⟩".into()));
    let (built, text) = tessera(dir, &["build", "main.tes", "-o", "program"]);
    assert!(built, "{text}");

    // Formatting keeps the lines and is stable.
    let (ok, text) = tessera(dir, &["fmt", "main.tes"]);
    assert!(ok, "{text}");
    let formatted = fs::read_to_string(dir.join("main.tes")).unwrap();
    assert!(formatted.contains("\n  | Circle(Int)\n"), "{formatted}");
    let found = tessera(dir, &["run", "main.tes", "input"]);
    assert_eq!(found, (true, "⟨result: 6⟩".into()));
    assert!(tessera(dir, &["fmt", "--check", "main.tes"]).0);

    // Renaming finds uses on every line.
    let (ok, text) = tessera(dir, &["rename", "main.tes", "Name", "Title"]);
    assert!(ok, "{text}");
    let renamed = fs::read_to_string(dir.join("main.tes")).unwrap();
    assert!(
        !renamed.contains("Name\n") && renamed.contains("name: Title"),
        "{renamed}"
    );
    let found = tessera(dir, &["run", "main.tes", "input"]);
    assert_eq!(found, (true, "⟨result: 6⟩".into()));
}

#[test]
fn errors_in_a_long_type_name_the_line() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    for (types, why) in [
        ("type T ←\n  | A(Int)\n  | B(Missing)\n", "main.tes:3:"),
        (
            "type T ←\n  | A(Int)\n  B(Int)\n",
            "main.tes:3:3: expected '|' before another case",
        ),
        (
            "type T ← ⟨\n  a: Int ∥\n  b\n⟩\n",
            "expected product field label",
        ),
        ("type T ←\n\nx() → Int ← 1\n", "expected a type after '←'"),
        (
            "pub type R ← ⟨\n  a: Int ∥\n  b: Rune\n⟩\n  codec 1\n",
            "main.tes:3:6: missing public field codec",
        ),
    ] {
        fs::write(
            dir.join("main.tes"),
            format!("{types}\nmain(n: Int) → Int ← n\n"),
        )
        .unwrap();
        let (ok, text) = tessera(dir, &["check", "main.tes"]);
        assert!(!ok && text.contains(why), "{types}{text}");
    }
}

#[test]
fn a_checked_call_can_stand_alone() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let source = r#"positive(n: Int) → Result Int String ← if n > 0 then Ok(n) else Err(f"{n} is too small")

small(n: Int) → Result Unit String ← if n < 100 then Ok(()) else Err("too large")

both(n: Int) → Result Int String ← match n
  7 → Ok(0)
  _ →
    positive(n)?
    m ← n + 1
    m → small?
    Ok(m)

main(n: Int) → Result Int String ←
  both(n)?
  Ok(n * 2)
"#;
    fs::write(dir.join("main.tes"), source).unwrap();
    for (input, expected) in [
        ("7", "14"),
        ("5", "10"),
        ("0", "0 is too small"),
        ("99", "too large"),
    ] {
        fs::write(dir.join("input"), input).unwrap();
        let (_, text) = tessera(dir, &["run", "main.tes", "input"]);
        assert!(text.contains(expected), "{input}: {text}");
    }
    let (built, text) = tessera(dir, &["build", "main.tes", "-o", "program"]);
    assert!(built, "{text}");

    fs::write(
        dir.join("main.tes"),
        source.replace("positive(n)?", "positive(n)"),
    )
    .unwrap();
    let (ok, text) = tessera(dir, &["check", "main.tes"]);
    assert!(
        !ok && text.contains("line 8: the value of this line is not used"),
        "{text}"
    );
}
