//! Types over several lines, and checked calls on lines of their own.
#[path = "support/builds.rs"]
mod builds;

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
    for backend in builds::backends() {
        let (built, text) = tessera(
            dir,
            &["build", "--backend", backend, "main.tes", "-o", backend],
        );
        assert!(built, "{text}");
    }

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
    for backend in builds::backends() {
        let (built, text) = tessera(
            dir,
            &["build", "--backend", backend, "main.tes", "-o", backend],
        );
        assert!(built, "{text}");
    }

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
    for backend in builds::backends() {
        let (built, text) = tessera(
            dir.path(),
            &["build", "--backend", backend, "main.tes", "-o", backend],
        );
        assert!(built, "{text}");
    }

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
    for backend in builds::backends() {
        let (built, text) = tessera(
            dir,
            &["build", "--backend", backend, "main.tes", "-o", backend],
        );
        assert!(built, "{text}");
    }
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

#[test]
fn a_case_can_hold_its_own_type() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let source = r#"type Expr ←
  | Add(Expr, Expr)
  | Neg(Expr)
  | Num(Int)

type Chain ← More(⟨head: Int ∥ next: Chain⟩) | Stop2

type Node ← Node(⟨name: String ∥ parent: Option Node⟩)

value(e: Expr) → Int ← match e
  Add(a, b) → value(a) + value(b)
  Neg(a) → 0 - value(a)
  Num(n) → n

simplify(e: Expr) → Expr ← match e
  Neg(Neg(x)) → simplify(x)
  Neg(x) → Neg(simplify(x))
  Add(Num(0), x) → simplify(x)
  Add(a, b) → Add(simplify(a), simplify(b))
  Num(n) → Num(n)

total(c: Chain) → Int ← match c
  More(r) → length([r.head]) + total(r.next)
  Stop2 → 0

root(n: Node) → String ← match n
  Node(r) → match r.parent
    Some(p) → root(p)
    None → r.name

main(n: Int) → (Int, Expr, Int, String, Bool) ←
  e ← Add(Num(0), Neg(Neg(Add(Num(n), Num(1)))))
  c ← More(⟨head: 1 ∥ next: More(⟨head: 2 ∥ next: Stop2⟩)⟩)
  d ← Node(⟨name: "b" ∥ parent: Some(Node(⟨name: "a" ∥ parent: None()⟩))⟩)
  (value(e), simplify(e), total(c), root(d), e = simplify(e))

property "chains"
  for c : Chain, d : Node
    assert total(c) ≥ 0 and root(d) = root(d)

property "no chain is longer than one"
  for c : Chain
    assert total(c) ≤ 1
"#;
    let expected = r#"⟨result: (6, Add(Num(5), Num(1)), 2, "a", false)⟩"#;
    assert_eq!(run(dir, source, "5"), (true, expected.into()));
    // Drawn values end, and a failing one shrinks.
    let (_, text) = tessera(dir, &["test", "main.tes"]);
    assert!(text.contains("unit: 1 passed; 1 failed"), "{text}");
    let small = "More(⟨head: 0 ∥ next: More(⟨head: 0 ∥ next: Stop2()⟩)⟩)";
    assert!(text.contains(small), "{text}");

    // The drawn result can only end through its error.
    let result = r#"type Step ← Then(Result Step Int)

property "steps"
  for s : Step
    assert s = s
"#;
    fs::write(dir.join("main.tes"), result).unwrap();
    let (ok, text) = tessera(dir, &["test", "main.tes"]);
    assert!(ok, "{text}");

    let matched = r#"type Expr ← Add(Expr, Expr) | Neg(Expr) | Num(Int)

main(n: Int) → Int ←
  e ← if n > 3 then Neg(Num(n)) else Num(n)
  match e
    Neg(Num(k)) → k
    Num(k) → 0 - k
    Neg(_) → 1
    Add(_, _) → 7
"#;
    assert_eq!(run(dir, matched, "5"), (true, "⟨result: 5⟩".into()));
    for backend in builds::backends() {
        let (ok, text) = tessera(
            dir,
            &["build", "--backend", backend, "main.tes", "-o", backend],
        );
        assert!(ok, "{text}");
        let input = fs::File::open(dir.join("input")).unwrap();
        let native = Command::new(dir.join(backend)).stdin(input).output();
        let native = String::from_utf8(native.unwrap().stdout).unwrap();
        assert_eq!(native.trim(), "⟨result: 5⟩");
    }
    let (ok, text) = run(dir, &matched.replace("    Neg(_) → 1\n", ""), "5");
    assert!(!ok && text.contains("missing Neg(Add(_, _))"), "{text}");

    // Building a long chain does not nest calls.
    let long = r#"type Nat ← Zero | Next(Nat)

