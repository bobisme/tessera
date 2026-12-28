//! Names bound inside an `if` arm, by a lambda or by a line of a block, in the
//! interpreter, stock Rust and packaged Cranelift and LLVM builds (bn-1qn6e,
//! bn-385mh).

#[path = "support/builds.rs"]
mod builds;

use std::{fs, path::Path, process::Command};

/// A name, a program from Int to a result, and the output for some inputs.
type Case = (
    &'static str,
    &'static str,
    &'static [(&'static str, &'static str)],
);

const CASES: &[Case] = &[
    (
        "lambda-below-if",
        "g(n) ←\n  if n = 0 then [\"a\"]\n  else map(name ↦ name, [\"b\"])\nmain(k: Int) → Seq String ← g(k)\n",
        &[("0", "[\"a\"]"), ("1", "[\"b\"]")],
    ),
    (
        "block-in-helper",
        "g(k) ←\n  if k > 7 then \"x\"\n  else\n    a ← f\"{k}\"\n    f\"{a}!\"\nmain(k: Int) → String ← g(k)\n",
        &[("9", "\"x\""), ("3", "\"3!\"")],
    ),
    (
        "chain",
        "main(k: Int) → Int ←\n  if k = 1 then\n    a ← 10\n    a + k\n  else if k = 2 then\n    a ← 20\n    a + k\n  else\n    a ← 30\n    a + k\n",
        &[("1", "11"), ("2", "22"), ("3", "33")],
    ),
    (
        "nested",
        "main(k: Int) → Int ←\n  if k > 1 then\n    a ← k\n    if a > 2 then\n      b ← a * 10\n      b + a\n    else\n      b ← a * 100\n      b + a\n  else\n    b ← 1\n    b\n",
        &[("1", "1"), ("2", "202"), ("3", "33")],
    ),
    (
        // The name is free again after the `if`.
        "bound",
        "main(k: Int) → Int ←\n  r ← if k = 1 then 0\n    else\n      a ← k\n      a * 2\n  a ← 100\n  a + r\n",
        &[("1", "100"), ("2", "104")],
    ),
    (
        "match-in-arm",
        "main(k: Int) → Int ←\n  if k = 1 then match k\n    1 → 5\n    _ → 6\n  else\n    match k\n      2 →\n        b ← map(a ↦ a * k, [k])\n        b[0]\n      _ → if k > 5 then 7\n        else\n          c ← k\n          c * 100\n",
        &[("1", "5"), ("2", "4"), ("3", "300"), ("6", "7")],
    ),
    (
        "pipelines",
        "main(k: Int) → Int ←\n  if k = 1 then [1]\n    → map(a ↦ a + 5)\n    → sum\n  else [k]\n    → map(a ↦ a + 7)\n    → sum\n",
        &[("1", "6"), ("2", "9")],
    ),
    (
        "tuple-pattern",
        "main(k: Int) → Int ←\n  if k = 1 then 0\n  else\n    (a, b) ← (k, 10)\n    a * b\n",
        &[("1", "0"), ("2", "20")],
    ),
    (
        "partial-application",
        "add(a, b) ← a + b\ntwice(f, x) ← f(f(x))\ng(k, f) ←\n  if k = 1 then f(0)\n  else\n    h ← add(k)\n    twice(h, f(0)) + map(a ↦ a, [k])[0]\nmain(k: Int) → Int ←\n  a ← 7\n  g(k, x ↦ x + a)\n",
        &[("1", "7"), ("2", "13")],
    ),
    (
        // `a` in the lambda is the caller's, although the block that calls it
        // binds another `a`.
        "same-name-in-caller",
        "g(f) ←\n  if f(0) > 100 then 0\n  else\n    a ← 1\n    f(a)\nmain(k: Int) → Int ←\n  a ← k\n  g(x ↦ x * 10 + a)\n",
        &[("7", "17"), ("101", "0")],
    ),
    (
        // The parameter hides each outer name.
        "hiding-lambdas",
        "inc(x) ← x + 1\nmain(k: Int) → Seq Int ←\n  a ← 5\n  if k > 7 then [inc(a)]\n  else map(k ↦ k * 2, map(a ↦ a, map(inc ↦ inc + a, [k])))\n",
        &[("9", "[6]"), ("3", "[16]")],
    ),
    (
        // Names end with the block that gives a value.
        "value-block",
        "main(k: Int) → Int ←\n  n ←\n    b ←\n      c ← k + 1\n      c * 5\n    if b > 20 then\n      c ← b\n      c - 1\n    else b\n  b ← 1000\n  (p, q) ←\n    c ← n + b\n    (c, 2)\n  p * q\n",
        &[("1", "2020"), ("4", "2048")],
    ),
    (
        // After the block, `g` is the function again.
        "value-block-hides-function",
        "g(n) ← n + 1\nmain(k: Int) → Int ←\n  n ←\n    g ← k * 10\n    g + 1\n  n + g(k)\n",
        &[("1", "13"), ("4", "46")],
    ),
    (
        // And after a lambda whose body binds `g`.
        "lambda-block-hides-function",
        "g(n) ← n + 1\nmain(k: Int) → Int ←\n  h ← x ↦\n    g ← x * 10\n    i ← y ↦ y + g\n    i(1)\n  if k = 1 then h(k) + g(k)\n  else\n    j ← x ↦\n      g ← x\n      g * 2\n    j(k) + g(k)\n",
        &[("1", "13"), ("4", "13")],
    ),
    (
        // A name hides the function after its statement, not in its value.
        "value-calls-function-of-its-name",
        "g(n) ← n + 1\nmain(k: Int) → Int ←\n  g ← sum([k,\n      g(k)])\n  (h, i) ←\n    a ← g + 1\n    (a, g)\n  if k = 1 then g + h\n  else\n    j ← x ↦\n      g + x + i\n    j(1)\n",
        &[("1", "7"), ("4", "19")],
    ),
    (
        "value-block-calls-function-of-its-name",
        "g(n) ← n + 100\nmain(k: Int) → Int ←\n  g ←\n    b ← g(k)\n    b + 1\n  g\n",
        &[("3", "104")],
    ),
    (
        "value-in-loop",
        "g(n) ← n + 1\nmain(k: Int) → Int ←\n  for x in [k]\n    g ← sum([x,\n        g(x)])\n    _ ← quotient(1, g - 5)\n    ()\n  g(k)\n",
        &[("1", "2"), ("4", "5")],
    ),
    (
        "lambda-calls-function-of-its-name",
        "g(n) ← n + 1\nmain(k: Int) → Int ←\n  g ← x ↦\n    a ← g(x)\n    a * 10\n  g(k)\n",
        &[("1", "20"), ("4", "50")],
    ),
    (
        // So it is after a loop that starts a block.
        "loop-in-value-block",
        "g(n) ← n + 1\nmain(k: Int) → Int ←\n  n ←\n    for x in [k]\n      g ← x\n      ()\n    g(k)\n  n\n",
        &[("1", "2"), ("4", "5")],
    ),
    (
        // The lambda keeps the `b` of its block.
        "value-block-lambda",
        "main(k: Int) → Int ←\n  f ←\n    b ← k * 5\n    x ↦\n      c ← x\n      c + b\n  b ← 1000\n  f(b)\n",
        &[("1", "1005"), ("4", "1020")],
    ),
    (
        "contract",
        "g(k: Int) → Int\n  spec\n    requires k > 0\n    ensures result ≥ 0\n  ←\n    if k = 1 then 0\n    else\n      a ← k - 3\n      map(b ↦ b * a, [2])[0]\nmain(k: Int) → Int ← g(k)\n",
        &[("1", "0"), ("4", "2")],
    ),
];

