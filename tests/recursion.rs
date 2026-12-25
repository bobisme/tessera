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
    let (ok, text) = tessera(
        dir,
        &["build", "--backend", "rust", "main.tes", "-o", "program"],
    );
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

/// A declared length in a result (bn-3jq2a). `CALL|OTHER` is the recursive
/// call and what an ordinary function has in its place, so that the first
/// input takes the same path through both.
const LENGTHS: &[(&str, &str, &str)] = &[
    (
        "vector",
        "last(xs) : Seq (Vec Int _) → Vec Int 2 ← match xs\n  [x] → x\n  [_, ..rest] → {last(rest)|[0, 0]}\n  [] → [0, 0]\n",
        "length(last(xs))",
    ),
    (
        "tuple",
        "last(xs) : Seq (Vec Int _) → (Int, Vec Int 2) ← match xs\n  [x] → (1, x)\n  [_, ..rest] → {last(rest)|(0, [0, 0])}\n  [] → (0, [0, 0])\n",
        "length(last(xs).1)",
    ),
    (
        "record",
        "last(xs) : Seq (Vec Int _) → ⟨n: Int ∥ v: Vec Int 2⟩ ← match xs\n  [x] → ⟨n: 1 ∥ v: x⟩\n  [_, ..rest] → {last(rest)|⟨n: 0 ∥ v: [0, 0]⟩}\n  [] → ⟨n: 0 ∥ v: [0, 0]⟩\n",
        "length(last(xs).v)",
    ),
    (
        "option",
        "last(xs) : Seq (Vec Int _) → Option (Int, Vec Int 2) ← match xs\n  [x] → Some((1, x))\n  [_, ..rest] → {last(rest)|None()}\n  [] → None()\n",
        "match last(xs)\n    Some(p) → length(p.1)\n    None → 0",
    ),
    (
        "items",
        "same(xs) : Seq (Vec Int _) → Seq (Vec Int _) ← xs\nlast(xs) : Seq (Vec Int _) → Seq (Vec Int 2) ← match xs\n  [_] → same(xs)\n  [_, ..rest] → {last(rest)|[]}\n  [] → []\n",
        "sum(map(length, last(xs)))",
    ),
    (
        // `?` returns the error early, and the length is in the other case.
        "propagated",
        "g(x) : Vec Int _ → Result (Vec Int _) Int ← if length(x) = 9 then Err(1) else Ok(x)\nlast(xs) : Seq (Vec Int _) → Result (Vec Int 2) Int ← match xs\n  [x] → Ok(g(x)?)\n  [_, ..rest] → {last(rest)|Err(3)}\n  [] → Err(0)\n",
        "match last(xs)\n    Ok(v) → length(v)\n    Err(e) → e",
    ),
    (
        // Fails before `ensures` reads the result, which is false.
        "ensures",
        "last(xs: Seq (Vec Int _)) → Result (Vec Int 2) Int\n  spec\n    ensures not isOk(result)\n  ← match xs\n    [x] → Ok(x)\n    [_, ..rest] → {last(rest)|Err(3)}\n    [] → Err(0)\n",
        "match last(xs)\n    Ok(v) → length(v)\n    Err(e) → e",
    ),
    (
        "mutual",
        "last(xs) : Seq (Vec Int _) → Vec Int 2 ← match xs\n  [x] → x\n  [_, ..rest] → {next(rest)|[0, 0]}\n  [] → [0, 0]\nnext(xs) : Seq (Vec Int _) → Vec Int 2 ← match xs\n  [x] → x\n  [_, ..rest] → {last(rest)|[0, 0]}\n  [] → [0, 0]\n",
        "length(last(xs))",
    ),
];

fn diagnostic(source: &str, input: &str) -> Result<String, serde_json::Value> {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("main.tes"), source).unwrap();
    fs::write(dir.path().join("input"), input).unwrap();
    let (ok, text) = tessera(dir.path(), &["run", "--json", "main.tes", "input"]);
    if ok {
        return Ok(text);
    }
    let mut failure: serde_json::Value = serde_json::from_str(&text).unwrap();
    for span in ["declaration", "call"] {
        failure[span]["file"] = "main.tes".into();
    }
    Err(failure)
}