main(n: Int) → Bool ←
  make ← () ↦ iterate(k ↦ Next(k), n, Zero)
  make() = make()
"#;
    assert_eq!(run(dir, long, "20000"), (true, "⟨result: true⟩".into()));
}

#[test]
fn an_arm_of_an_inline_if_can_be_a_record_or_tuple() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    for (source, five, one) in [
        (
            r#"type P ← ⟨a: Int ∥ b: Int⟩

pick(n: Int) → P ← if n > 3 then ⟨a: n ∥ b: 1⟩ else ⟨a: 0 ∥ b: 2⟩

main(n: Int) → Int ← pick(n).a
"#,
            "5",
            "0",
        ),
        (
            r#"main(n: Int) → Int ←
  p ← ⟨a: n ∥ b: 1⟩
  q ← if n > 3 then p else ⟨p ∥ a: 0⟩
  t ← if n > 3 then (n, 1) else (0, 2)
  q.a + t.0
"#,
            "10",
            "0",
        ),
    ] {
        assert_eq!(run(dir, source, "1"), (true, format!("⟨result: {one}⟩")));
        let expected = format!("⟨result: {five}⟩");
        assert_eq!(run(dir, source, "5"), (true, expected.clone()));
        for backend in builds::backends() {
            let (ok, text) = tessera(
                dir,
                &["build", "--backend", backend, "main.tes", "-o", backend],
            );
            assert!(ok, "{text}");
            let input = fs::File::open(dir.join("input")).unwrap();
            let native = Command::new(dir.join(backend)).stdin(input).output();
            let native = String::from_utf8(native.unwrap().stdout).unwrap();
            assert_eq!(native.trim(), expected);
            fs::remove_file(dir.join(backend)).unwrap();
        }
    }
    let mixed = "main(n: Int) → Int ←\n  p ← if n > 3 then (n, 1) else n\n  p.0\n";
    assert!(!run(dir, mixed, "5").0);
}

#[test]
fn errors_name_what_to_change() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    for (source, why) in [
        (
            r#"use std.text as text

rooted(p: String, root: String = "") → Bool ← text.startsWith(p, root)

main(x: Int) → Bool ← rooted("a", "b")
"#,
            "main.tes:3:32: a parameter cannot have a default value",
        ),
        (
            r#"main(n: Int) → Int ←
  p ← ⟨a: n ∥ b: 1 ∥ c: 2⟩
  match p
    ⟨a: x ∥ b: 1⟩ → x
    _ → 0
"#,
            "'c' is missing, which `c: _` would ignore",
        ),
        (
            r#"main(n: Int) → Int ←
  p ← ⟨a: n ∥ b: 1 ∥ c: 2⟩
  match p
    ⟨b: 1 ∥ a: x ∥ c: _⟩ → x
    _ → 0
"#,
            "names the fields in the order of ⟨a: Int",
        ),
        (
            r#"adder(k: Int) → (Int → Int) ← x ↦ x + k

main(n: Int) → Int ← map(adder(n), [1])[0]
"#,
            "main.tes:1:1: a function with a signature cannot return a function yet",
        ),
        (
            r#"use std.text

starts(x) ← text.startsWith(x, "__")

test "s"
  assert starts("__a")
"#,
            "main.tes: 'starts' needs a signature here, because it uses 'startsWith'",
        ),
    ] {
        fs::write(dir.join("main.tes"), source).unwrap();
        let (ok, text) = tessera(dir, &["check", "main.tes", "--no-lean"]);
        assert!(!ok && text.contains(why), "{text}");
    }
}