/// An arm that is one expression on the next line. Some stand
/// where a block cannot, or continue to the left of where they start.
const ONE_EXPRESSION: &[(&str, &str)] = &[
    ("  if k = 0 then\n    1\n  else\n    k * 2\n", "4"),
    (
        "  if k = 0 then 1\n  else\n    if k = 1 then 2\n    else 3\n",
        "3",
    ),
    ("  if k = 0 then 1\n  else\n    k +\n    1\n", "3"),
    ("  if k = 0 then 1\n  else\n    k\n    + 1\n", "3"),
    ("  r ← if k = 0 then 1\n  else\n  k\n  r + 1\n", "3"),
    ("  sum([if k = 0 then 1 else\n    k,\n    5])\n", "7"),
    ("  a ← 2 + if k = 0 then 1 else\n    k\n  a + 1\n", "5"),
    ("  if k = 0 then 1\n  else\n      [k]\n    → sum\n", "2"),
    (
        "  if k = 0 then 1\n  else\n      k\n      + 5\n    + 1\n",
        "8",
    ),
    (
        "  if k = 0 then 1\n  else\n      if k = 1 then 2\n      else 3\n    + 1\n",
        "4",
    ),
    (
        "  if k = 0 then 1\n  else\n      sum([k,\n      5])\n    + 1\n",
        "8",
    ),
    ("  sum([if k = 0 then 1 else\n    k\n    , 5])\n", "7"),
];

/// Every statement that a body allows before its last line. `#` numbers the
/// names, since both uses are in one block.
const STATEMENTS: &[(&str, &str)] = &[
    ("name", "a# ← k * 3\nn# ← a# + 1"),
    ("tuple", "(p#, (q#, _)) ← (k, (2, 3))\nn# ← p# * q#"),
    ("record", "⟨u: u# ∥ v: v#⟩ ← ⟨u: k ∥ v: 2⟩\nn# ← u# - v#"),
    ("wildcard", "_ ← quotient(10, k - 3)\nn# ← 1"),
    ("lambda", "f# ← x ↦ x * k\nn# ← f#(2)"),
    (
        "long-lambda",
        "f# ← x ↦\n  if x > 4 then\n    y ← x * k\n    y + 1\n  else\n    y ← x - k\n    y * 2\nn# ← f#(3) + f#(5)",
    ),
    (
        "lambda-match",
        "f# ← x ↦ match x\n  3 → if k > 3 then 1\n    else\n      z ← k * x\n      z\n  _ → x\nn# ← f#(3) + f#(5)",
    ),
    ("checked", "small(k * 2)?\nn# ← 1"),
    ("checked-pipeline", "k + 1\n  → small?\nn# ← 2"),
    ("checked-parens", "(small(k * 2)?)\nn# ← 1"),
    ("unit", "unit(k)\nn# ← 1"),
    (
        "if-checked",
        "if k > 4 then small(k * 2)?\nelse if k > 2 then\n  c ← k + 1\n  small(c)?\nelse small(k)?\nn# ← 1",
    ),
    (
        "match-unit",
        "match k\n  2 → unit(k)\n  5 →\n    small(k * 3)?\n    ()\n  _ → ()\nn# ← 1",
    ),
    ("checked-binding", "n# ← small(k + 2)?"),
    (
        "loop",
        "for x in [k,2]\n  _ ← quotient(6, x - 4)\n  ()\nn# ← 3",
    ),
    (
        "if-value",
        "n# ← if k > 4 then\n    small(k + 1)?\n    c ← k\n    c + 1\n  else 9",
    ),
    (
        "match-value",
        "n# ← match k\n  2 →\n    small(k)?\n    7\n  _ → 8",
    ),
];

