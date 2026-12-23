//! Functions that call themselves on smaller parts (bn-v1klh).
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

fn run(source: &str, input: &str) -> (bool, String) {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("main.tes"), source).unwrap();
    fs::write(dir.path().join("input"), input).unwrap();
    tessera(dir.path(), &["run", "main.tes", "input"])
}

const TREES: &str = r#"use std.collections as c

pub type Tree ← Leaf(Int) | Node(Seq Tree) | Named(Map String Tree)

pub total(t: Tree) → Int ← match t
  Leaf(n) → n
  Node(items) → sum(map(total, items))
  Named(table) → sum(map(((_, item)) ↦ total(item), c.mapEntries(table)))

double(t: Tree) → Tree ← match t
  Leaf(n) → Leaf(n * 2)
  Node(items) → Node(map(double, items))
  Named(table) → Named(c.mapFromEntries(map(((k, v)) ↦ (k, double(v)), c.mapEntries(table))))

checked(t: Tree) → Result Int String ← match t
  Leaf(n) → if n < 0 then Err(f"bad {n}") else Ok(n)
  Node(items) → tryFold((acc, item) ↦ Ok(acc + checked(item)?), 0, items)
  Named(_) → Err("named")

even(ts: Seq Int) → Bool ← match ts
  [] → true
  [_, ..rest] → odd(rest)

odd(ts: Seq Int) → Bool ← match ts
  [] → false
  [_, ..rest] → even(rest)

stats(ts: Seq Int) → (Int, Int) ← match ts
  [] → (0, 0)
  [x, ..rest] →
    (n, s) ← stats(rest)
    (n + 1, s + x)

test total
  "tree": Node([Leaf(1), Named(c.mapFromEntries([("a", Leaf(2))])), Node([])]) ⇒ 3

test double
  "tree": Node([Leaf(1), Named(c.mapFromEntries([("a", Leaf(2))]))]) ⇒ Node([Leaf(2), Named(c.mapFromEntries([("a", Leaf(4))]))])

test checked
  "good": Node([Leaf(1), Node([Leaf(2), Leaf(3)])]) ⇒ Ok(6)
  "early error": Node([Leaf(1), Node([Leaf(-2), Leaf(-3)])]) ⇒ Err("bad -2")

test even
  "three": [1, 2, 3] ⇒ false
  "four": [1, 2, 3, 4] ⇒ true

test stats
  "pair": [4, 5] ⇒ (2, 9)
"#;

#[test]
fn trees_lists_and_mutual_calls() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    fs::write(dir.join("trees.tes"), TREES).unwrap();
    let (ok, text) = tessera(dir, &["test", "trees.tes"]);
    assert!(ok && text.contains("7 passed; 0 failed"), "{text}");

    // From another module, and inside parallel workers.
    fs::write(
        dir.join("main.tes"),
        "use trees (Leaf, Node, total)\n\npub main(n: Int) → Int ← sum(parMap(k ↦ total(Node([Leaf(k), Node([Leaf(n)])])), [1, 2, 3]))\n",
    )
    .unwrap();
    fs::write(dir.join("input"), "5").unwrap();
    let found = tessera(dir, &["run", "main.tes", "input"]);
    assert_eq!(found, (true, "⟨result: 21⟩".into()));
}

#[test]
fn ports_that_needed_recursion_pass_as_written() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("notes/investigations/bn-vzas6");
    for file in [
        "ports/luigi-6/attempt.tes",
        "batch2/ports/JxPath-10/attempt.tes",
        "batch2/scratch/rec/jx4-recursive.tes",
    ] {
        let (ok, text) = tessera(&root, &["test", file]);
        assert!(ok && text.contains("1 passed; 0 failed"), "{file}: {text}");
    }
}

#[test]
fn deep_values_reach_a_limit_and_not_the_end_of_the_stack() {
    let source = r"use std.math (max)
use std.seq (range)

type Tree ← Leaf(Int) | Node(Seq Tree)

depth(t: Tree) → Int ← match t
  Leaf(_) → 0
  Node(items) → 1 + fold((n, x) ↦ max(n, depth(x)), 0, items)

main(n: Int) → Int ← depth(fold((t, _) ↦ Node([t]), Leaf(1), range(0, n)))
";
    assert_eq!(run(source, "9999"), (true, "⟨result: 9999⟩".into()));
    let (ok, text) = run(source, "10000");
    assert!(
        !ok && text.contains("depth calls itself more than 10000 deep"),
        "{text}"
    );
}