#[test]
fn joined_bytes_can_be_bound_to_a_name() {
    let dir = tempfile::tempdir().unwrap();
    let source = r#"use std.seq

main(x: Int) → Bytes ←
  chunk ← seq.concat([encodeUtf8("O"), encodeUtf8("b")])
  seq.append(chunk, chunk)
"#
    .replace("→ Bytes", "→ String")
    .replace(
        "seq.append(chunk, chunk)",
        "decodeUtf8Lossy(seq.append(chunk, chunk))",
    );
    let found = run(dir.path(), &source, "5");
    assert_eq!(found, (true, "⟨result: \"ObOb\"⟩".into()));
    let mixed = source.replace("encodeUtf8(\"b\")", "[\"b\"]");
    assert!(!run(dir.path(), &mixed, "5").0);
}

#[test]
fn a_test_can_hold_a_value_of_several_lines() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let source = r#"type Fan ← One | Many(Int)

fans(n: Int) → Seq Fan ← [One, Many(n)]

test "one line"
  assert fans(2) = [One, Many(2)]

test "literal"
  wanted ← [
    One,
    Many(2)
  ]
  assert fans(2) = wanted

test "call"
  assert fans(2) = [
    One,
    Many(length(fans(1)))
  ]

main(n: Int) → Int ← length(fans(n))
"#;
    let more = r#"
test "with a comment"
  assert fans(3) = [
    One,  # first
    Many(3)
  ]

test "text keeps its lines"
  wanted ←
    """
    a
      b
    """
  assert length(wanted) = length("a\n  b\n")

property "requires"
  for n : Int
    requires not([
      One
    ] = fans(n))
    assert length(fans(n)) = 2
"#;
    fs::write(dir.join("main.tes"), format!("{source}{more}")).unwrap();
    let (ok, text) = tessera(dir, &["test", "main.tes"]);
    assert!(ok && text.contains("unit: 6 passed"), "{text}");
    // A failure names the right line.
    let wrong = source.replace("Many(length(fans(1)))", "Many(1 + fans(1))");
    fs::write(dir.join("main.tes"), wrong).unwrap();
    let (ok, text) = tessera(dir, &["test", "main.tes"]);
    assert!(!ok && text.contains("main.tes:line 18"), "{text}");
}

#[test]
fn declaration_words_can_name_a_part_of_a_pattern() {
    let dir = tempfile::tempdir().unwrap();
    let source = r#"type M ← Item(Int) | Other

f(s: Int, m: M) → Int ← match m
  Other → s
  Item(property) → s + property

main(n: Int) → Int ← f(1, Item(n))
"#;
    for word in ["property", "type", "test"] {
        let source = source.replace("property", word);
        let found = run(dir.path(), &source, "5");
        assert_eq!(found, (true, "⟨result: 6⟩".into()), "{word}");
        let (ok, text) = tessera(dir.path(), &["check", "main.tes", "--no-lean"]);
        assert!(ok, "{text}");
    }
}

#[test]
fn a_stage_can_say_where_its_value_goes() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let source = r#"use std.text
use std.regex

take2(n: Int, s: String) → String ← f"{n}{s}"

test "holes"
  assert "abc" → text.startsWith(_, "ab")
  assert not("ab" → text.startsWith("b", _))
  assert ("a1b22" → regex.replace(_, "[0-9]+", "") → text.upper) = "AB"
  assert (3 → take2(_, "x")) = "3x"
  assert ("x" → take2(3, _)) = "3x"
  assert ([1, 2] → fold((a, b) ↦ a + b, 0, _)) = 3
  assert ("a" → text.replaceAll("banana", _, "o")) = "bonono"
"#;
    fs::write(dir.join("main.tes"), source).unwrap();
    let (ok, text) = tessera(dir, &["test", "main.tes"]);
    assert!(ok, "{text}");
    for (body, why) in [
        (
            r#""abc" → text.startsWith("ab")"#,
            "say where the value goes",
        ),
        (
            r#"map(text.startsWith("ab"), ["abc"])[0]"#,
            "write a function as x ↦ f(x, a)",
        ),
        (
            r#"text.startsWith("ab", _)"#,
            "'_' stands for the value of a pipeline",
        ),
        (r#""ab" → text.startsWith(_, _)"#, "once in a stage"),
    ] {
        let source = format!("use std.text\n\nmain(n: Int) → Bool ← {body}\n");
        let (ok, text) = run(dir, &source, "5");
        assert!(!ok && text.contains(why), "{text}");
    }
}

#[test]
fn a_literal_takes_its_type_from_its_place() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let source = r#"use std.collections as c
use std.option
use std.seq