const HELPER: &str = concat!(
    "small(n: Int) → Result Int String ← if n < 12 then Ok(n + 1) else Err(f\"{n} is large\")\n",
    "unit(n: Int) → Unit ← ()\n",
);

fn indented(text: &str, columns: usize) -> String {
    let pad = " ".repeat(columns);
    text.lines().map(|line| format!("{pad}{line}\n")).collect()
}

/// A block with the statement as its first line and as a later one.
fn block(statement: &str, tag: usize) -> String {
    let first = statement.replace('#', "1");
    let later = statement.replace('#', "2");
    format!("{first}\nm ← n1 + {tag}\n{later}\nOk(m * 100 + n2)")
}

/// The block in `then`, `else if`, `else` and nested arms, chosen by `k`, and
/// the same blocks as the bodies of functions.
fn placed(statement: &str) -> [String; 2] {
    let arm = |tag, columns| indented(&block(statement, tag), columns);
    let main = "main(k) : Int → Result Int String ←\n";
    let arms = [
        format!("{HELPER}{main}  if k < 2 then\n{}", arm(1, 4)),
        format!("  else if k < 4 then\n{}", arm(2, 4)),
        format!("  else\n    if k < 6 then\n{}", arm(3, 6)),
        format!(
            "    else match k\n      6 → if k > 6 then Ok(0)\n        else\n{}",
            arm(4, 10)
        ),
        format!("      _ →\n{}", arm(5, 8)),
    ];
    let mut bodies = HELPER.to_owned();
    for tag in 1..=5 {
        bodies += &format!("g{tag}(k) : Int → Result Int String ←\n{}", arm(tag, 2));
    }
    bodies += main;
    bodies += "  if k < 2 then g1(k) else if k < 4 then g2(k) else if k < 6 then g3(k) else if k = 6 then g4(k) else g5(k)\n";
    [arms.concat(), bodies]
}

const KEYS: [&str; 10] = ["-1", "0", "1", "2", "3", "4", "5", "6", "7", "11"];

/// The block as the value of a binding, and as the body of a function.
fn in_binding(statement: &str) -> [String; 2] {
    let main = "main(k) : Int → Result Int String ←\n";
    let block = block(statement, 1);
    [
        format!("{HELPER}{main}  r ←\n{}  r\n", indented(&block, 4)),
        format!("{HELPER}{main}{}", indented(&block, 2)),
    ]
}

/// The block as the body of a lambda, and as the body of a function.
fn in_lambda(statement: &str) -> [String; 2] {
    let main = "main(k) : Int → Result Int String ←\n";
    let block = block(statement, 1);
    [
        format!("{HELPER}{main}  h ← w ↦\n{}  h(0)\n", indented(&block, 4)),
        format!("{HELPER}{main}{}", indented(&block, 2)),
    ]
}