#[test]
fn failures_and_contracts_name_the_source_line() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    fs::write(
        dir.join("main.tes"),
        r"inverse(ts: Seq Int) → Int
  spec
    requires length(ts) ≠ 1
  ← match ts
    [] → 0
    [x, ..rest] → quotient(10, x) + inverse(rest)

main(ts: Seq Int) → Int ← inverse(ts)
",
    )
    .unwrap();
    for (input, line, message) in [
        ("[[0, 1]]", 6, "division by zero"),
        // The first call has two items, and the second breaks the contract.
        ("[[1, 2]]", 3, "precondition was false"),
    ] {
        fs::write(dir.join("input"), input).unwrap();
        let (ok, text) = tessera(dir, &["run", "--json", "main.tes", "input"]);
        assert!(!ok);
        let failure: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(failure["message"], message, "{text}");
        assert_eq!(failure["declaration"]["line"], line, "{text}");
        assert_eq!(failure["call"]["line"], 8, "{text}");
    }
}

#[test]
fn what_recursion_does_not_support_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    for (source, why) in [
        (
            "down(n: Int) → Int ← if n = 0 then 0 else down(n - 1)\n",
            "without a smaller argument",
        ),
        (
            "len(ts) ← match ts\n  [] → 0\n  [_, ..rest] → 1 + len(rest)\n\nmain(n: Int) → Int ← len([n])\n",
            "needs a signature",
        ),
        (
            "len(ts: Seq (Type a)) → Int ← match ts\n  [] → 0\n  [_, ..rest] → 1 + len(rest)\n",
            "concrete types",
        ),
        (
            "all(f: (Int → Bool), ts: Seq Int) → Bool ← match ts\n  [] → true\n  [x, ..rest] → f(x) and all(f, rest)\n",
            "not functions",
        ),
        (
            "use std.io as io\n\nshow(ts: Seq Int) → Unit ← match ts\n  [] → io.printOrFail(\"done\")\n  [_, ..rest] → show(rest)\n",
            "cannot have effects; it has 'io.stdout'",
        ),
    ] {
        fs::write(dir.join("main.tes"), source).unwrap();
        let (ok, text) = tessera(dir, &["check", "main.tes"]);
        assert!(!ok && text.contains(why), "{source}{text}");
    }

    let source = "len(ts: Seq Int) → Int ← match ts\n  [] → 0\n  [_, ..rest] → 1 + len(rest)\n\nmain(n: Int) → Int ← len([n, n]) + 1\n\ntest main\n  \"two\": 5 ⇒ 3\n";
    fs::write(dir.join("main.tes"), source).unwrap();
    let (ok, text) = tessera(dir, &["build", "main.tes", "-o", "program"]);
    assert!(
        !ok && text.contains("'len' calls itself, and native builds"),
        "{text}"
    );
    let (_, text) = tessera(dir, &["test", "main.tes", "--mutate"]);
    assert!(text.contains("not changed: len;"), "{text}");
}

#[test]
fn parallel_workers_and_large_bodies_do_not_overflow_the_stack() {
    let parallel = r"use std.seq (range)

type Tree ← Leaf(Int) | One(Seq Tree) | Par(Seq Tree)

deep(n: Int, seed: Tree) → Tree ← fold((t, _) ↦ One([t]), seed, range(0, n))

f(t: Tree) → Int ← match t
  Leaf(n) → n
  One(items) → sum(map(f, items))
  Par(items) → sum(parMap(f, items))

main(n: Int) → Int ← f(deep(17, Par(map(k ↦ deep(n, Leaf(k)), range(0, 4)))))
";
    for depth in ["300", "5000"] {
        assert_eq!(run(parallel, depth), (true, "⟨result: 6⟩".into()));
    }

    // Each call holds one stack frame or more per nested fold.
    let nested = |calls: String, levels: usize| {
        (0..levels).fold(calls, |body, _| {
            format!("fold((a, _) ↦ a + {body}, 0, [1])")
        })
    };
    let source = format!(
        r"use std.seq (range)

type Tree ← Leaf(Int) | One(Seq Tree)

half(f: (Tree → Int), t: Tree) → Int ← {}

g(t: Tree) → Int ← match t
  Leaf(n) → n
  One([x, ..]) → {}
  One([]) → 0

main(n: Int) → Int ← g(fold((t, _) ↦ One([t]), Leaf(7), range(0, n)))
",
        nested("f(t)".into(), 14),
        nested("half(g, x)".into(), 14),
    );
    assert_eq!(run(&source, "100"), (true, "⟨result: 7⟩".into()));
    let (ok, text) = run(&source, "9990");
    assert!(
        ok && text == "⟨result: 7⟩" || !ok && text.contains("g needs too much stack"),
        "{text}"
    );
}