type S ← ⟨id: String ∥ style: Map String Int⟩
type Part ← Raw(Bytes) | One(U8) | Table(Map String Int)
type State ← ⟨done: Bytes ∥ units: Int ∥ last: Seq Int⟩

mk(n: Int) → S ← ⟨id: "a" ∥ style: mapFromEntries([])⟩
orEmpty(o: Option (Map String Int)) → Map String Int ← getOr(o, mapFromEntries([]))
tagged(code: U8, rest: Bytes) → Int ← toInt(code) + length(rest)
start(n: Int) → State ← ⟨done: [] ∥ units: n ∥ last: []⟩
encoded(n: Int) → Result Bytes String ← if n > 0 then Ok(encodeUtf8("a")) else Err("no")
pick(n: Int) → Map String Int ← if n > 0 then mapFromEntries([("a", n)]) else mapFromEntries([])
tally(words: Seq String) → Map String Int ← fold((seen, word) ↦ mapInsert(word, 1, seen), mapFromEntries([]), words)
seen(xs: Seq Int) → Set Int ← fold((all, x) ↦ setInsert(x, all), setFromItems([]), xs)

test "empty maps"
  assert mk(1) = ⟨id: "a" ∥ style: mapFromEntries([])⟩
  assert orEmpty(None()) = mapFromEntries([])
  assert length(mapEntries(orEmpty(None()))) = 0
  assert pick(0) = mapFromEntries([])
  assert pick(1) = mapFromEntries([("a", 1)])
  assert setFromItems([1]) ≠ setFromItems([])
  assert length(mapFromEntries([])) = 0
  assert c.mapMerge(mapFromEntries([]), pick(1)) = pick(1)
  assert Table(mapFromEntries([])) ≠ Raw([])

test "a table that a loop fills"
  assert tally(["b", "a", "b"]) = mapFromEntries([("b", 1), ("a", 1)])
  assert setItems(seen([2, 2, 1])) = [2, 1]

test "bytes"
  assert tagged(0x49, [1, 2]) = 75
  assert tagged(0, []) = 0
  assert encoded(1) = Ok([97])
  assert encoded(0) = Err("no")
  assert start(1).done = []
  assert encodeUtf8("ab") = [97, 98]
  assert One(3) ≠ Raw([3, 255])
"#;
    fs::write(dir.join("main.tes"), source).unwrap();
    let (ok, text) = tessera(dir, &["test", "main.tes"]);
    assert!(ok, "{text}");
    let source = r#"orEmpty(o: Option (Map String Int)) → Map String Int ← getOr(o, mapFromEntries([]))
tagged(code: U8, rest: Bytes) → Int ← toInt(code) + length(rest)

main(n: Int) → (Int, Int) ← (tagged(0x49, [1, 2]) + tagged(0, []), length(mapEntries(orEmpty(None()))))
"#;
    let expected = (true, "⟨result: (75, 0)⟩".to_string());
    assert_eq!(run(dir, source, "5"), expected);
    for backend in builds::backends() {
        let (ok, text) = tessera(
            dir,
            &["build", "--backend", backend, "main.tes", "-o", backend],
        );
        assert!(ok, "{text}");
        let input = fs::File::open(dir.join("input")).unwrap();
        let native = Command::new(dir.join(backend)).stdin(input).output();
        let native = String::from_utf8(native.unwrap().stdout).unwrap();
        assert_eq!(native.trim(), expected.1);
    }
    for (body, why) in [
        ("f(256)", "expected U8, got Int"),
        ("f(n)", "expected U8, got Int"),
        ("length(g([1, 256]))", "256 does not fit U8"),
    ] {
        let source = format!(
            "f(b: U8) → Int ← toInt(b)\n\ng(b: Bytes) → Bytes ← b\n\nmain(n: Int) → Int ← {body}\n"
        );
        let (ok, text) = run(dir, &source, "5");
        assert!(!ok && text.contains(why), "{text}");
    }
}

#[test]
fn a_contract_can_read_the_fields_of_a_parameter() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let source = r#"type Inner ← ⟨size: Int⟩
type R ← ⟨n: Int ∥ name: Option String ∥ inner: Inner⟩

f(row: R) → R
  spec
    requires row.n > 0 and row.name ≠ None()
    requires row.inner.size < 10
    ensures result.n = row.n + 1
  ← ⟨row ∥ n: row.n + 1⟩

sizeOf(row: R) → Int
  spec
    requires length(getOr(row.name, "")) > 1
  ← row.inner.size