/// Each place of a block: the lines before it, its column and the lines after.
const PLACES: &[(&str, &str, usize, &str)] = &[
    ("body", "", 2, ""),
    ("match", "  match k\n    0 → Ok(0)\n    _ →\n", 6, ""),
    ("first arm", "  match k\n    2 →\n", 6, "    _ → Ok(0)\n"),
    ("then", "  if k = 2 then\n", 4, "  else Ok(0)\n"),
    ("else", "  if k = 0 then Ok(0)\n  else\n", 4, ""),
    (
        "else if",
        "  if k = 0 then Ok(0)\n  else if k = 2 then\n",
        4,
        "  else Ok(0)\n",
    ),
    (
        "bound if",
        "  r ← if k = 0 then Ok(0)\n    else\n",
        6,
        "  r\n",
    ),
    ("lambda", "  h ← w ↦\n", 4, "  h(0)\n"),
    ("binding", "  r ←\n", 4, "  r\n"),
];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Found {
    Value(&'static str),
    /// A line right or left of its block.
    Misplaced,
    Unused,
    NoFinal,
    Reused,
    Tab,
}

/// Lines with their columns relative to the block, what a run for 2 finds, and
/// the line of the block that an error names.
type Layout = (&'static str, &'static [(isize, &'static str)], Found, usize);

const LAYOUTS: &[Layout] = &[
    (
        "deep binding",
        &[(0, "a ← k"), (2, "b ← a"), (0, "Ok(b)")],
        Found::Misplaced,
        2,
    ),
    (
        "deep final",
        &[(0, "a ← k"), (2, "Ok(a)")],
        Found::Misplaced,
        2,
    ),
    (
        "deep checked",
        &[(0, "a ← k"), (2, "small(a)?"), (0, "Ok(a)")],
        Found::Misplaced,
        2,
    ),
    (
        "deep after checked",
        &[(0, "small(k)?"), (2, "Ok(k)")],
        Found::Misplaced,
        2,
    ),
    (
        "deep binding after checked",
        &[(0, "small(k)?"), (1, "a ← k"), (0, "Ok(a)")],
        Found::Misplaced,
        2,
    ),
    (
        "shallow binding",
        &[(0, "a ← k"), (-1, "b ← a"), (0, "Ok(b)")],
        Found::Misplaced,
        2,
    ),
    (
        "shallow final",
        &[(0, "a ← k"), (-1, "Ok(a)")],
        Found::Misplaced,
        2,
    ),
    (
        "shallow after checked",
        &[(0, "small(k)?"), (-1, "Ok(k)")],
        Found::Misplaced,
        2,
    ),
    (
        "shallow binding after checked",
        &[(0, "small(k)?"), (-1, "a ← k"), (0, "Ok(a)")],
        Found::Misplaced,
        2,
    ),
    (
        "shallow after for",
        &[(0, "for x in [k]"), (2, "()"), (-1, "Ok(k)")],
        Found::Misplaced,
        3,
    ),
    (
        "unused first",
        &[(0, "k + 1"), (0, "Ok(k)")],
        Found::Unused,
        1,
    ),
    (
        "unused later",
        &[(0, "a ← k"), (0, "a + 1"), (0, "Ok(a)")],
        Found::Unused,
        2,
    ),
    (
        "unused call",
        &[(0, "small(k)"), (0, "Ok(k)")],
        Found::Unused,
        1,
    ),
    (
        "unused before binding",
        &[(0, "k + 1"), (0, "a ← k"), (0, "Ok(a)")],
        Found::Unused,
        1,
    ),
    ("only a binding", &[(0, "a ← k")], Found::NoFinal, 1),
    (
        "binding last",
        &[(0, "small(k)?"), (0, "a ← k")],
        Found::NoFinal,
        2,
    ),
    (
        "reused parameter",
        &[(0, "k ← 1"), (0, "Ok(k)")],
        Found::Reused,
        1,
    ),
    (
        "reused in block",
        &[(0, "a ← 1"), (0, "a ← 2"), (0, "Ok(a)")],
        Found::Reused,
        2,
    ),
    (
        "reused in pattern",
        &[
            (0, "a ← 1"),
            (0, "small(a)?"),
            (0, "(a, b) ← (1, 2)"),
            (0, "Ok(a)"),
        ],
        Found::Reused,
        3,
    ),
    ("tab", &[(0, "a ← k"), (0, "\tOk(a)")], Found::Tab, 2),
    (
        "bracket deeper",
        &[(0, "a ← sum([k,"), (2, "1])"), (0, "Ok(a)")],
        Found::Value("Ok(3)"),
        0,
    ),
    (
        "bracket in column",
        &[(0, "a ← sum([k,"), (0, "1])"), (0, "Ok(a)")],
        Found::Value("Ok(3)"),
        0,
    ),
    (
        "bracket shallower",
        &[(0, "a ← sum([k,"), (-1, "1])"), (0, "Ok(a)")],
        Found::Value("Ok(3)"),
        0,
    ),
    (
        "bracket in checked",
        &[(0, "small("), (-1, "k)?"), (0, "Ok(k)")],
        Found::Value("Ok(2)"),
        0,
    ),
    (
        "operator line",
        &[(0, "a ← k"), (2, "+ 1"), (0, "Ok(a)")],
        Found::Value("Ok(3)"),
        0,
    ),
];

/// The names of a loop end with it, also if it is the first statement of an
/// arm. This failed with `unknown binding g` after bn-1qn6e.
#[test]
fn a_loop_that_starts_an_arm_keeps_its_names() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let block = "for x in [k]\n  g ← x\n  ()\ng(k)";
    for (before, column, after) in [
        ("  if k = 2 then\n", 4, "  else 0\n"),
        ("  if k = 0 then 0\n  else\n", 4, ""),
        ("  if k = 0 then 0\n  else if k = 2 then\n", 4, "  else 0\n"),
        ("  match k\n    0 → 0\n    _ →\n", 6, ""),
    ] {
        let block = indented(block, column);
        let source = format!("g(n) ← n + 1\nmain(k) : Int → Int ←\n{before}{block}{after}");
        fs::write(dir.join("main.tes"), &source).unwrap();
        check(dir, &source, &[("2", "3")]);
    }
}

/// Lines inside brackets can start in any column right of the margin.
#[test]
fn a_line_inside_brackets_can_start_left_of_its_body() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    for (source, expected) in [
        ("main(k: Int) → Int ←\n  a ← sum([k,\n 1])\n  a\n", "3"),
        (
            "main(k: Int) → Int ←\n   a ← sum([\n k,\n  1\n ])\n   a\n",
            "3",
        ),
        ("main(k: Int) → Int ← sum([k,\n 1])\n", "3"),
        ("main(k: Int) → Int ← sum([k,\n    1,\n  2])\n", "5"),
        (
            "main(k: Int)\n  → Int\n  ←\n    a ← sum([k,\n 1])\n    a\n",
            "3",
        ),
        (
            "main(k: Int) → Int ←\n  a ← length(\"([\") + sum([k, # (\n 1])\n  a\n",
            "5",
        ),
    ] {
        fs::write(dir.join("main.tes"), source).unwrap();
        check(dir, source, &[("2", expected)]);
        let (formatted, text) = tessera(dir, &["fmt", "main.tes"]);
        assert!(formatted, "{text}\n{source}");
        check(dir, source, &[("2", expected)]);
    }
    // A bracket in a string or a comment opens nothing, and a closed one is
    // over: the module reader finds these lines, before the execution parser.
    for opener in ["length(\"([\")", "k # (", "sum([k])"] {
        let source = format!("main(k) : Int → Int ←\n  a ← {opener}\n b ← a\n  b\n");
        fs::write(dir.join("main.tes"), &source).unwrap();
        let (ran, text) = tessera(dir, &["run", "main.tes", "input"]);
        assert!(!ran, "{text}");
        let expected = "main.tes:3:2: expected an indented body below '←'";
        assert!(text.contains(expected), "{text}");
    }
}

/// Layouts that must fail, with part of the message.
const REFUSED: &[(&str, &str)] = &[
    (
        "  r ← if k = 1 then 0 else\n    a ← k\n    a\n  r + a\n",
        "unknown name 'a'",
    ),
    (
        "  if k = 1 then\n    a ← 1\n    a\n  else a\n",
        "unknown name 'a'",
    ),
    (
        "  a ← 5\n  if k = 1 then 0\n  else\n    a ← 6\n    a\n",
        "duplicate binding a",
    ),
    (
        "  if k = 1 then 0 else\n    a ← k\n    a\n  + 1\n",
        "'+' cannot continue an if that ends with a block",
    ),
    (
        "  if k = 1 then 0\n  else\n  a ← k\n  a\n",
        "expected an indented block after 'else'",
    ),
    (
        "  1 + if k = 1 then 0 else\n    a ← k\n    a\n",
        "needs an if that starts its statement",
    ),
    (
        "  (if k = 1 then 0 else\n    a ← k\n    a)\n",
        "needs an if that starts its statement",
    ),
    (
        "  if k = 1 then 0\n  else\n    a ← k\n",
        "expected the final expression of this block",
    ),
    (
        "  if k = 1 then 0\n  else\n    k + 1\n    k\n",
        "line 4: the value of this line is not used",
    ),
    (
        "  if k = 1 then\n    a ← k\n    a + 1\n    a\n  else 0\n",
        "line 4: the value of this line is not used",
    ),
    (
        "  if k = 1 then 0\n  else if k = 2 then\n    if k > 1 then 5\n    else 6\n    k\n  else 7\n",
        "line 4: the value of this line is not used",
    ),
    (
        "  1 + if k = 1 then 0 else\n    k\n    k + 1\n",
        "needs an if that starts its statement",
    ),
    (
        "  (if k = 1 then 0 else\n    k + 1\n    k)\n",
        "needs an if that starts its statement",
    ),
    (
        "  n ←\n    b ← k\n    b\n  n + b\n",
        "5:7: unknown name 'b'",
    ),
    (
        "  n ←\n    b ← k\n    b + n\n  n\n",
        "4:9: unknown name 'n'",
    ),
    (
        "  b ← 1\n  n ←\n    b ← k\n    b\n  n\n",
        "line 4: duplicate binding b",
    ),
    // The block ends with a binding; the line after it is in its place.
    (
        "  for x in [k]\n    a ← x\n    _ ← a + 1\n  k\n",
        "line 4: expected the final expression of this block",
    ),
    (
        "  if k = 2 then\n    for x in [k]\n      a ← x\n    k\n  else 0\n",
        "line 4: expected the final expression of this block",
    ),
    (
        "  for x in [k]\n      a ← x\n    a\n  k\n",
        "line 4: expected this line in the same column",
    ),
    // The syntax problem, not the parameter that it hides.
    (
        "  fold((s, x) ↦ s + (if x > 7 then 0 else\n    c ← 1\n    c), 0, [k])\n",
        "line 3: expected ')'",
    ),
];

fn tessera(dir: &Path, args: &[&str]) -> (bool, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    let text = String::from_utf8([output.stdout, output.stderr].concat()).unwrap();
    (output.status.success(), text.trim().to_owned())
}

fn check(dir: &Path, name: &str, cases: &[(&str, &str)]) {
    for (input, expected) in cases {
        fs::write(dir.join("input"), input).unwrap();
        let (_, found) = tessera(dir, &["run", "main.tes", "input"]);
        assert_eq!(found, format!("⟨result: {expected}⟩"), "{name} {input}");
    }
}

#[test]
fn names_in_an_arm_are_bound_and_survive_formatting() {
    for (name, source, cases) in CASES {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let file = dir.join("main.tes");
        fs::write(&file, source).unwrap();
        check(dir, name, cases);
        let (formatted, text) = tessera(dir, &["fmt", "main.tes"]);
        assert!(formatted, "{name}: {text}");
        assert_eq!(&fs::read_to_string(&file).unwrap(), source, "{name}");
    }
}

#[test]
fn a_block_that_formatting_moves_keeps_its_meaning() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let source = "main(k: Int) → Int ←\n   r ← if k = 1 then\n            a ← 10\n            a + k\n        else\n             a ← sum(\n    [k,\n   20])\n             a\n   r * 2\n";
    fs::write(dir.join("main.tes"), source).unwrap();
    let cases = [("1", "22"), ("2", "44")];
    check(dir, "before", &cases);
    let (formatted, text) = tessera(dir, &["fmt", "main.tes"]);
    assert!(formatted, "{text}");
    check(dir, "after", &cases);
    let once = fs::read_to_string(dir.join("main.tes")).unwrap();
    assert!(once.contains("\n    else\n      a ← sum("), "{once}");
}

#[test]
fn a_layout_that_does_not_fit_is_explained() {
    for (body, expected) in REFUSED {
        let dir = tempfile::tempdir().unwrap();
        let source = format!("main(k) : Int → Int ←\n{body}");
        fs::write(dir.path().join("main.tes"), &source).unwrap();
        fs::write(dir.path().join("input"), "2").unwrap();
        let (ran, text) = tessera(dir.path(), &["run", "main.tes", "input"]);
        assert!(!ran && text.contains(expected), "{source}{text}");
    }
}

#[test]
fn an_arm_of_one_expression_can_start_on_the_next_line() {
    for (body, expected) in ONE_EXPRESSION {
        let dir = tempfile::tempdir().unwrap();
        let source = format!("main(k) : Int → Int ←\n{body}");
        fs::write(dir.path().join("main.tes"), &source).unwrap();
        check(dir.path(), &source, &[("2", expected)]);
    }
}

/// The value of a run, or the message of its failure without its place.
fn outcome(dir: &Path) -> (bool, String) {
    let (ran, text) = tessera(dir, &["run", "main.tes", "input"]);
    let first = text.lines().next().unwrap_or_default();
    let message = first.rsplit_once(".tes:").map_or(first, |(_, rest)| {
        rest.split_once(": ").map_or(rest, |(_, message)| message)
    });
    (ran, message.to_owned())
}

#[test]
fn every_statement_means_the_same_in_every_place() {
    let mut outcomes = std::collections::BTreeSet::new();
    for (name, statement) in STATEMENTS {
        for pair in [
            placed(statement),
            in_lambda(statement),
            in_binding(statement),
        ] {
            let [arms, bodies] = pair.map(|source| {
                let dir = tempfile::tempdir().unwrap();
                let file = dir.path().join("main.tes");
                fs::write(&file, &source).unwrap();
                let (formatted, text) = tessera(dir.path(), &["fmt", "main.tes"]);
                assert!(formatted, "{name}: {text}\n{source}");
                let after = fs::read_to_string(&file).unwrap();
                assert_eq!(after, source, "{name}");
                KEYS.map(|key| {
                    fs::write(dir.path().join("input"), key).unwrap();
                    outcome(dir.path())
                })
            });
            assert_eq!(arms, bodies, "{name}");
            assert!(arms.iter().any(|(ran, _)| *ran), "{name}: {arms:?}");
            outcomes.extend(arms);
        }
    }
    // Values, checked calls that return early, and failures of a wildcard and
    // of a loop are all among them.
    for part in ["Ok(", "is large", "division by zero"] {
        assert!(
            outcomes.iter().any(|(_, text)| text.contains(part)),
            "{part}: {outcomes:?}"
        );
    }
}

/// Statements before a last line, and the line of the one whose value is not
/// used. A value can be dropped if it is Unit, or the whole value of a checked
/// call, in each arm that gives it (bn-3bdjy).
const DROPPED: &[(&str, Option<usize>)] = &[
    ("small(k)?", None),
    ("((small(k)?))", None),
    ("(small(k))?", None),
    ("k + 1\n  → small?", None),
    ("Ok(small(k)?)?", None),
    ("()", None),
    ("unit(k)", None),
    ("unit(small(k)?)", None),
    ("for x in [k]\n  unit(x)", None),
    ("if k = 2 then small(k)? else small(1)?", None),
    ("(if k = 2 then small(k)? else small(1)?)", None),
    ("if k = 2 then unit(small(k)?) else ()", None),
    (
        "if k = 2 then small(k)?\nelse if k = 3 then small(1)?\nelse\n  a ← 1\n  small(a)?",
        None,
    ),
    (
        "match k\n  2 → small(k)?\n  _ →\n    unit(k)\n    small(1)?",
        None,
    ),
    ("1 + small(k)?", Some(1)),
    ("-small(k)?", Some(1)),
    ("1 < small(k)?", Some(1)),
    ("small(k)? → small", Some(1)),
    ("k + 1\n  → small", Some(1)),
    ("small(k)", Some(1)),
    ("[small(k)?]", Some(1)),
    ("f\"{small(k)?}\"", Some(1)),
    ("(1, small(k)?)", Some(1)),
    ("(unit(k), unit(k))", Some(1)),
    ("⟨a: small(k)?⟩", Some(1)),
    ("x ↦ small(x)?", Some(1)),
    ("(x ↦ small(x)?)", Some(1)),
    ("small", Some(1)),
    // A name is not the call that gave its value.
    ("a ← small(k)?\na", Some(2)),
    ("if k = 2 then 0 else small(k)?", Some(1)),
    ("if k = 2 then small(k)? else 0", Some(1)),
    ("1 + (if k = 2 then small(k)? else small(1)?)", Some(1)),
    (
        "if k = 2 then small(k)?\nelse if k = 3 then 1\nelse small(1)?",
        Some(2),
    ),
    (
        "if k = 2 then\n  small(k)?\nelse\n  a ← small(k)?\n  a",
        Some(5),
    ),
    ("match k\n  2 → small(k)?\n  _ → 7", Some(3)),
    (
        "match k\n  2 →\n    small(k)?\n    k + 1\n  _ → small(1)?",
        Some(4),
    ),
];

#[test]
fn only_a_checked_or_unit_value_can_be_dropped() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    fs::write(dir.join("input"), "2").unwrap();
    for &(place, before, column, after) in PLACES {
        for (statement, unused) in DROPPED {
            let head = format!("{HELPER}main(k) : Int → Result Int String ←\n{before}");
            let block = indented(&format!("{statement}\nOk(k)"), column);
            let source = format!("{head}{block}{after}");
            fs::write(dir.join("main.tes"), &source).unwrap();
            let (ran, text) = tessera(dir, &["run", "main.tes", "input"]);
            let Some(line) = unused else {
                assert_eq!(text, "⟨result: Ok(2)⟩", "{place}\n{source}");
                continue;
            };
            assert!(!ran, "{place}: {text}\n{source}");
            let line = line + head.lines().count();
            assert_eq!(
                found(&text),
                (Found::Unused, line),
                "{place}: {text}\n{source}"
            );
        }
    }
}