/// The source with the recursive calls, and with what replaces them.
fn both(source: &str) -> [String; 2] {
    [0, 1].map(|form| {
        let mut parts = source.split(['{', '}']);
        let mut text = parts.next().unwrap().to_owned();
        while let Some(choice) = parts.next() {
            text += choice.split('|').nth(form).unwrap();
            text += parts.next().unwrap();
        }
        text
    })
}

#[test]
fn declared_lengths_are_compared_when_a_call_returns() {
    for (name, functions, result) in LENGTHS {
        let main = format!("main(xs) : Seq (Vec Int _) → Int ←\n  {result}\n");
        let [recursive, ordinary] = both(&format!("{functions}{main}"));
        let failure = diagnostic(&recursive, "[[[1]]]").unwrap_err();
        let expected = "shape [1] does not match expected [2]";
        assert_eq!(failure["message"], expected, "{name}: {failure}");
        assert_eq!(failure["operation"], "type ascription", "{name}: {failure}");
        assert_eq!(failure["class"], "precondition", "{name}: {failure}");
        let call = result.find("last").unwrap() + 2;
        let line = recursive
            .lines()
            .position(|line| line.starts_with("main"))
            .unwrap()
            + 2;
        for span in ["declaration", "call"] {
            assert_eq!(failure[span]["line"], line, "{name}: {failure}");
            assert_eq!(failure[span]["start"], call, "{name}: {failure}");
        }
        assert_eq!(Err(failure), diagnostic(&ordinary, "[[[1]]]"), "{name}");

        // The innermost call fails first, where it is written.
        for deep in ["[[[9,9],[1]]]", "[[[9,9],[9,9],[9,9],[1]]]"] {
            let failure = diagnostic(&recursive, deep).unwrap_err();
            assert_eq!(failure["message"], expected, "{name}: {failure}");
            let inner = failure["declaration"]["line"].as_u64().unwrap() as usize - 1;
            let inner = recursive.lines().nth(inner).unwrap();
            assert!(inner.contains("..rest] →"), "{name}: {failure}");
            assert_eq!(failure["call"]["line"], line, "{name}: {failure}");
            assert_eq!(failure["call"]["start"], call, "{name}: {failure}");
        }
        let good = diagnostic(&recursive, "[[[1,2]]]");
        if *name == "ensures" {
            let failure = good.unwrap_err();
            assert_eq!(failure["message"], "postcondition was false", "{failure}");
        } else {
            assert_eq!(good, Ok("⟨result: 2⟩".into()), "{name}");
            let deep = diagnostic(&recursive, "[[[1],[9],[1,2]]]");
            assert_eq!(deep, Ok("⟨result: 2⟩".into()), "{name}");
        }
    }
}

#[test]
fn declared_lengths_are_compared_in_callbacks_and_entries() {
    let tree = |main: &str| {
        format!(
            "type Tree ← Leaf(Vec Int _) | Node(Seq Tree)\n\nf(t: Tree) → Vec Int 2 ← match t\n  Leaf(v) → v\n  Node(items) → map(f, items)[0]\n\nmain(xs: Seq (Vec Int _)) → Int ← {main}\n"
        )
    };
    for (main, line, start) in [
        ("length(f(Node([Node([Leaf(xs[0])])])))", 5, 22),
        ("sum(map(x ↦ length(f(Leaf(x))), xs))", 7, 59),
        ("sum(parMap(x ↦ length(f(Leaf(x))), xs))", 7, 62),
    ] {
        let source = tree(main);
        let failure = diagnostic(&source, "[[[1]]]").unwrap_err();
        assert_eq!(failure["message"], "shape [1] does not match expected [2]");
        assert_eq!(failure["declaration"]["line"], line, "{main}: {failure}");
        assert_eq!(failure["declaration"]["start"], start, "{main}: {failure}");
        assert_eq!(failure["call"]["line"], 7, "{main}: {failure}");
        assert_eq!(diagnostic(&source, "[[[1,2]]]"), Ok("⟨result: 2⟩".into()));
    }

    // A helper that calls the function is not named, as for an ordinary call.
    let (_, last, _) = LENGTHS[0];
    let helper = "h(xs) : Seq (Vec Int _) → Int ← length(last(xs))\nmain(xs) : Seq (Vec Int _) → Int ← 1 + h(xs)\n";
    let [recursive, ordinary] = both(&format!("{last}{helper}"));
    let failure = diagnostic(&recursive, "[[[1]]]").unwrap_err();
    assert_eq!(failure["call"]["line"], 5, "{failure}");
    assert_eq!(Err(failure), diagnostic(&ordinary, "[[[1]]]"));

    // The entry itself reports its result, and a call to it the ascription.
    let entry = "main(xs) : Seq (Vec Int _) → Vec Int 2 ← match xs\n  [x] → x\n  [_, ..rest] → main(rest)\n  [] → [0, 0]\n";
    for (input, class) in [
        ("[[[1]]]", "postcondition"),
        ("[[[9,9],[1]]]", "precondition"),
    ] {
        let failure = diagnostic(entry, input).unwrap_err();
        assert_eq!(failure["class"], class, "{failure}");
    }
}

