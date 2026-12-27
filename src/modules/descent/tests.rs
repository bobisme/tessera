use super::*;
use std::fs;

/// The recursive groups of a module and why each is refused, if it is.
fn verdicts(source: &str) -> Vec<Verdict> {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("main.tes");
    fs::write(&file, source).unwrap();
    LAST.take();
    let loaded = Project::load(&file);
    let verdicts = LAST.take();
    if verdicts.iter().any(|v| v.refused.is_some()) {
        let error = loaded.unwrap_err();
        assert!(error.contains("recursive call cycle"), "{error}");
    }
    verdicts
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

/// Patterns that the reader must take apart exactly.
#[test]
fn patterns_with_ranges_rests_and_records_are_read() {
    for body in [
        "f(ts: Seq Int, n: Int) → Int ← match (n, ts)\n  (-3..-1, [_, ..]) → 0\n  (0..9 | 20, [_, ..rest]) → f(rest, n)\n  _ → 1",
        "f(ts: Seq Int, n: Int) → Int ← match ⟨a: n ∥ b: ts⟩\n  ⟨a: 0..9 ∥ b: [_, _, ..rest]⟩ → f(rest, n)\n  _ → 1",
        "f(t: Tree) → Result Int String ← match t\n  Node([x, ..]) →\n    n ← f(x)?\n    Ok(n + 1)\n  _ → Ok(1)",
    ] {
        accepted(&tree(body));
    }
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
        let verdicts = verdicts(&source);
        assert!(!verdicts.is_empty(), "{name}");
        for v in verdicts {
            assert_eq!(v.refused.is_none(), expected, "{name}: {v:?}");
        }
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

// From an independent review of bn-v1klh. Every program in these tests can call
// itself forever, and the first version of the check accepted most of them.
fn must_refuse(source: &str) {
    let all = verdicts(source);
    assert!(
        all.iter().any(|v| v.refused.is_some()),
        "wrongly accepted\n{source}"
    );
}

#[test]
fn endless_rest_without_a_name() {
    // y is b, but is read as an item of a. loop([1], [1]) repeats itself.
    must_refuse(
        "loop(a: Seq Int, b: Seq Int) → Int ← match (a, b)\n  ([_, ..], y) → loop(y, b)\n  _ → 0\n",
    );
}

#[test]
fn control_rest_with_a_name() {
    must_refuse(
        "loop(a: Seq Int, b: Seq Int) → Int ← match (a, b)\n  ([_, .._rest], y) → loop(y, b)\n  _ → 0\n",
    );
}

#[test]
fn endless_range_in_a_tuple() {
    // x is t, but is read as the fourth item, s.
    must_refuse(&tree(
        "loop(n: Int, t: Tree) → Int ← match t\n  Node([s, ..]) →\n    match (n, t, 0, s)\n      (0..9, x, _, _) → loop(n, x)\n      _ → 0\n  _ → 0",
    ));
}

#[test]
fn endless_range_in_a_constructor() {
    // x is t, but is read as a payload that does not exist.
    must_refuse(&tree(
        "type Two ← Two(Int, Tree)\n\nloop(n: Int, t: Tree) → Int ← match t\n  Node([s, ..]) →\n    match Two(n, t)\n      Two(0..9, x) → loop(n, if n = 0 then s else x)\n      _ → 0\n  _ → 0",
    ));
}

#[test]
fn endless_early_return() {
    // helper(Err(t), s) returns Err(t), but only Ok(s) is read.
    must_refuse(&tree(
        "helper(r: Result Int Tree, s: Tree) → Result Tree Tree ←\n  n ← r?\n  Ok(if n = 0 then s else s)\n\nloop(t: Tree) → Int ← match t\n  Node([s, ..]) →\n    match helper(Err(t), s)\n      Ok(x) → loop(x)\n      Err(e) → loop(e)\n  _ → 0",
    ));
}

#[test]
fn endless_early_return_from_a_lambda() {
    must_refuse(&tree(
        "loop(t: Tree) → Int ← match t\n  Node([s, ..]) →\n    helper ← r ↦ Ok((n ↦ s)(r?))\n    match helper(Err(t))\n      Ok(x) → loop(x)\n      Err(e) → loop(e)\n  _ → 0",
    ));
}

#[test]
fn endless_contract_calls_itself() {
    must_refuse(&tree(
        "loop(t: Tree) → Bool\n  spec\n    requires loop(t)\n  ← t = t",
    ));
}

#[test]
fn endless_contract_calls_back() {
    must_refuse(&tree(
        "ok(t: Tree) → Bool ← loop(t) = 1\n\nloop(t: Tree) → Int\n  spec\n    requires ok(t)\n  ← 1",
    ));
}

#[test]
fn endless_implicit_input() {
    // `if again` calls again with the unnamed input of loop.
    must_refuse(&tree(
        "again(t: Tree) → Bool ← loop(t) = 1\n\nloop : Tree → Int ← if again then 1 else 0",
    ));
}

#[test]
fn size_change_agrees_with_full_closure() {
    let mut seed = 7u64;
    let mut next = |n: u64| {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (seed >> 33) % n
    };
    let (mut yes, mut no) = (0, 0);
    for _ in 0..20_000 {
        let mut calls = BTreeSet::new();
        for _ in 0..1 + next(4) {
            let mut arcs = BTreeMap::new();
            for a in 0..3 {
                for b in 0..3 {
                    match next(6) {
                        0 => drop(arcs.insert((a, b), true)),
                        1 => drop(arcs.insert((a, b), false)),
                        _ => {}
                    }
                }
            }
            calls.insert(Call {
                from: ["f", "g"][next(2) as usize].into(),
                to: ["f", "g"][next(2) as usize].into(),
                arcs,
            });
        }
        // Close under composition of every pair, then test each idempotent.
        let mut all = calls.clone();
        loop {
            let more: Vec<_> = all
                .iter()
                .flat_map(|a| {
                    all.iter().filter(|b| a.to == b.from).map(|b| {
                        let mut arcs = BTreeMap::new();
                        for x in 0..3 {
                            for z in 0..3 {
                                let paths: Vec<_> = (0..3)
                                    .filter_map(|y| {
                                        Some(*a.arcs.get(&(x, y))? | *b.arcs.get(&(y, z))?)
                                    })
                                    .collect();
                                if !paths.is_empty() {
                                    arcs.insert((x, z), paths.contains(&true));
                                }
                            }
                        }
                        Call {
                            from: a.from.clone(),
                            to: b.to.clone(),
                            arcs,
                        }
                    })
                })
                .collect();
            let before = all.len();
            all.extend(more);
            if all.len() == before {
                break;
            }
        }
        let expected = all.iter().filter(|c| c.from == c.to).all(|c| {
            compose(c, c).arcs != c.arcs || (0..3).any(|x| c.arcs.get(&(x, x)) == Some(&true))
        });
        match shrinks(&calls) {
            Ok(()) => {
                assert!(expected, "{calls:?}");
                yes += 1;
            }
            Err(why) if why.contains("too many") => {}
            Err(_) => {
                assert!(!expected, "{calls:?}");
                no += 1;
            }
        }
    }
    assert!(yes > 1000 && no > 1000, "{yes} accepted, {no} refused");
}

#[test]
fn a_user_function_named_like_a_built_in() {
    for name in ["reverse", "setItems", "concatSeq"] {
        must_refuse(&tree(&format!(
            "{name}(xs: Seq Tree) → Seq Tree ← seq.append(xs, xs)\n\nloop(ts: Seq Tree) → Int ← match ts\n  [_, ..rest] → loop({name}(rest))\n  _ → 0"
        )));
    }
}

#[test]
fn endless_implicit_input_to_match() {
    must_refuse(&tree(
        "again(t: Tree) → Option Int ← Some(loop(t))\n\nloop : Tree → Int ←\n  match again\n    Some(x) → x\n    None → 0",
    ));
}

#[test]
fn endless_through_a_captured_function_in_an_f_string() {
    must_refuse(&tree(
        "loop(t: Tree) → Int ←\n  g ← loop\n  loopDecreasing(1, n ↦ n, n ↦ Stop(length(f\"{g(t)}\")))",
    ));
    must_refuse(&tree(
        "loop(t: Tree) → String ←\n  g ← loop\n  h ← x ↦ f\"{g(x)}\"\n  loopDecreasing(1, n ↦ n, n ↦ Stop(h(t)))",
    ));
    // The size is called as well.
    must_refuse(&tree(
        "loop(t: Tree) → Int ← loopDecreasing(1, n ↦ loop(t), n ↦ Stop(n))",
    ));
}

/// A block's bindings end with its arm, so the other arm does not see them.
#[test]
fn a_block_in_an_if_arm_is_followed() {
    accepted(
        "f(ts: Seq Int, n: Int) → Int ← match ts\n  [] → n\n  [_, ..rest] →\n    if n > 3 then\n      m ← n - 1\n      f(rest, m)\n    else\n      m ← n + 1\n      f(rest, m)\n",
    );
    // A checked recursive call as the first line of a block.
    let checked = |part| {
        format!(
            "f(ts: Seq Int, n: Int) → Result Int String ← match ts\n  [] → Ok(n)\n  [_, ..rest] →\n    if n > 3 then Ok(0)\n    else\n      f({part}, n)?\n      Ok(n)\n"
        )
    };
    accepted(&checked("rest"));
    refused(&checked("ts"), "");
    refused(
        "f(ts: Seq Int, n: Int) → Int ← match ts\n  [] → n\n  [_, ..rest] →\n    if n > 3 then\n      m ← rest\n      f(m, n)\n    else\n      m ← ts\n      f(m, n)\n",
        "",
    );
}

/// In the value of a binding, the name is still the function.
#[test]
fn a_value_that_calls_the_function_of_its_name_is_followed() {
    let program = |part| {
        format!(
            "f(ts: Seq Int) → Int ← match ts\n  [] → 0\n  [_, ..rest] →\n    f ← sum([1,\n      f({part})])\n    f\n"
        )
    };
    accepted(&program("rest"));
    refused(&program("ts"), "without a smaller argument");
}

/// The names of a block that gives a value end with it.
#[test]
fn a_block_that_gives_a_value_is_followed() {
    let program = |part| {
        format!(
            "f(ts: Seq Int) → Int ← match ts\n  [] → 0\n  [_, ..rest] →\n    n ←\n      m ← {part}\n      f(m)\n    m ← ts\n    n + length(m)\n"
        )
    };
    accepted(&program("rest"));
    refused(&program("ts"), "");
    // After the block, `reverse` is the built-in again and gives all of `ts`.
    let reverse = |part| {
        format!(
            "f(ts: Seq Int) → Int ← match ts\n  [] → 0\n  [_, ..rest] →\n    n ←\n      reverse ← x ↦ rest\n      length(reverse(0))\n    n + f(reverse({part}))\n"
        )
    };
    accepted(&reverse("rest"));
    refused(&reverse("ts"), "without a smaller argument");
    // After the block, `f` is the function again.
    refused(
        "f(ts: Seq Int) → Int ←\n  n ←\n    f ← length(ts)\n    f + 1\n  n + f(ts)\n",
        "",
    );
}