/// A simulation runs a program under the same rule. The lines of its own
/// sections are directives, so none of them can drop a value.
#[test]
fn a_simulation_follows_the_rule_for_dropped_values() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let simulate = |body: &str, before: &str, after: &str| {
        let source = format!(
            "use std.io (printOrFail)\ng(n) : Int → Result Int IOError ← Ok(n)\nmain(k) : Int → Result Int IOError ←\n{body}\n  Ok(k)\n\nsim \"arms\"\n  setup\n    sim.model(\"process/1\")\n    sim.grantStdout()\n  run\n{before}    outcome ← main(2)\n  expect\n    sim.output(outcome) = \"⟨result: Ok(2)⟩\"\n    sim.stdout() = \"arm\\n\"\n{after}"
        );
        fs::write(dir.join("main.tes"), source).unwrap();
        tessera(dir, &["sim", "main.tes"])
    };
    let good = "  if k = 2 then printOrFail(\"arm\") else ()\n  if k = 2 then g(k)? else g(1)?";
    let (ran, text) = simulate(good, "", "");
    assert!(ran, "{text}");
    for bad in ["1 + g(k)?", "if k = 2 then 0 else g(k)?"] {
        let (ran, text) = simulate(&format!("  printOrFail(\"arm\")\n  {bad}"), "", "");
        assert!(!ran, "{text}");
        assert_eq!(found(&text), (Found::Unused, 5), "{text}");
    }
    for line in ["g(2)?", "1 + g(2)?", "if true then 0 else g(2)?", "()"] {
        let line = format!("    {line}\n");
        for (at, (ran, text)) in [
            ("main.tes:13: ", simulate(good, &line, "")),
            ("main.tes:17: ", simulate(good, "", &line)),
        ] {
            assert!(!ran && text.contains(at), "{at}{line}{text}");
        }
    }
}