make(n: Int) → R ← ⟨n: n ∥ name: Some("ab") ∥ inner: ⟨size: 3⟩⟩

test "holds"
  assert f(make(1)).n = 2
  assert sizeOf(make(1)) = 3

test "fails"
  expectFailure(Precondition, () ↦ f(make(0)))

main(n: Int) → Int ← f(make(n)).n + sizeOf(make(n))
"#;
    assert_eq!(run(dir, source, "5"), (true, "⟨result: 9⟩".into()));
    let (ok, text) = run(dir, source, "0");
    assert!(!ok && text.contains("precondition was false"), "{text}");
    let (ok, text) = tessera(dir, &["test", "main.tes"]);
    assert!(ok, "{text}");
    let (ok, text) = tessera(dir, &["check", "main.tes", "--no-lean"]);
    assert!(ok && text.contains("f: no counterexample"), "{text}");
    let wrong = source.replace("requires row.n > 0", "requires row.m > 0");
    let (ok, text) = run(dir, &wrong, "5");
    assert!(!ok && text.contains("has no product field m"), "{text}");
}

#[test]
fn stop_can_return_another_type_than_the_state() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let source = r#"use std.seq (append)
type Outcome ← Found(Int) | Missing(String)
type State ← ⟨at: Int ∥ seen: Seq Int⟩

step(limit: Int, state: State) → Transition State Outcome ←
  if state.at > limit then Stop(Missing("past the limit")) else if state.at × state.at ≥ 50 then Stop(Found(state.at)) else Continue(⟨state ∥ at: state.at + 1⟩)

search(limit: Int, fuel: Int) → Result Outcome State ← loopFuel(step(limit), fuel, ⟨at: 0 ∥ seen: []⟩)

untyped(xs: Seq Int) → Result String Int ← loopFuel(n ↦ if n > 5 then Stop(f"at {n}") else Continue(n + 1), 20, 0)

down(n: Int) → String ← loopDecreasing(n, k ↦ k, k ↦ if k ≤ 2 then Stop("done") else Continue(k - 1))

lists(n: Int) → Result (Seq Int) (Seq Int) ← loopFuel(xs ↦ if length(xs) > 2 then Stop([]) else Continue(append(xs, [n])), 9, [])

test "found"
  assert search(100, 20) = Ok(Found(8))
test "missing"
  assert search(3, 20) = Ok(Missing("past the limit"))
test "fuel"
  assert search(100, 2) = Err(⟨at: 2 ∥ seen: []⟩)
test "untyped"
  assert untyped([1]) = Ok("at 6")
test "down"
  assert down(9) = "done"
test "lists"
  assert lists(9) = Ok([])

main(n: Int) → Result Outcome State ← search(n, 20)
"#;
    assert_eq!(
        run(dir, source, "3"),
        (true, "⟨result: Ok(Missing(\"past the limit\"))⟩".into())
    );
    let (ok, text) = tessera(dir, &["test", "main.tes"]);
    assert!(ok && text.contains("6 passed"), "{text}");
    let swapped = source.replace("Transition State Outcome", "Transition Outcome State");
    assert!(!run(dir, &swapped, "3").0);
    // The state is also the result of a fold that never stops.
    let fold = "main(xs: Seq Int) → Int ← foldWhile((s, x) ↦ if x > 3 then Stop(\"no\") else Continue(s + x), 0, xs)\n";
    let (ok, text) = run(dir, fold, "[[1]]");
    assert!(!ok && text.contains("Stop needs Int, got String"), "{text}");
    // The Rust backend agrees with the interpreter.
    fs::write(
        dir.join("built.tes"),
        "main(n: Int) → Result String Int ← loopFuel(k ↦ if k > 5 then Stop(f\"at {k}\") else Continue(k + 1), n, 0)\n",
    )
    .unwrap();
    for backend in builds::backends() {
        let (ok, text) = tessera(
            dir,
            &["build", "built.tes", "-o", backend, "--backend", backend],
        );
        assert!(ok, "{text}");
        fs::write(dir.join("n"), "9").unwrap();
        let output = Command::new(dir.join(backend))
            .stdin(fs::File::open(dir.join("n")).unwrap())
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8_lossy(&output.stdout).trim(),
            "⟨result: Ok(\"at 6\")⟩"
        );
    }
}
