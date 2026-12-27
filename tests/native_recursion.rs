//! Functions that call themselves, in packaged native programs (bn-592ew).
#![cfg(all(
    feature = "native-cranelift",
    target_os = "linux",
    target_env = "gnu",
    target_arch = "x86_64"
))]

#[path = "support/packaged.rs"]
mod packaged;

use packaged::{Packaged, Program, backends, call, diagnostic, each, start, text};
use std::{
    io::Read,
    path::Path,
    process::{Command, Output},
};

/// `(name, source, inputs, runs that succeed)`
type Case = (&'static str, &'static str, &'static [&'static str], usize);

const TOTAL: &str = "total(ts: Seq Int) → Int ← match ts
  [] → 0
  [x, ..rest] → x + total(rest)
";

/// The Rust backend compiles no recursion.
fn recursive<'a>(packaged: &Packaged, name: &'a str, source: &str) -> Program<'a> {
    let mut program = packaged.program(name, source);
    program.stock = false;
    program
}

fn matches(cases: &[Case]) {
    let packaged = Packaged::new();
    each(cases, |&(name, source, inputs, succeed)| {
        let program = recursive(&packaged, name, source);
        let cases: Vec<_> = inputs.iter().map(|input| ("", *input)).collect();
        let runs = packaged.compare(&program, &cases);
        let succeeded = runs.iter().filter(|run| run.status.success()).count();
        assert_eq!(succeeded, succeed, "{name}: {runs:?}");
    });
}