/// What a run found, and the line that an error names.
fn found(text: &str) -> (Found, usize) {
    let messages = [
        ("expected this line in the same column", Found::Misplaced),
        // The module reader sees these first in the body of a function.
        ("expected an indented body below '←'", Found::Misplaced),
        ("duplicate local", Found::Reused),
        ("duplicate binding", Found::Reused),
        ("the value of this line is not used", Found::Unused),
        (
            "expected the final expression of this block",
            Found::NoFinal,
        ),
        ("tabs in indentation", Found::Tab),
    ];
    let (_, found) = messages
        .into_iter()
        .find(|(message, _)| text.contains(message))
        .unwrap_or_else(|| panic!("another failure: {text}"));
    let place = text.split_once("main.tes:").unwrap().1;
    let place = place.strip_prefix("line ").unwrap_or(place);
    (found, place.split(':').next().unwrap().parse().unwrap())
}

#[test]
fn a_layout_means_the_same_in_every_place() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    fs::write(dir.join("input"), "2").unwrap();
    for &(place, before, column, after) in PLACES {
        for &(name, lines, expected, line) in LAYOUTS {
            let head = format!("{HELPER}main(k) : Int → Result Int String ←\n{before}");
            let block: String = lines
                .iter()
                .map(|&(offset, text)| match text.strip_prefix('\t') {
                    Some(text) => format!("\t{text}\n"),
                    None => {
                        let column = column.checked_add_signed(offset).unwrap();
                        format!("{}{text}\n", " ".repeat(column))
                    }
                })
                .collect();
            let source = format!("{head}{block}{after}");
            fs::write(dir.join("main.tes"), &source).unwrap();
            let (ran, text) = tessera(dir, &["run", "main.tes", "input"]);
            if let Found::Value(value) = expected {
                assert_eq!(
                    text,
                    format!("⟨result: {value}⟩"),
                    "{place}, {name}\n{source}"
                );
                continue;
            }
            assert!(!ran, "{place}, {name}: {text}\n{source}");
            let line = line + head.lines().count();
            assert_eq!(
                found(&text),
                (expected, line),
                "{place}, {name}: {text}\n{source}"
            );
        }
    }
}

