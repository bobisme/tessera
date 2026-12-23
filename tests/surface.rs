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

fn run(dir: &Path, source: &str, input: &str) -> (bool, String) {
    fs::write(dir.join("main.tes"), source).unwrap();
    fs::write(dir.join("input"), input).unwrap();
    tessera(dir, &["run", "main.tes", "input"])
}

#[test]
fn a_constructor_is_a_function() {
    let dir = tempfile::tempdir().unwrap();
    let source = r#"type Item ← Moment(Int) | Pair(Int, Int)

days(unit: Rune, make: (Int → Item)) → Item ← make(if unit = 'M' then 30 else 1)

both(make: (Int × Int → Item), n: Int) → Item ← make(n, n)

apply(f, x) ← f(x)

main(n: Int) → Seq Item ← [days('M', Moment), apply(Moment, n), n → Moment]
"#;
    let found = run(dir.path(), source, "5");
    let expected = "⟨result: [Moment(30), Moment(5), Moment(5)]⟩";
    assert_eq!(found, (true, expected.into()));
    let (built, text) = tessera(dir.path(), &["build", "main.tes", "-o", "program"]);
    assert!(built, "{text}");

    let source = source.replace("days('M', Moment)", "days('M', Pair)");
    let (ok, text) = run(dir.path(), &source, "5");
    assert!(
        !ok && text.contains("got a function of 2 arguments"),
        "{text}"
    );
}

#[test]
fn a_named_lambda_can_have_a_long_body() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let matched = r#"main(n: Int) → Int ←
  better ← (wins, old) ↦ match old
    Some(b) → wins + b
    None → wins
  better(n, Some(2))
"#;
    assert_eq!(run(dir, matched, "5"), (true, "⟨result: 7⟩".into()));
    let early = r#"limit(n: Int) → Result Int String ← if n < 10 then Ok(n) else Err("large")

main(n: Int) → Result Int String ←
  step ← k ↦
    limit(k)?
    double ← x ↦ match x > 3
      true → x * 2
      false → x
    Ok(double(k))
  step(n)
"#;
    assert_eq!(run(dir, early, "5"), (true, "⟨result: Ok(10)⟩".into()));
    let (_, text) = run(dir, early, "12");
    assert!(text.contains("large"), "{text}");

    let several = r#"type Item ← Moment(Int) | Pair(Int, Int)

main(n: Int) → Int ←
  make ← Moment
  better ← (wins, old) ↦
    next ← wins + 1
    match old
      Some(b) → next + b
      None → next
  total ← match make(n)
    Moment(k) → k
    Pair(a, _) → a
  better(total, Some(2)) + fold(better, 0, [Some(1), None])
"#;
    assert_eq!(run(dir, several, "5"), (true, "⟨result: 11⟩".into()));
    let (built, text) = tessera(dir, &["build", "main.tes", "-o", "program"]);
    assert!(built, "{text}");
    assert!(tessera(dir, &["fmt", "main.tes"]).0);
    let (ok, text) = tessera(dir, &["rename", "main.tes", "wins", "score"]);
    assert!(ok && text.contains("in 2 places"), "{text}");
    let renamed = fs::read_to_string(dir.join("main.tes")).unwrap();
    assert_eq!(run(dir, &renamed, "5"), (true, "⟨result: 11⟩".into()));

    let nested = r#"main(n: Int) → Int ←
  fold((wins, old) ↦ match old
    Some(b) → wins + b
    None → wins, n, [Some(1), None])
"#;
    let (ok, text) = run(dir, nested, "5");
    assert!(
        !ok && text.contains("the lambda on line 2 is inside brackets"),
        "{text}"
    );
}

#[test]
fn a_closing_bracket_can_stand_at_the_margin() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let source = r#"xs() → Seq Int ← [
  1,
  2
  ]

row(n: Int) → ⟨a: Int ∥ b: Seq Int⟩ ← ⟨
  a: n ∥
  b: [
    n,
    3
  ]
⟩

later(n: Int) → Int ←
  ys ← [
    n,
    4
  ]
  sum(ys)

total(n: Int) → Int ← sum(
  [n, 1]
)

main(n: Int) → Int ← sum(xs()) + sum(row(n).b) + later(n) + total(n)

test xs
  () ⇒ [1, 2]
"#;
    let expected = (true, "⟨result: 26⟩".to_owned());
    assert_eq!(run(dir, source, "5"), expected);
    let (ok, text) = tessera(dir, &["fmt", "main.tes"]);
    assert!(ok, "{text}");
    let formatted = fs::read_to_string(dir.join("main.tes")).unwrap();
    assert!(formatted.contains("\n]\n"), "{formatted}");
    assert_eq!(run(dir, &formatted, "5"), expected);
    assert!(tessera(dir, &["fmt", "--check", "main.tes"]).0);
    let (ok, text) = tessera(dir, &["rename", "main.tes", "row", "line"]);
    assert!(ok, "{text}");
    let renamed = fs::read_to_string(dir.join("main.tes")).unwrap();
    assert_eq!(run(dir, &renamed, "5"), expected);

    for bad in [
        "f(n: Int) → Int ← n\n]\n",
        "]\n",
        "f(n: Int) → Seq Int ← [\n  n\n)\n",
    ] {
        let source = format!("{bad}\nmain(n: Int) → Int ← n\n");
        fs::write(dir.join("main.tes"), source).unwrap();
        let (ok, text) = tessera(dir, &["check", "main.tes", "--no-lean"]);
        assert!(!ok, "{bad}{text}");
    }
    let stray = "main(n: Int) → Int ←\n  n\n  ]\n";
    let (ok, text) = run(dir, stray, "5");
    assert!(!ok && text.contains("unexpected ']'"), "{text}");
}
