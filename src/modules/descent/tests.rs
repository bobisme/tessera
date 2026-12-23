use super::*;
use std::{fs, time::Instant};

/// The recursive groups of a module and why each is refused, if it is.
fn verdicts(source: &str) -> Vec<Verdict> {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("main.tes");
    fs::write(&file, source).unwrap();
    LAST.take();
    let error = Project::load(&file).unwrap_err();
    assert!(error.contains("recursive call cycle"), "{error}");
    LAST.take()
}

fn accepted(source: &str) {
    for verdict in verdicts(source) {
        assert_eq!(verdict.refused, None, "{verdict:?}\n{source}");
        assert!(verdict.calls > 0, "{verdict:?}\n{source}");
    }
}

fn refused(source: &str, why: &str) {
    let all = verdicts(source);
    assert!(
        all.iter()
            .any(|v| v.refused.as_ref().is_some_and(|r| r.contains(why))),
        "{all:?}\n{source}"
    );
}

/// The mark of bn-v1klh: the first four must be accepted.
#[test]
fn cases_from_the_readiness_batches() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("notes/investigations");
    for (name, file, expected) in [
        (
            "JxPath-4",
            "bn-vzas6/batch2/scratch/rec/jx4-recursive.tes",
            true,
        ),
        (
            "JxPath-8",
            "bn-vzas6/batch2/ports/JxPath-8/attempt.tes",
            true,
        ),
        (
            "JxPath-10",
            "bn-vzas6/batch2/ports/JxPath-10/attempt.tes",
            true,
        ),
        ("luigi-6", "bn-vzas6/ports/luigi-6/attempt.tes", true),
        ("Gson-1", "bn-v1klh/gson-1.tes", true),
        ("Gson-16", "bn-v1klh/gson-16.tes", false),
    ] {
        let source = fs::read_to_string(root.join(file)).unwrap();
        let started = Instant::now();
        LAST.take();
        Project::load(&root.join(file)).unwrap_err();
        let whole = started.elapsed();
        for v in LAST.take() {
            println!("{name}: {v:?} load {whole:?}");
            assert_eq!(v.refused.is_none(), expected, "{name}: {v:?}");
        }
        assert!(!verdicts(&source).is_empty());
    }
}

const TREE: &str = "use std.seq as seq
use std.collections as c

type Tree ← Leaf(Int) | Node(Seq Tree) | Named(Map String Tree)

";

fn tree(body: &str) -> String {
    format!("{TREE}{body}\n")
}

#[test]
fn smaller_parts_are_followed_through_library_functions() {
    for body in [
        "size(t: Tree) → Int ← match t\n  Leaf(_) → 1\n  Node(items) → fold((n, item) ↦ n + size(item), 1, items)\n  Named(table) → fold((n, (_, item)) ↦ n + size(item), 1, c.mapEntries(table))",
        "deep(t: Tree) → Bool ← match t\n  Leaf(n) → n > 3\n  Node(items) → seq.any(deep, seq.dropWhile(x ↦ x = Leaf(0), reverse(items)))\n  Named(table) → c.containsKey(\"a\", table) and deep(c.mapGet(\"a\", table))",
        "last(t: Tree) → Int ← match t\n  Node([.., item]) → last(item)\n  Leaf(n) → n\n  _ → 0",
        "count(ts: Seq Tree) → Int ← match ts\n  [] → 0\n  [_, ..rest] → 1 + count(rest)",
        "even(ts: Seq Int) → Bool ← match ts\n  [] → true\n  [_, ..rest] → odd(rest)\n\nodd(ts: Seq Int) → Bool ← match ts\n  [] → false\n  [_, ..rest] → even(rest)",
        "first(t: Tree) → Int ← match t\n  Node(items) →\n    found ← seq.first(items)\n    match found\n      Some(item) → first(item)\n      None → 0\n  _ → 1",
        // Two separate groups, one using the other.
        "size(t: Tree) → Int ← match t\n  Node(items) → fold((n, item) ↦ n + size(item), count(items), items)\n  _ → 1\n\ncount(ts: Seq Tree) → Int ← match ts\n  [] → 0\n  [_, ..rest] → 1 + count(rest)",
        // The first argument shrinks while the second grows.
        "flat(ts: Seq Tree, out: Seq Tree) → Seq Tree ← match ts\n  [] → out\n  [t, ..rest] → flat(rest, seq.append(out, [t, t]))",
        // Either the first shrinks, or it stays and the second shrinks.
        "both(a: Seq Int, b: Seq Int) → Int ← match (a, b)\n  ([], _) → 0\n  ([_, ..rest], []) → both(rest, [1, 2])\n  (_, [_, ..rest]) → both(a, rest)",
    ] {
        accepted(&tree(body));
    }
}

#[test]
fn calls_that_may_not_shrink_are_refused() {
    let again = "without a smaller argument";
    for (body, why) in [
        ("same(t: Tree) → Int ← same(t)", again),
        ("swap(a: Tree, b: Tree) → Int ← swap(b, a)", again),
        ("grow(t: Tree) → Int ← grow(Node([t]))", again),
        (
            "down(n: Int) → Int ← if n = 0 then 0 else down(n - 1)",
            again,
        ),
        // The rest may be the whole list.
        (
            "tail(ts: Seq Tree) → Int ← match ts\n  [..rest] → tail(rest)",
            again,
        ),
        (
            "cut(ts: Seq Tree) → Int ← cut(slice(0, length(ts), ts))",
            again,
        ),
        // Shrinks one and restores it from the other.
        (
            "turn(a: Seq Int, b: Seq Int) → Int ← match a\n  [_, ..rest] → turn(b, a)\n  _ → 0",
            again,
        ),
        (
            "ping(t: Tree) → Int ← pong(t)\n\npong(t: Tree) → Int ← match t\n  Leaf(_) → ping(t)\n  _ → 0",
            again,
        ),
        // One branch keeps the size.
        (
            "mix(t: Tree, u: Tree) → Int ← match t\n  Node([x, ..]) → mix(if x = u then x else t, u)\n  _ → 0",
            again,
        ),
        (
            "later(t: Tree) → Int ← fold((state, _) ↦ later(state), t, [1])",
            again,
        ),
        (
            "give(t: Tree, f: (Tree → Int)) → Int ← give(t, x ↦ give(x, f))",
            "give itself",
        ),
    ] {
        refused(&tree(body), why);
    }
}