/// The program of bn-1qn6e, in the interpreter and a stock build.
#[test]
fn a_lambda_in_a_partial_application_keeps_its_parameter() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let source = "use std.task\n\none(unit: Unit) → Int ← 1\n\nrun(body, unit) ← body(())\n\nmain(n: Int) → Int ←\n  if n = 0 then task.scope(run(other ↦ task.scope(one)))\n  else 2\n";
    fs::write(dir.join("main.tes"), source).unwrap();
    check(dir, "tasks", &[("0", "1"), ("1", "2")]);
    for backend in builds::backends() {
        let (built, text) = tessera(
            dir,
            &["build", "--backend", backend, "main.tes", "-o", backend],
        );
        assert!(built, "{text}");
        for (input, expected) in [("0", "⟨result: 1⟩"), ("1", "⟨result: 2⟩")] {
            fs::write(dir.join("input"), input).unwrap();
            let output = Command::new(dir.join(backend))
                .stdin(fs::File::open(dir.join("input")).unwrap())
                .output()
                .unwrap();
            assert_eq!(String::from_utf8(output.stdout).unwrap().trim(), expected);
        }
    }
}

#[cfg(all(
    feature = "native-cranelift",
    target_os = "linux",
    target_arch = "x86_64",
    target_env = "gnu"
))]
#[path = "support/packaged.rs"]
mod packaged;