#[test]
fn lists_and_texts() {
    matches(&[
        (
            "sum-and-join",
            r#"total(ts: Seq I64) → I64 ← match ts
  [] → 0
  [x, ..rest] → x + total(rest)
join(ts: Seq String) → String ← match ts
  [] → "."
  [a, ..rest] → f"{a},{join(rest)}"
main(ns: Seq I64, ts: Seq String) → (I64, String, Seq I64) ← (total(ns), join(ts), map(n ↦ total([n, ..ns]), ns))
"#,
            &[
                r#"[[1,2,3],["a","é",""]]"#,
                "[[],[]]",
                r#"[[9223372036854775807,1],[]]"#,
            ],
            2,
        ),
        (
            "main-calls-itself",
            "main(xs: Seq Int) → Int ← match xs\n  [] → 0\n  [x, ..rest] → quotient(10, x) + main(rest)\n",
            &["[[4,5]]", "[[]]", "[[4,0,5]]"],
            2,
        ),
        (
            // The table is only passed on, and the text grows.
            "table-and-accumulator",
            r#"pick(ks: Seq Int, table: Seq String, out: String) → (String, Int) ← match ks
  [] → (out, length(table))
  [k, ..rest] → pick(rest, table, f"{out}{table[k]}")
main(ks: Seq Int, table: Seq String) → ((String, Int), Seq String) ← (pick(ks, table, "<"), table)
"#,
            &[
                r#"[[0,1,1,0],["a","bb"]]"#,
                r#"[[],[]]"#,
                r#"[[0,2],["a","bb"]]"#,
            ],
            2,
        ),
        (
            // The argument is read after the inner call.
            "read-again",
            "tails(ts: Seq String) → Seq String ← match ts
  [] → []
  [x, ..rest] →
    inner ← tails(rest)
    [f\"{x}{length(ts)}\", ..inner, ts[0]]
main(ts: Seq String) → Seq String ← tails(ts)\n",
            &[r#"[["a","b","c"]]"#, "[[]]"],
            2,
        ),
        (
            "two-lists",
            "f(a: Seq Int, b: Seq Int, k: Int) → Int ← match (a, b)
  ([], _) → k
  ([x, ..rest], []) → f(rest, [1, 2], k + x)
  (_, [_, ..rest]) → f(a, rest, k × 2 - 1)
main(a: Seq Int) → Int ← f(a, a, 1)\n",
            &["[[4,5,6]]", "[[]]"],
            2,
        ),
        (
            "early-error",
            r#"count(ts: Seq String) → Result (Int, Option String) String ← match ts
  [] → Ok((0, None()))
  [a, ..rest] →
    got ← count(rest)?
    if a = "x" then Err(f"bad {got.0}") else Ok((got.0 + 1, Some(a)))
main(ts: Seq String) → Result (Int, Option String) String ← count(ts)
"#,
            &[r#"[["a","b"]]"#, r#"[["a","x","b"]]"#],
            1,
        ),
        (
            // A constant leaves out the only inner call.
            "no-call-left",
            "f(ts: Seq Int) → Int ← match ts\n  [_, ..rest] → if true then length(rest) else f(rest)\n  _ → 7\nmain(ts: Seq Int) → Int ← f(ts)\n",
            &["[[1,2]]", "[[]]"],
            2,
        ),
    ]);
}

/// Types that contain themselves, tables, and inner calls in loops. The first
/// four are functions of ports in `notes/investigations/bn-vzas6`.
#[test]
fn trees_tables_and_loops() {
    matches(&[
        (
            "encoder",
            r#"type Py ← Null | Text(String) | List(Seq Py) | Dict(Map String Py) | Model(Seq (String, Py))
encode(v: Py, excludeNone: Bool) → Py ← match v
  Model(fields) → Dict(mapFromEntries(map(((k, x)) ↦ (k, encode(x, excludeNone)), filter(((_, x)) ↦ not(excludeNone) or x ≠ Null, fields))))
  List(items) → List(map(x ↦ encode(x, excludeNone), items))
  Dict(entries) → Dict(mapFromEntries(map(((k, x)) ↦ (k, encode(x, excludeNone)), mapEntries(entries))))
  _ → v
main(s: String, b: Bool) → (Py, Bool) ←
  v ← List([Model([("a", Null()), (s, Text(s)), ("c", Model([(s, Null())]))]), Dict(mapFromEntries([(s, Model([]))]))])
  (encode(v, b), encode(v, b) = v)
"#,
            &[r#"["b",true]"#, r#"["b",false]"#, r#"["a",true]"#],
            3,
        ),
        (
            "greater-than",
            "use std.seq as seq
type Value ← Number(F64) | Collection(Seq Value)
greaterThan(left: Value, right: Value) → Bool ← match (left, right)
  (Collection(lefts), Collection(rights)) → seq.any(b ↦ seq.any(a ↦ greaterThan(a, b), lefts), rights)
  (Collection(lefts), _) → seq.any(a ↦ greaterThan(a, right), lefts)
  (_, Collection(rights)) → seq.any(b ↦ greaterThan(b, left), rights)
  (Number(l), Number(r)) → l > r
main(x: F64, y: F64) → Seq Bool ←
  a ← Collection([Number(x), Collection([Number(y), Number(1.5)])])
  [greaterThan(a, Number(y)), greaterThan(Number(x), a), greaterThan(a, a), greaterThan(Collection([]), a)]\n",
            &["[1,2]", "[2,1]", "[1.5,1.5]"],
            3,
        ),
        (
            "insert-by-path",
            r#"use std.collections as collections
type Entry ← Leaf(Int) | Group(Map String Entry)
childrenOf(entries: Map String Entry, name: String) → Result (Map String Entry) String ←
  match collections.mapLookup(name, entries)
    None → Ok(mapFromEntries([]))
    Some(Group(children)) → Ok(children)
    Some(Leaf(_)) → Err(f"Unexpected entry found at path '{name}'")
insert(entries: Map String Entry, parts: Seq String, value: Int) → Result (Map String Entry) String ←
  match parts
    [] → Ok(entries)
    [last] → if containsKey(last, entries) then Err(f"'{last}' already exists") else Ok(mapInsert(last, Leaf(value), entries))
    [name, ..rest] →
      children ← childrenOf(entries, name)?
      Ok(mapInsert(name, Group(insert(children, rest, value)?), entries))
main(paths: Seq (Seq String)) → Result (Map String Entry) String ←
  tryFold((all, path) ↦ insert(all, path, length(path)), mapFromEntries([]), paths)
"#,
            &[
                r#"[[["a","b","c"],["a","b","d"],["a","e"],["f"]]]"#,
                r#"[[["a","b"],["a","b"]]]"#,
                r#"[[["a"],["a","b","c"]]]"#,
                "[[[],[]]]",
            ],
            2,
        ),
        (
            "search-tree",
            "type TreeNode ← TreeNode(⟨left: Option TreeNode ∥ val: Int ∥ right: Option TreeNode⟩)
valueOf(tree: TreeNode) → Int ← match tree
  TreeNode(node) → node.val
lowest(root: Option TreeNode, p: TreeNode, q: TreeNode) → Option TreeNode ← match root
  Some(TreeNode(node)) if node.val > valueOf(p) and node.val > valueOf(q) → lowest(node.left, p, q)
  Some(TreeNode(node)) if node.val < valueOf(p) and node.val < valueOf(q) → lowest(node.right, p, q)
  _ → root
leaf(val: Int) → TreeNode ← TreeNode(⟨left: None() ∥ val: val ∥ right: None()⟩)
branch(l: TreeNode, val: Int, r: TreeNode) → TreeNode ← TreeNode(⟨left: Some(l) ∥ val: val ∥ right: Some(r)⟩)
main(p: Int, q: Int) → (Option TreeNode, Option TreeNode) ←
  root ← branch(branch(leaf(0), 2, branch(leaf(3), 4, leaf(5))), 6, branch(leaf(7), 8, leaf(9)))
  (lowest(Some(root), leaf(p), leaf(q)), lowest(None(), root, root))\n",
            &["[2,4]", "[3,5]", "[7,9]", "[2,8]", "[20,30]"],
            5,
        ),
        (
            // A leaf with a type parameter, a table that grows, and one that is kept.
            "generic-and-tables",
            r#"pub opaque type Box[item] ← Box(Type item) | Nothing()
type Tree ← Leaf(Box[String]) | Node(Seq Tree)
count(t: Tree, skip: Set String, m: Map String Int) → Map String Int ← match t
  Leaf(Nothing()) → m
  Leaf(Box(s)) → if containsKey(s, skip) then m else mapInsert(s, getOr(mapGetOr(s, m), 0) + 1, m)
  Node(items) → fold((all, x) ↦ count(x, skip, all), m, items)
mapGetOr(s: String, m: Map String Int) → Option Int ← if containsKey(s, m) then Some(mapGet(s, m)) else None()
main(words: Seq String, k: Int) → (Map String Int, Set String) ←
  skip ← setFromItems(["the", "a"])
  t ← Node(map(w ↦ Node([Leaf(Box(w)), Node([Leaf(Box(f"{w}{k}")), Leaf(Nothing())]), Leaf(Box("a"))]), words))
  (count(t, skip, mapFromEntries([("x", quotient(6, k))])), skip)
"#,
            &[
                r#"[["the","b","b","x"],1]"#,
                r#"[[],3]"#,
                r#"[["b"],0]"#,
            ],
            2,
        ),
        (
            // A failure in one of the later items, at different depths.
            "failure-in-a-loop",
            "type Tree ← Leaf(Int) | Node(Seq Tree)
total(t: Tree, k: Int) → Int ← match t
  Leaf(n) → quotient(100, n)
  Node(items) → sum(map(x ↦ k × total(x, k + 1), items))
main(a: Int, b: Int) → Int ← total(Node([Leaf(1), Node([Leaf(2), Leaf(a)]), Leaf(b)]), 1)\n",
            &["[4,5]", "[0,5]", "[4,0]", "[0,0]"],
            1,
        ),
    ]);
}

/// Functions that call each other, and groups of them that call other groups.
#[test]
fn groups_of_functions() {
    matches(&[
        (
            "even-and-odd",
            "even(ts: Seq Int) → Bool ← match ts\n  [] → true\n  [_, ..rest] → odd(rest)\nodd(ts: Seq Int) → Bool ← match ts\n  [] → false\n  [_, ..rest] → even(rest)\nmain(ts: Seq Int) → (Bool, Bool) ← (even(ts), odd(ts))\n",
            &["[[1,2,3]]", "[[]]"],
            2,
        ),
        (
            // Other parameters and results in each, and a failure in either.
            "different-signatures",
            r#"words(ts: Seq String, k: Int) → (String, Int) ← match ts
  [] → (".", k)
  [x, ..rest] →
    n ← count(k - 1, [x], rest)
    (f"{x}{n}", quotient(12, k))
count(k: Int, seen: Seq String, ts: Seq String) → Int ← match ts
  [] → length(seen)
  [x, ..rest] → if x = "s" then count(k, [..seen, x], rest) else words(rest, k).1
main(ts: Seq String, k: Int) → ((String, Int), Int) ← (words(ts, k), count(k, ["a", "b"], ts))
"#,
            &[
                r#"[["a","s","s","b","c"],5]"#,
                r#"[["a","b","c","d"],1]"#,
                r#"[["s","s"],0]"#,
                r#"[[],0]"#,
            ],
            2,
        ),
        (
            // Port luigi-6, and its table inside the tree.
            "freeze",
            "use std.collections as collections
type Value ← Scalar(String) | List(Seq Value) | Tuple(Seq Value) | Dict(Map String Value) | FrozenDict(Map String Value)
freeze(value: Value) → Value ← match value
  Dict(entries) → FrozenDict(freezeEntries(entries))
  FrozenDict(entries) → FrozenDict(freezeEntries(entries))
  List(items) → Tuple(map(freeze, items))
  Tuple(items) → Tuple(map(freeze, items))
  _ → value
freezeEntries(entries: Map String Value) → Map String Value ←
  collections.mapFromEntries(map(entry ↦ (entry.0, freeze(entry.1)), collections.mapEntries(entries)))
main(s: String) → (Value, Bool) ←
  v ← List([Scalar(s), Dict(mapFromEntries([(s, List([Scalar(\"b\")])), (\"c\", Dict(mapFromEntries([])))]))])
  (freeze(v), freeze(v) = freeze(freeze(v)))\n",
            &[r#"["a"]"#, r#"["c"]"#],
            2,
        ),
        (
            // One group calls another one, which main calls too.
            "two-groups",
            "total(ts: Seq Int) → Int ← match ts\n  [] → 0\n  [x, ..rest] → quotient(60, x) + total(rest)
both(ts: Seq Int, all: Seq Int) → Int ← match ts\n  [] → total(all)\n  [_, ..rest] → total(rest) + also(all, rest)
also(all: Seq Int, ts: Seq Int) → Int ← match ts\n  [] → 1\n  [x, ..rest] → x × both(rest, all)
main(ts: Seq Int) → (Int, Int) ← (both(ts, [5, ..ts]), total(ts))\n",
            &["[[4,5,6]]", "[[]]", "[[3,0]]"],
            2,
        ),
        (
            // Constants leave `f` as the only one that calls itself.
            "fewer-calls-left",
            "f(ts: Seq Int) → Int ← match ts\n  [] → 1\n  [x, ..rest] → if x > 4 then f(rest) else g(rest) + x
g(ts: Seq Int) → Int ← match ts\n  [] → 2\n  [x, ..rest] → if true then length(rest) + x else f(rest)
main(ts: Seq Int) → (Int, Int) ← (f(ts), g(ts))\n",
            &["[[5,6,1,2]]", "[[]]"],
            2,
        ),
    ]);
}

/// Lengths in parameters and results. `run` compares a result when the function
/// returns, and names the call that gets it and the outermost one.
#[test]
fn declared_lengths() {
    matches(&[
        (
            "vector",
            "last(xs) : Seq (Vec Int _) → Vec Int 2 ← match xs\n  [x] → x\n  [_, ..rest] → last(rest)\n  [] → [0, 0]\nhelp(xs) : Seq (Vec Int _) → Int ← length(last(xs))\nmain(xs) : Seq (Vec Int _) → Int ← 1 + help(xs)\n",
            &["[[[1,2]]]", "[[[9],[1,2]]]", "[[[1]]]", "[[[9,9],[9,9],[1]]]", "[[]]"],
            3,
        ),
        (
            "nested",
            "f(xs) : Seq (Vec Int _) → Option ⟨n: Int ∥ all: Seq (Vec Int 2)⟩ ← match xs\n  [] → None()\n  [x, ..rest] → if length(rest) = 1 then Some(⟨n: 1 ∥ all: map(k ↦ x, [1, 2])⟩) else f(rest)\nmain(xs) : Seq (Vec Int _) → Option ⟨n: Int ∥ all: Seq (Vec Int 2)⟩ ← f(xs)\n",
            &["[[[1,2],[3]]]", "[[[1],[1,2],[3]]]", "[[[1],[2]]]", "[[[1,2],[1],[2]]]", "[[]]"],
            3,
        ),
        (
            // `?` returns the error early, and the length is in the other case.
            "early-error",
            "g(x) : Vec Int _ → Result (Vec Int _) Int ← if length(x) = 9 then Err(1) else Ok(x)\nlast(xs) : Seq (Vec Int _) → Result (Vec Int 2) Int ← match xs\n  [x] → Ok(g(x)?)\n  [_, ..rest] → Ok(last(rest)? + [1, 1])\n  [] → Err(0)\nmain(xs) : Seq (Vec Int _) → Result (Vec Int 2) Int ← last(xs)\n",
            &["[[[1,2]]]", "[[[3],[1,2]]]", "[[[3],[1]]]", "[[[1,1,1,1,1,1,1,1,1]]]", "[[]]"],
            2,
        ),
        (
            // Each of the two returns another type to the other.
            "two-functions",
            "a(xs: Seq (Vec Int _), v: Vec Int 2) → Vec Int 2 ← match xs\n  [] → v\n  [x, ..rest] → if x[0] > 5 then x else b(rest, x).1
b(xs: Seq (Vec Int _), v: Vec Int 2) → (Int, Vec Int 2) ← match xs\n  [] → (0, v)\n  [x, ..rest] → if x[0] > 5 then (1, x) else (2, a(rest, v))
main(xs: Seq (Vec Int _), v: Vec Int _) → Int ← sum(a(xs, v))\n",
            &[
                "[[[1,2],[3,4],[5,6]],[7,8]]",
                "[[[1,2],[3],[6]],[7,8]]",
                "[[[1,2],[6]],[7,8]]",
                "[[[1]],[7,8]]",
                "[[],[7]]",
            ],
            1,
        ),
        (
            // The entry reports its own result, and a call inside the ascription.
            "entry",
            "main(xs) : Seq (Vec Int _) → Vec Int 2 ← match xs\n  [x] → x\n  [_, ..rest] → main(rest)\n  [] → [0, 0]\n",
            &["[[[1,2]]]", "[[[1]]]", "[[[9,9],[1]]]"],
            1,
        ),
        (
            "matrix-in-a-tree",
            "type Tree ← Leaf(Matrix F64 2 2) | Node(Seq Tree)
total(t: Tree, m: Matrix F64 _ _) → Matrix F64 2 2 ← match t\n  Leaf(a) → if a[0][0] > 5.0 then m else a\n  Node(ts) → fold((all, x) ↦ total(x, all), m, ts)
main(m: Matrix F64 _ _, x: F64) → Matrix F64 2 2 ← total(Node([Leaf([[x, 2.0], [3.0, 4.0]]), Node([])]), m)\n",
            &["[[[1,2],[3,4]],1]", "[[[1,2,3],[3,4,5]],1]", "[[[1,2,3],[3,4,5]],9]"],
            2,
        ),
        (
            // The type check has compared these.
            "small-numbers",
            "down(ts: Seq U8, k: U8) → U8 ← match ts\n  [] → k\n  [x, ..rest] → down(rest, x) + k\nmain(ts: Seq U8) → U8 ← down(ts, 1)\n",
            &["[[1,2]]", "[[200,100]]"],
            1,
        ),
    ]);
}

/// Values with a meaning of their own, and errors that `?` passes on.
#[test]
fn errors_times_and_keys() {
    matches(&[
        (
            "error-with-a-path",
            r#"type Problem ← Bad(Int) | At(String, Problem)
type Tree ← Leaf(Int) | Node(Map String Tree)
check(t: Tree) → Result Int Problem ← match t
  Leaf(n) → if n < 0 then Err(Bad(n)) else Ok(n)
  Node(m) → tryFold((all, e) ↦ Ok(all + mapErr(why ↦ At(e.0, why), check(e.1))?), 0, mapEntries(m))
main(a: Int, b: Int) → Result Int Problem ←
  check(Node(mapFromEntries([("x", Leaf(a)), ("y", Node(mapFromEntries([("z", Leaf(b))])))])))
"#,
            &["[1,2]", "[1,-2]", "[-1,-2]"],
            1,
        ),
        (
            "error-set",
            "type Bad ← Bad(Int) | More(Bad)\ntype Small ← Small(Int)\ntype All ← ErrorSet (Bad, Small)
a(ts: Seq Int) → Result Int Bad ← match ts\n  [] → Ok(1)\n  [x, ..rest] → if x < 0 then Err(More(Bad(x))) else Ok(x + a(rest)?)
b(ts: Seq Int) → Result Int All ← match ts\n  [] → Ok(0)\n  [x, ..rest] → if x > 9 then Err(Small(x)) else Ok(a(rest)? + b(rest)?)
main(ts: Seq Int) → Result Int All ← b(ts)\n",
            &["[[1,2,3]]", "[[1,2,-3]]", "[[1,2,30]]"],
            1,
        ),
        (
            "utf8-times-and-keys",
            r#"use std.bytes as bytes
use std.random as random
use std.time as time
join(ts: Seq (Seq Int)) → Result String Utf8Error ← match ts
  [] → Ok("")
  [x, ..rest] →
    a ← decodeUtf8(bytes.fromSeq(map(n ↦ toU8(n), x)))?
    b ← join(rest)?
    Ok(f"{a}{b}")
longest(ts: Seq Duration, d: Duration) → Duration ← match ts
  [] → d
  [x, ..rest] → longest(rest, if time.asNanoseconds(x) > time.asNanoseconds(d) then x else d)
draw(ts: Seq Int, key: RandomKey) → Int ← match ts
  [] → 0
  [x, ..rest] → random.uniformInt(random.derive(key, x), 0, 99) + draw(rest, random.derive(key, "next"))
main(ts: Seq (Seq Int), n: Int, key: RandomKey) → (Result String Utf8Error, Duration, Int) ←
  (join(ts), longest([time.seconds(n), time.seconds(2)], time.seconds(1)), draw([n, 2, 3], key))
"#,
            &[r#"[[[97],[195,169]],5,{"generator":"philox4x32-10/1","seed":5,"path":[]}]"#, r#"[[[97],[255]],1,{"generator":"philox4x32-10/1","seed":7,"path":[]}]"#],
            2,
        ),
    ]);
}

/// Without a signature, a helper is always expanded. This one is 255 calls.
fn large() -> String {
    let next = (1..8).map(|i| format!("p{i}(x) ← p{}(p{}(x))\n", i - 1, i - 1));
    next.fold("p0(x) ← if x > 0 then x else 1\n".into(), |all, line| {
        all + &line
    })
}

/// A sum of `count` calls, each with another first argument.
fn sum(call: &str, count: usize) -> String {
    let (name, rest) = call.split_once("(x").unwrap();
    let calls: Vec<_> = (0..count)
        .map(|i| format!("{name}(x + {i}{rest}"))
        .collect();
    format!("sum([{}])", calls.join(", "))
}

/// Programs that are too large with every call expanded, so that some functions
/// are compiled once (bn-19tya).
fn matches_large(cases: &[(&str, String, &[&str], usize)]) {
    let packaged = Packaged::new();
    let large = large();
    each(cases, |(name, source, inputs, succeed)| {
        let program = recursive(&packaged, name, &format!("{large}{source}"));
        let cases: Vec<_> = inputs.iter().map(|input| ("", *input)).collect();
        let runs = packaged.compare(&program, &cases);
        let succeeded = runs.iter().filter(|run| run.status.success()).count();
        assert_eq!(succeeded, *succeed, "{name}: {runs:?}");
    });
}

/// A failure names the call that an expanded one would: the innermost.
#[test]
fn functions_compiled_once_name_the_innermost_call() {
    let h =
        "q(x) ← quotient(12, x)\nh(x: Int, k: Int) → Int ← quotient(20, x + 1) + q(x) + p7(k)\n";
    let calls = sum("h(x, k)", 40);
    // Smaller bodies are never shared.
    let lines = (1..40).map(|i| format!("  w{i} ← quotient(w{} × 7, {i}) + k\n", i - 1));
    let lines: String = lines.collect();
    matches_large(&[
        (
            // `two` is expanded twice, and calls `h` twice.
            "expanded-twice",
            format!(
                "{h}two(x, k) ←\n  a ← h(x, k)\n  a + h(x - 1, k)\nmain(x: Int, k: Int) → Int ←\n  a ← two(x, 1)\n  b ← two(k, 2)\n  a + b + (if x > 1000 then {calls} else 0)\n"
            ),
            &["[5,6]", "[0,6]", "[1,6]", "[5,0]", "[5,1]"],
            1,
        ),
        (
            // Four equal bodies that are one function, and each call names its own.
            "equal-bodies",
            format!(
                "{h}two(xs, k) ←\n  w0 ← k\n{lines}  a ← w39 - w39 + fold((t, y) ↦ t + quotient(100, y) × k, 0, xs)\n  b ← sum(map(y ↦ quotient(y × 3, k) + 1, filter(y ↦ y > 1, xs)))\n  c ← length(toRunes(f\"{{a}}-{{b}}-{{k}}\"))\n  d ← fold((t, y) ↦ t + h(y, k), c, xs)\n  a + b + c + d + h(xs[0] - 1, k)\nmain(a: Seq Int, b: Seq Int) → Int ←\n  x ← two(map(y ↦ y + 0, a), 1)\n  k ← two(map(y ↦ y + 0, b), 2)\n  r ← two(map(y ↦ y + 0, a), 3)\n  s ← two(map(y ↦ y + 0, b), 4)\n  x + k + r + s + (if x > 100000 then {calls} else 0)\n"
            ),
            &[
                "[[2,3],[4,5]]",
                "[[1,3],[4,5]]",
                "[[2,3],[1,5]]",
                "[[2,0],[4,5]]",
                "[[2,3],[4,0]]",
                "[[3],[]]",
            ],
            1,
        ),
        (
            "three-levels",
            format!(
                "{h}b(x: Int, k: Int) → Int ←\n  u ← h(x, k)\n  u + h(x - 1, k) + (if k > 1000 then {calls} else 0)\nc(x: Int, k: Int) → Int ←\n  u ← b(x, k)\n  u + quotient(7, x - 5) + b(x - 2, k) + (if k > 1000 then {} else 0)\nmain(x: Int) → Int ←\n  u ← c(x, 1)\n  u + c(x + 3, 2) + (if x > 1000 then {} else 0)\n",
                sum("b(x, k)", 20),
                sum("c(x, 1)", 20)
            ),
            &["[9]", "[-3]", "[-2]", "[0]", "[1]", "[2]", "[3]", "[5]"],
            1,
        ),
        (
            "predicates",
            format!(
                "g(x: Int) → Int\n  spec\n    requires quotient(12, x) > 1\n  ← x + 1\nh(x: Int, k: Int) → Int\n  spec\n    requires quotient(12, k) > 0\n    ensures quotient(20, result) > 0\n  ← g(x) + p7(k) - k\nmain(x: Int, k: Int) → Int ←\n  u ← h(x, k)\n  u + h(x - 1, k) + (if x > 1000 then {calls} else 0)\n"
            ),
            &[
                "[3,2]", "[0,2]", "[1,2]", "[3,0]", "[12,2]", "[3,20]", "[-1,1]",
            ],
            1,
        ),
        (
            // Owners go in and come out, also as the state of a loop.
            "lists-and-lengths",
            format!(
                "h(x: Int, all: Seq Int, v: Vec Int _) → (Seq Int, Vec Int 2) ← (if p7(x) > 3 then [..all, x] else all, v)\nmain(x: Int, v: Vec Int _) → (Seq Int, Int) ←\n  all ← fold((all, x) ↦ h(x, all, v).0, [], [1, 9, x, 5])\n  n ← length(h(x, all, v).0)\n  (all, n + (if x > 1000 then {} else 0))\n",
                sum("length(h(x, [], v).0)", 40)
            ),
            &["[7,[1,2]]", "[2,[1,2]]", "[7,[1]]"],
            2,
        ),
    ]);
}

/// A recursive function decides with its outermost call, whatever it calls.
#[test]
fn functions_compiled_once_and_recursive_ones() {
    let h =
        "q(x) ← quotient(12, x)\nh(x: Int, k: Int) → Int ← quotient(20, x + 1) + q(x) + p7(k)\n";
    let deep = "deep(xs: Seq Int, x: Int) → Int ← match xs\n  [] → x\n  [y, ..rest] → quotient(y, x) + deep(rest, x - 1)\n";
    matches_large(&[
        (
            "recursive-calls-two-levels",
            format!(
                "{h}b(x: Int, k: Int) → Int ← h(x, k) + quotient(5, x - 1) + h(x - 2, k) + (if k > 1000 then {} else 0)\nf(ts: Seq Int, k: Int) → Int ← match ts\n  [] → quotient(3, k)\n  [x, ..rest] → b(x, k) + (if k > 1000 then {} else 0) + f(rest, k - 1)\ng(ts: Seq Int) → Int ←\n  u ← f(ts, 3)\n  u + f(ts, 2)\nmain(ts: Seq Int) → Int ← 2 + g(ts)\n",
                sum("h(x, k)", 9),
                sum("b(x, k)", 9)
            ),
            &[
                "[[3]]",
                "[[3,0]]",
                "[[1]]",
                "[[3,2]]",
                "[[3,4]]",
                "[[3,4,5]]",
                "[[]]",
                "[[3,-1]]",
            ],
            2,
        ),
        (
            "calls-a-recursive-one",
            format!(
                "{deep}h(x: Int, xs: Seq Int) → Int ← deep(xs, x) + p7(x)\nk(x: Int, xs: Seq Int) → Int ← h(x, xs) + h(x + 1, xs) + p7(x)\nmain(x: Int, xs: Seq Int) → Int ← k(x, xs) + (if x > 1000 then {} else 0)\n",
                sum("k(x, xs)", 40)
            ),
            &["[9,[1,2,3]]", "[1,[4,5]]", "[2,[4,5,6]]", "[0,[4]]"],
            1,
        ),
        (
            // The program and `f` have a body of `h` each.
            "both",
            format!(
                "{h}k(x: Int) → Int ← h(x, 1) + h(x - 1, 2)\nf(ts: Seq Int) → Int ← match ts\n  [] → 0\n  [x, ..rest] → k(x) + (if x > 1000 then {calls} else 0) + f(rest)\nmain(ts: Seq Int, x: Int) → Int ←\n  u ← f(ts)\n  u + k(x) + (if x > 1000 then {calls} else 0)\n",
                calls = sum("h(x, 1)", 20)
            ),
            &[
                "[[3,4],5]",
                "[[3,1],5]",
                "[[3,4],1]",
                "[[0],0]",
                "[[3,4],0]",
                "[[-1],5]",
                "[[3],-1]",
            ],
            1,
        ),
    ]);
}

/// A failure names its own line and the call from outside, not those between.
#[test]
fn failures_name_the_outermost_call() {
    let packaged = Packaged::new();
    let source = "inverse(ts: Seq Int) → Int
  spec
    requires length(ts) ≠ 1
  ← match ts
    [] → 0
    [x, ..rest] → part(x) + inverse(rest)
part(x: Int) → Int ← 1 + tenth(x)
tenth(x: Int) → Int ← quotient(10, x)
twice(ts: Seq Int) → Int ← inverse(ts) + inverse([5, 5, ..ts])
main(ts: Seq Int) → Int ← twice(ts)\n";
    let program = recursive(&packaged, "places", source);
    let inputs = [("", "[[0,1]]"), ("", "[[1,2]]")];
    let runs = packaged.compare(&program, &inputs);
    let expected = [(8, "division by zero"), (3, "precondition was false")];
    for (run, (line, message)) in runs.iter().zip(expected) {
        let failure = diagnostic(run);
        assert_eq!(failure["message"], message, "{failure}");
        assert_eq!(failure["declaration"]["line"], line, "{failure}");
        assert_eq!(failure["call"]["line"], 9, "{failure}");
    }
}

/// A failure inside a contract names the clause first and the callers after it,
/// also when the clause belongs to a call from inside.
#[test]
fn failures_in_clauses_name_the_clause_before_the_callers() {
    let packaged = Packaged::new();
    let source = "half(n: Int, k: Int) → Int ← quotient(n, k)
checked(n: Int, k: Int) → Int
  spec
    requires half(n, k) ≥ 0
    ensures half(result, k - 1) < 9
  ← n + k
f(ts: Seq Int, k: Int) → Int
  spec
    requires half(8, k) > 0
    ensures quotient(result, k - 3) < 50
  ← match ts
    [] → checked(k, k)
    [x, ..rest] → checked(x, k) + f(rest, k - x)
via(ts: Seq Int, k: Int) → Int ← f(ts, k)
main(ts: Seq Int, k: Int) → Int ← via(ts, k)\n";
    let program = recursive(&packaged, "clauses", source);
    // The line of the failure, and those of the clause and of the caller.
    let cases = [
        ("[[],0]", 1, &[9, 9, 15][..]),
        ("[[1,1],2]", 1, &[5, 5, 15]),
        ("[[1],4]", 10, &[10, 15]),
    ];
    let inputs = cases.map(|(input, ..)| ("", input));
    let runs = packaged.compare(&program, &inputs);
    for (run, (input, line, related)) in runs.iter().zip(cases) {
        let failure = diagnostic(run);
        let places = failure["related"].as_array().map_or(&[][..], |all| all);
        let places: Vec<_> = places
            .iter()
            .map(|at| at["line"].as_u64().unwrap())
            .collect();
        assert_eq!(failure["declaration"]["line"], line, "{input}: {failure}");
        assert_eq!(failure["call"]["line"], 14, "{input}: {failure}");
        assert_eq!(places, related, "{input}: {failure}");
    }
}

/// Run with a limit of `ulimit`, in KiB.
fn with_limit(limit: &str, program: &Path, input: &str) -> Output {
    let mut command = Command::new("sh");
    command
        .args(["-c", &format!("ulimit {limit} && exec \"$0\" --json -")])
        .arg(program);
    call(&mut command, input)
}

/// The depth is that of the interpreter, whatever the stack of the process or
/// of a task holds. Every list on the way would need 400 MB of numbers or 1 GB
/// of texts, so a function gives its own back before the inner call.
#[test]
fn the_limit_is_the_depth_and_not_a_stack() {
    let packaged = Packaged::new();
    let numbers = format!("use std.seq (range)\n{TOTAL}main(n: Int) → Int ← total(range(0, n))\n");
    let texts = r#"use std.seq (range)
up(ts: Seq String) → Seq String ← match ts
  [] → []
  [x, ..rest] → [f"{x}!", ..up(rest)]
main(n: Int) → Int ← length(up(map(i ↦ f"{i}", range(0, n))))
"#;
    let tasks = format!(
        "use std.seq (range)\nuse std.task as task\n{TOTAL}work(n, unit) ←
  a ← task.spawn(unit ↦ total(range(0, n)), [])
  _ ← task.yield()
  b ← task.spawn(unit ↦ total(range(0, 7)), [])
  (task.join(a), task.join(b))
main(n: Int) → (Option Int, Option Int) ← task.scope(work(n))\n"
    );
    // The depth counts the calls of both groups.
    let groups = "use std.seq (range)
f(ts: Seq Int) → Int ← match ts\n  [] → even(range(0, 5000))\n  [_, ..rest] → f(rest)
even(ts: Seq Int) → Int ← match ts\n  [] → 0\n  [_, ..rest] → 1 + odd(rest)
odd(ts: Seq Int) → Int ← match ts\n  [] → 1\n  [_, ..rest] → 1 + even(rest)
main(n: Int) → Int ← f(range(0, n - 5001))\n";
    let trees = "use std.math (max)\nuse std.seq (range)
type Tree ← Leaf(Int) | Node(Seq Tree)
depth(t: Tree) → Int ← match t
  Leaf(_) → 0
  Node(items) → 1 + fold((n, x) ↦ max(n, depth(x)), 0, items)
main(n: Int) → Int ← depth(fold((t, _) ↦ Node([t]), Leaf(1), range(0, n)))\n";
    each(
        &[
            ("trees", trees),
            ("groups", groups),
            ("numbers", numbers.as_str()),
            ("texts", texts),
            ("tasks", tasks.as_str()),
        ],
        |&(name, source)| {
            let program = recursive(&packaged, name, source);
            let runs = packaged.compare(&program, &[("", "9999"), ("", "10000"), ("", "10001")]);
            assert!(runs[0].status.success(), "{name}: {:?}", runs[0]);
            for run in &runs[1..] {
                let failure = diagnostic(run);
                let message = failure["message"].as_str().unwrap();
                assert!(message.contains("more than 10000 deep"), "{failure}");
                assert_eq!(failure["counts"]["observed"], 10_001, "{failure}");
            }
            for backend in backends() {
                let binary = packaged.dir.path().join(format!("{name}-{backend}"));
                let small = with_limit("-s 256", &binary, "9999");
                assert_eq!(text(&small.stdout), text(&runs[0].stdout), "{small:?}");
                let little = with_limit("-v 600000", &binary, "9999");
                assert_eq!(text(&little.stdout), text(&runs[0].stdout), "{little:?}");
                // Without room for the stack, nothing starts.
                let none = with_limit("-v 200000", &binary, "3");
                let failure = diagnostic(&none);
                assert_eq!(failure["class"], "resource_limit", "{failure}");
                let message = failure["message"].as_str().unwrap();
                assert!(
                    message.starts_with("no stack for deeper calls"),
                    "{failure}"
                );
            }
        },
    );
}

/// A task that comes back from the stack for recursion still has its own, with
/// its own check, and signals find both.
#[test]
fn effects_around_recursion() {
    let packaged = Packaged::new();
    let source = format!(
        "use std.io (printOrFail)\nuse std.task as task\n{TOTAL}part(ts, name, unit) ←
  printOrFail(f\"{{name}} {{total(ts)}}\")
  _ ← task.yield()
  printOrFail(f\"{{name}} {{total([1, ..ts])}}\")
work(ts, unit) ←
  _ ← task.spawn(part(ts, \"a\"), [\"io.stdout\"])
  _ ← task.spawn(part(ts, \"b\"), [\"io.stdout\"])
  total(ts)
main(ts: Seq Int) → Int ← task.scope(work(ts))\n"
    )
    // An I64 stops in `run` as well.
    .replace("Int", "I64");
    let mut program = recursive(&packaged, "effects", &source);
    program.effects = true;
    let runs = packaged.compare(
        &program,
        &[("", "[[1,2,3]]"), ("", "[[9223372036854775807,1]]")],
    );
    assert!(
        text(&runs[0].stdout).ends_with("b 7\na 7\n⟨result: 6⟩\n"),
        "{runs:?}"
    );
    assert!(!runs[1].status.success(), "{runs:?}");

    let source = "use std.io (printOrFail)
use std.task as task
paths(ts: Seq Int) → Int ← match ts
  [] → 1
  [_, ..rest] → paths(rest) + paths(rest)
hold(ts, x) ←
  printOrFail(\"held\")
  paths(ts)
main(ts: Seq Int) → Int ← task.bracket(1, hold(ts), (x, ended) ↦ printOrFail(\"released\"))\n";
    let mut program = recursive(&packaged, "signal", source);
    program.effects = true;
    for backend in backends() {
        let (built, binary) = packaged.build(&program, backend);
        assert!(built.status.success(), "{built:?}");
        let mut command = Command::new(&binary);
        command.args(["--stdout", "-"]);
        let mut child = start(&mut command);
        let mut input = child.stdin.take().unwrap();
        std::io::Write::write_all(&mut input, format!("[{:?}]", [0; 24]).as_bytes()).unwrap();
        drop(input);
        let mut held = [0; 5];
        child
            .stdout
            .as_mut()
            .unwrap()
            .read_exact(&mut held)
            .unwrap();
        assert_eq!(&held, b"held\n");
        unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
        let output = child.wait_with_output().unwrap();
        // Nothing in the recursion waits, so the program ends as in `tessera run`,
        // which looks at a request to stop only where it waits.
        assert_eq!(
            text(&output.stdout),
            "released\n⟨result: 16777216⟩\n",
            "{output:?}"
        );
        assert!(output.status.success(), "{output:?}");
    }
}

#[test]
fn the_rest_is_refused_by_name() {
    let packaged = Packaged::new();
    let large = large();
    for (name, source, why) in [
        (
            // `f` never calls itself, but it would have to go on counting.
            "stray",
            "k(ts: Seq Int) → Int ← match ts\n  [] → 0\n  [_, ..rest] → 1 + k(rest)\nf(ts: Seq Int) → Int ← match ts\n  [] → 1\n  [_, ..rest] → if true then k(rest) else f(rest)\nmain(ts: Seq Int) → Int ← f(ts)\n",
            "a recursive function that a constant condition keeps from calling itself",
        ),
        (
            // The callers compare the length, and `ensures` would come first.
            "ensures",
            "last(xs: Seq (Vec Int _)) → Result (Vec Int 2) Int\n  spec\n    ensures isOk(result)\n  ← match xs\n    [x] → Ok(x)\n    [_, ..rest] → last(rest)\n    [] → Err(0)\nmain(xs) : Seq (Vec Int _) → Bool ← isOk(last(xs))\n",
            "do not support 'ensures' in 'last' yet, which calls itself and declares a length in its result (bn-592ew)",
        ),
        (
            "contract",
            "len(ts: Seq Int) → Int ← match ts\n  [] → 0\n  [_, ..rest] → 1 + len(rest)\ng(ts: Seq Int) → Int\n  spec\n    requires len(ts) > 1\n  ← ts[1]\nmain(ts: Seq Int) → Int ← g(ts)\n",
            "cannot call a recursive function in a contract yet (bn-592ew)",
        ),
        (
            "once-in-a-contract",
            &format!(
                "{large}h(x: Int) → Bool ← p7(x) > 0\nk(x: Int) → Int\n  spec\n    requires h(x)\n  ← x\nmain(x: Int) → Int ← k(x) + length(filter(b ↦ b, {}))\n",
                sum("h(x)", 40).replace("sum", "")
            ),
            "in a contract yet that is compiled once because the program is too large",
        ),
        (
            // `deep` would start again at the depth 0.
            "recursion-behind-one",
            &format!(
                "{large}deep(xs: Seq Int) → Int ← match xs\n  [] → 0\n  [y, ..rest] → y + deep(rest)\nh(x: Int, xs: Seq Int) → Int ← deep(xs) + p7(x)\nf(xs: Seq Int) → Int ← match xs\n  [] → 0\n  [x, ..rest] → {} + f(rest)\nmain(xs: Seq Int) → Int ← f(xs)\n",
                sum("h(x, xs)", 20)
            ),
            "cannot call 'h' from a recursive function yet",
        ),
        (
            "origins",
            &format!(
                "use std.table as table\n{large}h(x: Int, xs: Seq Int) → Int ← table.withRows(xs, r ↦ sum(map(p ↦ p.0 × p.1, table.zipAligned(r, r)))) + p7(x)\nmain(x: Int, xs: Seq Int) → Int ← {}\n",
                sum("h(x, xs)", 40)
            ),
            "do not support std.origin or table.withRows in 'h'",
        ),
    ] {
        let program = recursive(&packaged, name, source);
        let (built, _) = packaged.build(&program, "cranelift");
        let failure = diagnostic(&built);
        assert_eq!(failure["class"], "unsupported_target", "{failure}");
        assert_eq!(failure["operation"], "recursive call", "{failure}");
        let message = failure["message"].as_str().unwrap();
        assert!(message.contains(why), "{failure}");
        assert!(failure["declaration"]["line"].is_u64(), "{failure}");
    }
}