/// An expanded call has a step that compares the result. A recursive call has
/// it too, and two more: the call, and entering the function.
#[test]
fn a_recursive_call_costs_two_steps_more() {
    let source = "type Tree ← Leaf(Int) | Node(Seq Tree)\n\nf(t: Tree) → Int ← match t\n  Leaf(n) → n\n  Node(items) → {length(map(f, items))|0}\n\nmain(n: Int) → Int ← f(Leaf(n))\n";
    let dir = tempfile::tempdir().unwrap();
    let [recursive, ordinary] = both(source).map(|source| {
        fs::write(dir.path().join("main.tes"), source).unwrap();
        fs::write(dir.path().join("input"), "5").unwrap();
        (1..100)
            .find(|limit| {
                let limit = format!("--max-work={limit}");
                tessera(dir.path(), &["run", "main.tes", "input", &limit]).0
            })
            .unwrap()
    });
    assert_eq!(recursive, ordinary + 2);
}

/// The recursive call has the declared length, and a branch beside it does not.
#[test]
fn a_branch_does_not_lend_its_length_to_the_others() {
    let source = "f(xs, z) : Seq (Vec Int _) × Vec Int 2 → Option (Seq Int, Vec Int 2) ← match xs
  [] → Some(([1], z))
  [x] → Some((z, x))
  [_, ..rest] → f(rest, z)
main(xs, z) : Seq (Vec Int _) × Vec Int 2 → Int ← match f(xs, z)
  Some(p) → length(p.1)
  None → 0
";
    for (input, line) in [("[[[1]],[0,0]]", 5), ("[[[1,2],[1]],[0,0]]", 4)] {
        let failure = diagnostic(source, input).unwrap_err();
        assert_eq!(failure["message"], "shape [1] does not match expected [2]");
        assert_eq!(failure["declaration"]["line"], line, "{failure}");
    }
    for input in ["[[],[0,0]]", "[[[1],[1,2]],[0,0]]"] {
        assert_eq!(diagnostic(source, input), Ok("⟨result: 2⟩".into()));
    }

    // Branches that prove two lengths prove none.
    let branches = |declared: &str| {
        format!(
            "f(xs, y, z) : Seq Int × Vec Int 2 × Vec Int 3 → Vec Int {declared} ← match xs
  [] → y
  [_] → z
  [_, ..rest] → f(rest, y, z)
main(xs, y, z) : Seq Int × Vec Int 2 × Vec Int 3 → Int ← length(f(xs, y, z))
"
        )
    };
    let input = "[[5,5],[0,0],[1,2,3]]";
    assert_eq!(diagnostic(&branches("_"), input), Ok("⟨result: 3⟩".into()));
    let failure = diagnostic(&branches("2"), input).unwrap_err();
    assert_eq!(failure["message"], "shape [3] does not match expected [2]");
    assert_eq!(failure["declaration"]["line"], 4, "{failure}");
}