#[cfg(all(
    feature = "native-cranelift",
    target_os = "linux",
    target_arch = "x86_64",
    target_env = "gnu"
))]
#[test]
fn names_in_an_arm_match_in_every_build() {
    let packaged = packaged::Packaged::new();
    packaged::each(CASES, |(name, source, cases)| {
        let program = packaged.program(name, source);
        let inputs: Vec<_> = cases.iter().map(|&(input, _)| ("", input)).collect();
        for run in packaged.compare(&program, &inputs) {
            assert!(run.status.success(), "{name}: {run:?}");
        }
    });
}

#[cfg(all(
    feature = "native-cranelift",
    target_os = "linux",
    target_arch = "x86_64",
    target_env = "gnu"
))]
#[test]
fn every_statement_in_an_arm_matches_in_every_build() {
    let packaged = packaged::Packaged::new();
    let inputs = KEYS.map(|key| ("", key));
    packaged::each(STATEMENTS, |(name, statement)| {
        let [arms, _] = placed(statement);
        packaged.compare(&packaged.program(name, &arms), &inputs);
    });
}

#[cfg(all(
    feature = "native-cranelift",
    target_os = "linux",
    target_arch = "x86_64",
    target_env = "gnu"
))]
#[test]
fn every_statement_in_a_lambda_matches_in_every_build() {
    let packaged = packaged::Packaged::new();
    let inputs = KEYS.map(|key| ("", key));
    packaged::each(STATEMENTS, |(name, statement)| {
        let [lambda, _] = in_lambda(statement);
        packaged.compare(&packaged.program(name, &lambda), &inputs);
    });
}

#[cfg(all(
    feature = "native-cranelift",
    target_os = "linux",
    target_arch = "x86_64",
    target_env = "gnu"
))]
#[test]
fn a_checked_effect_can_start_an_arm_in_every_build() {
    let packaged = packaged::Packaged::new();
    let source = "use std.io (printOrFail, tryPrint)\nmain(k: Int) → Result Int IOError ←\n  if k = 0 then Ok(0)\n  else if k = 1 then\n    tryPrint(\"one\")?\n    if k = 2 then printOrFail(\"never\") else printOrFail(\"arm\")\n    Ok(k)\n  else\n    tryPrint(\"first\")?\n    n ← k + 1\n    tryPrint(f\"later {n}\")?\n    Ok(n)\n";
    let mut program = packaged.program("effects", source);
    program.effects = true;
    let runs = packaged.compare(&program, &[("", "0"), ("", "1"), ("", "2")]);
    for (run, printed) in runs.iter().zip(["", "one\narm\n", "first\nlater 3\n"]) {
        let text = packaged::text(&run.stdout);
        assert!(run.status.success() && text.starts_with(printed), "{run:?}");
    }
}
