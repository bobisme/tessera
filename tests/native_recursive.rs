//! Types that contain themselves, in packaged native programs (bn-25fu4).
#![cfg(all(
    feature = "native-cranelift",
    target_os = "linux",
    target_env = "gnu",
    target_arch = "x86_64"
))]

#[path = "support/packaged.rs"]
mod packaged;

use packaged::{Packaged, call, each, text};
use std::process::Command;

/// `(name, source, inputs, runs that succeed)`
type Case = (&'static str, &'static str, &'static [&'static str], usize);

fn matches(cases: &[Case]) {
    let packaged = Packaged::new();
    each(cases, |&(name, source, inputs, succeed)| {
        let program = packaged.program(name, source);
        let cases: Vec<_> = inputs.iter().map(|input| ("", *input)).collect();
        let runs = packaged.compare(&program, &cases);
        let succeeded = runs.iter().filter(|run| run.status.success()).count();
        assert_eq!(succeeded, succeed, "{name}: {runs:?}");
    });
}

/// Each value of a type that contains itself has a block of its own.
#[test]
fn values_are_built_matched_and_printed() {
    matches(&[
        (
            "built-and-matched",
            "use std.seq as seq
pub type Tree ← Leaf | Node(Tree, Int, Tree)
value(t) : Tree → Int ←
  match t
    Leaf() → 0
    Node(Node(_, a, _), v, Leaf()) → 100 × a + v
    Node(_, v, Node(l, _, Node(_, w, _))) if w > v → w
    Node(_, v, _) → v
main(n) : Int → (Int, Int, Int, Int, Tree) ←
  one ← Node(Leaf(), n, Leaf())
  two ← Node(one, 2, Leaf())
  three ← Node(Leaf(), 1, Node(one, 5, Node(Leaf(), n, one)))
  (value(Leaf()), value(one), value(two), value(three), three)
",
            &["3", "0", "-4"],
            3,
        ),
        (
            "other-payloads",
            r#"use std.seq as seq
pub type J ← Null | Text(String) | Pair(J, J) | Many(Seq Int, Map String Int, J) | Maybe(Option J) | Both(⟨a: J ∥ b: (Int, J)⟩) | Data(Bytes) | Num(F64)
use std.collections as c
main(s, n) : String × Int → (J, J, J, Int) ←
  many ← Many(seq.range(0, n), frequencies([s, s, "x"]), Text(s))
  both ← Both(⟨a: many ∥ b: (n, Maybe(Some(Pair(many, Null()))))⟩)
  size ← match both
    Both(r) → match r.a
      Many(xs, m, Text(t)) → length(xs) + length(m) + length(t)
      _ → 0
    _ → -1
  (many, both, Pair(Maybe(None()), Num(0.5)), size)
"#,
            &[r#"["é", 3]"#, r#"["", 0]"#],
            2,
        ),
        (
            "option-chain",
            "pub type N ← N(⟨left: Option N ∥ val: Int ∥ right: Option N⟩)
leaf(v) : Int → N ← N(⟨left: None() ∥ val: v ∥ right: None()⟩)
main(n) : Int → (Option N, Int) ←
  root ← Some(N(⟨left: Some(leaf(1)) ∥ val: n ∥ right: None()⟩))
  below ← match root
    Some(N(r)) → match r.left
      Some(N(l)) → l.val
      None() → -1
    None() → -2
  (root, below)
",
            &["3"],
            1,
        ),
        (
            "mutual",
            "pub type A ← A0 | A1(B)
pub type B ← B0(String) | B1(A)
main(s) : String → (A, B, Int) ←
  a ← A1(B1(A1(B0(s))))
  (a, B1(a), size(a))
size(a) : A → Int ←
  match a
    A1(B1(A1(B0(t)))) → length(t)
    _ → 0
",
            &[r#"["abc"]"#, r#"[""]"#],
            2,
        ),
        (
            "beside-a-seq",
            "pub type J ← Null | Arr(Seq J) | Wrap(J)
count(j) : J → Int ←
  match j
    Null() → 0
    Arr(xs) → length(xs)
    Wrap(Arr(xs)) → 10 + length(xs)
    Wrap(_) → 1
main(n) : Int → (J, Int, Int) ←
  j ← Arr([Null(), Wrap(Arr([Null(), Null()])), Arr([])])
  (j, count(j), count(Wrap(j)))
",
            &["3"],
            1,
        ),
        (
            "below-a-seq-only",
            "pub type J ← Null | Arr(Seq J)
main(n) : Int → J ← Arr([Null(), Arr([Arr([])])])
",
            &["3"],
            1,
        ),
        (
            "hidden",
            "use std.seq as seq
pub type Tree ← Leaf | Node(Tree, Int, Tree)
pub opaque type Box ← Box(Tree)
main(n) : Int → Box ← Box(Node(Leaf(), n, Leaf()))
",
            &["3"],
            1,
        ),
        (
            "in-a-text",
            r#"use std.seq as seq
pub type Tree ← Leaf | Node(Tree, Int, Tree)
main(n) : Int → (String, String) ← (f"{Node(Leaf(), n, Leaf())}", f"<{Leaf()}>")
"#,
            &["3"],
            1,
        ),
        (
            "entry-error",
            "pub type E ← Bad(Int) | In(E)
main(n) : Int → Result Int E ← if n > 2 then Ok(n) else Err(In(Bad(n)))
",
            &["3", "1"],
            1,
        ),
    ]);
}

/// A constructor makes a new value, and every older one stays as it was.
#[test]
fn copies_share_and_never_change() {
    matches(&[
        (
            "old-versions-stay",
            "use std.seq as seq
pub type List ← End | Cons(Int, List)
main(n) : Int → (List, List, List) ←
  one ← Cons(n, End())
  two ← Cons(n + 1, one)
  three ← Cons(n + 2, one)
  (one, two, three)
",
            &["3"],
            1,
        ),
        (
            "shared-child",
            "use std.seq as seq
pub type Tree ← Leaf | Node(Tree, Int, Tree)
grow(t, i) : Tree × Int → Tree ← Node(t, i, t)
main(n) : Int → Tree ← grow(grow(grow(Leaf(), n), n + 1), n + 2)
",
            &["1"],
            1,
        ),
        (
            "collections-of-boxes",
            r#"use std.math (remainder)
use std.collections as c
use std.seq as seq
pub type Tree ← Leaf | Node(Tree, Int, Tree)
make(i) : Int → Tree ← if remainder(i, 2) = 0 then Leaf() else Node(Leaf(), i, Leaf())
holds(t) : Tree → Bool ←
  match t
    Leaf() → false
    _ → true
main(n) : Int → (Seq Tree, Seq Tree, Map String Tree, Seq (Int, Seq Tree), Tree) ←
  all ← map(make, seq.range(0, n))
  named ← c.mapFromEntries([("a", Leaf()), ("b", make(n))])
  kept ← filter(holds, all)
  (all, reverse(kept), named, [(1, all), (2, kept)], all[1])
"#,
            &["4", "1"],
            1,
        ),
        (
            "joined-paths",
            r#"use std.seq as seq
pub type Tree ← Leaf | Node(Tree, Int, Tree)
main(n) : Int → (Tree, Option Tree, Result Tree String) ←
  one ← Node(Leaf(), n, Leaf())
  a ← if n > 2 then one else Leaf()
  b ← if n > 1 then Some(Node(a, 1, a)) else None()
  c ← if n > 3 then Err("large") else Ok(getOr(b, one))
  (a, b, c)
"#,
            &["1", "2", "3", "4"],
            4,
        ),
        (
            "fold-of-a-list",
            "use std.seq as seq
pub type List ← End | Cons(Int, List)
main(n) : Int → (Int, Int) ←
  all ← fold((a, i) ↦ Cons(i, a), End(), seq.range(0, n))
  end ← fold((p, _) ↦ step(p), (all, 0), seq.range(0, n))
  (first(all), end.1)
first(a) : List → Int ←
  match a
    End() → -1
    Cons(v, _) → v
step(p) : (List, Int) → (List, Int) ←
  match p.0
    End() → p
    Cons(v, rest) → (rest, p.1 + v)
",
            &["0", "300"],
            2,
        ),
        (
            "failures",
            "use std.seq as seq
pub type Tree ← Leaf | Node(Tree, Int, Tree)
main(n) : Int → Tree ← Node(Node(Leaf(), n, Leaf()), quotient(10, n), Node(Leaf(), n, Leaf()))
",
            &["3", "0"],
            1,
        ),
        (
            "precondition",
            "use std.seq as seq
pub type Tree ← Leaf | Node(Tree, Int, Tree)
make(n) : Int → Tree ← Node(Leaf(), n, Leaf())
pub main(n) : Int → Tree
  spec
    requires n > 0
  ← make(n)
",
            &["3", "0"],
            1,
        ),
    ]);
}

/// A variant cannot come from JSON, but an Option or a Seq around it can be
/// empty.
#[test]
fn an_argument_holds_no_recursive_value() {
    matches(&[
        (
            "argument",
            "use std.seq as seq
pub type Tree ← Leaf | Node(Tree, Int, Tree)
value(t) : Tree → Int ←
  match t
    Leaf() → 0
    Node(_, v, _) → v
main(t) : Tree → Int ← value(t)
",
            &[r#"["Leaf"]"#, "[1]", "[null]"],
            0,
        ),
        (
            "optional-argument",
            "use std.seq as seq
pub type Tree ← Leaf | Node(Tree, Int, Tree)
main(n, t) : Int × Option Tree → (Int, Option Tree) ← (n, t)
",
            &["[1, null]", r#"[1, "Leaf"]"#, r#"["x", null]"#],
            1,
        ),
        (
            "argument-in-a-seq",
            "use std.seq as seq
pub type Tree ← Leaf | Node(Tree, Int, Tree)
main(n, t) : Int × Seq Tree → Int ← n + length(t)
",
            &["[1, []]", r#"[1, ["Leaf"]]"#, r#"["x", []]"#],
            1,
        ),
    ]);
}

/// Testing a tag reads the owner of the box, and a bound field is a view of it.
#[test]
fn opening_a_box_reads_it() {
    matches(&[
        (
            "guard-takes",
            "use std.seq as seq
use std.collections as c
pub type T ← Leaf | Node(T, Int, T)
top(t) : T → Int ←
  match t
    Leaf() → 0
    Node(_, v, _) → v
two(n) : Int → T ← Node(Node(Leaf(), n, Leaf()), n + 1, Leaf())
main(n) : Int → Int ←
  t ← two(n)
  match t
    Node(_, _, _) if length([t, t]) = n → 1
    Leaf() → 2
    Node(Leaf(), _, _) → 3
    Node(Node(_, v, _), _, _) → v
",
            &["0", "3", "12"],
            3,
        ),
        (
            "tag-only",
            "use std.seq as seq
use std.collections as c
pub type T ← Leaf | Node(T, Int, T)
top(t) : T → Int ←
  match t
    Leaf() → 0
    Node(_, v, _) → v
two(n) : Int → T ← Node(Node(Leaf(), n, Leaf()), n + 1, Leaf())
main(n) : Int → Int ←
  t ← if n > 1 then two(n) else Leaf()
  match t
    Leaf() → 1
    _ → 2
",
            &["0", "3", "12"],
            3,
        ),
        (
            "inner-tag",
            r#"use std.seq as seq
use std.collections as c
pub type T ← Leaf | Node(T, Int, T)
top(t) : T → Int ←
  match t
    Leaf() → 0
    Node(_, v, _) → v
two(n) : Int → T ← Node(Node(Leaf(), n, Leaf()), n + 1, Leaf())
main(n) : Int → (Int, Int, Int) ←
  r ← ⟨a: Some(two(n)) ∥ b: [n]⟩
  e : Result T String ← if n > 2 then Ok(two(n)) else Err("no")
  x ← match r
    ⟨a: Some(Leaf()) ∥ b: b⟩ → 1
    ⟨a: Some(Node(Node(_, _, _), _, _)) ∥ b: b⟩ → length(b)
    _ → 3
  y ← match e
    Ok(Node(Leaf(), _, _)) → 1
    Ok(Node(_, v, Leaf())) → v
    Ok(_) → 3
    Err(s) → length(s)
  z ← match (two(n), Leaf())
    (Leaf(), _) → 1
    (_, Node(_, _, _)) → 2
    (Node(Node(_, v, _), _, _), Leaf()) → 10 + v
    _ → 4
  (x, y, z)
"#,
            &["0", "3", "12"],
            3,
        ),
        (
            "child-outlives",
            "use std.seq as seq
use std.collections as c
pub type T ← Leaf | Node(T, Int, T)
top(t) : T → Int ←
  match t
    Leaf() → 0
    Node(_, v, _) → v
two(n) : Int → T ← Node(Node(Leaf(), n, Leaf()), n + 1, Leaf())
child(n) : Int → T ←
  match two(n)
    Node(l, _, _) → l
    Leaf() → Leaf()
main(n) : Int → (T, Seq T, Option T) ←
  a ← child(n)
  b ← map(i ↦ child(i), seq.range(0, n))
  (a, b, if n > 1 then Some(child(n + 5)) else None())
",
            &["0", "3", "12"],
            3,
        ),
        (
            "fails-late",
            "use std.seq as seq
use std.collections as c
pub type T ← Leaf | Node(T, Int, T)
top(t) : T → Int ←
  match t
    Leaf() → 0
    Node(_, v, _) → v
two(n) : Int → T ← Node(Node(Leaf(), n, Leaf()), n + 1, Leaf())
main(n) : Int → T ←
  match two(n)
    Node(l, v, r) → Node(l, quotient(10, v - 4), r)
    Leaf() → Leaf()
",
            &["0", "3", "12"],
            2,
        ),
        (
            "propagate",
            r#"use std.seq as seq
use std.collections as c
pub type T ← Leaf | Node(T, Int, T)
top(t) : T → Int ←
  match t
    Leaf() → 0
    Node(_, v, _) → v
two(n) : Int → T ← Node(Node(Leaf(), n, Leaf()), n + 1, Leaf())
half(t) : T → Result T String ←
  match t
    Node(l, v, _) if v > 3 → Ok(l)
    _ → Err(f"no {t}")
main(n) : Int → Result (T, Int) String ←
  a ← half(two(n))?
  b ← half(Node(a, n, a))?
  Ok((b, top(b)))
"#,
            &["0", "4", "12"],
            2,
        ),
        (
            "guarded-patterns",
            r#"pub type W ← W(String, Int, W) | E
f(w) : W → Int ←
  match w
    W("aé", _, _) → 1
    W(_, 1..3, W("b", _, _)) → 2
    W("c" | "d", _, _) → 3
    W(s, n, W(t, _, E())) if s = t → 4 + n
    W(_, n, _) → 100 + n
    E() → 5
main(s, n) : String × Int → (Int, Int, Int) ← (f(W(s, n, W("b", 1, E()))), f(W("x", n, W(s, 7, E()))), f(E()))
"#,
            &[
                r#"["aé",2]"#,
                r#"["b",2]"#,
                r#"["d",9]"#,
                r#"["b",9]"#,
                r#"["",0]"#,
            ],
            5,
        ),
    ]);
}

/// Every analysis of loops, tables and calls sees the boxes that a step opens.
#[test]
fn boxes_in_loops_maps_and_shared_code() {
    matches(&[
("shared-body", "use std.seq as seq
use std.collections as c
pub type T ← Leaf | Node(T, Int, T)
top(t) : T → Int ←
  match t
    Leaf() → 0
    Node(_, v, _) → v
two(n) : Int → T ← Node(Node(Leaf(), n, Leaf()), n + 1, Leaf())
kind(t, n) : T × Int → Int ←
  match t
    Leaf() → n + 1
    Node(Leaf(), v, _) if v > n → v × 2 + n
    Node(Node(_, a, _), b, _) if a > n → a × 3 + b + n
    Node(_, v, r) → v + top(r) × 7 + n × 5
main(n) : Int → (Int, Int, Int, Int, Int, Int) ←
  a ← two(n)
  b ← Node(a, 3, a)
  (kind(a, 1), kind(b, 2), kind(Leaf(), n), kind(Node(b, n, b), 4), kind(a, n), kind(b, n + 1))
", &["0", "3", "12"], 3),
("loop-state", "use std.seq as seq
use std.collections as c
pub type T ← Leaf | Node(T, Int, T)
top(t) : T → Int ←
  match t
    Leaf() → 0
    Node(_, v, _) → v
two(n) : Int → T ← Node(Node(Leaf(), n, Leaf()), n + 1, Leaf())
step(t, i) : T × Int → T ←
  match t
    Leaf() → Node(Leaf(), i, Leaf())
    Node(l, v, _) if v > 6 → l
    Node(_, v, _) if v = 3 → t
    Node(l, v, r) → Node(Node(l, v, r), i, r)
main(n) : Int → (T, Int) ←
  t ← fold((s, i) ↦ step(s, i), Leaf(), seq.range(0, n))
  (t, top(t))
", &["0", "3", "12"], 3),
("moves-beside-a-box", r#"use std.seq as seq
use std.collections as c
pub type T ← Leaf | Node(T, Int, T)
top(t) : T → Int ←
  match t
    Leaf() → 0
    Node(_, v, _) → v
two(n) : Int → T ← Node(Node(Leaf(), n, Leaf()), n + 1, Leaf())
add(m, i) : Map String (Seq Int, T) × Int → Map String (Seq Int, T) ←
  e ← getOr(c.mapLookup("k", m), ([0], two(i)))
  c.mapInsert("k", ([..e.0, i], Node(e.1, i, Leaf())), m)
main(n) : Int → Map String (Seq Int, T) ←
  fold((m, i) ↦ add(m, i), c.mapFromEntries([("z", ([1], two(1)))]), seq.range(0, n))
"#, &["0", "3", "12"], 3),
("map-of-boxes", "use std.seq as seq
use std.collections as c
pub type T ← Leaf | Node(T, Int, T)
top(t) : T → Int ←
  match t
    Leaf() → 0
    Node(_, v, _) → v
two(n) : Int → T ← Node(Node(Leaf(), n, Leaf()), n + 1, Leaf())
main(n) : Int → (Map Int T, Int) ←
  m ← fold((m, i) ↦ c.mapInsert(i - quotient(i, 3) × 3, Node(getOr(c.mapLookup(i - quotient(i, 3) × 3, m), Leaf()), i, Leaf()), m), c.mapFromEntries([(0, two(4))]), seq.range(0, n))
  (m, sum(map(p ↦ top(p.1), c.mapEntries(m))))
", &["0", "3", "12"], 3),
("loops-beside", "use std.seq as seq
use std.collections as c
pub type T ← Leaf | Node(T, Int, T)
top(t) : T → Int ←
  match t
    Leaf() → 0
    Node(_, v, _) → v
two(n) : Int → T ← Node(Node(Leaf(), n, Leaf()), n + 1, Leaf())
main(n) : Int → (Int, Int, Int) ←
  ts ← map(i ↦ two(i), seq.range(0, n))
  a ← sum(map(t ↦ top(t), ts))
  b ← sum(map(t ↦ top(t) × 2, ts))
  (a, b, length(filter(t ↦ top(t) > 2, ts)))
", &["0", "3", "12"], 3),
    ]);
}

/// Between a value and its last use, where only a tag is tested, nothing may
/// take its owner.
#[test]
fn an_owner_stays_until_its_last_tag_is_tested() {
    matches(&[
        (
            "stored-before-its-tag-is-tested",
            "use std.seq as seq
use std.collections as c
pub type T ← Leaf | Node(T, Int, T)
two(n) : Int → T ← if n > 1 then Node(Node(Leaf(), n, Leaf()), n + 1, Leaf()) else Leaf()
main(n) : Int → (Seq T, Int) ←
  t ← two(n)
  xs ← [t]
  size ← match t
    Leaf() → 1
    _ → 2
  (xs, size)
",
            &["0", "2", "5"],
            3,
        ),
        (
            "in-a-box-before-its-tag-is-tested",
            "use std.seq as seq
use std.collections as c
pub type T ← Leaf | Node(T, Int, T)
two(n) : Int → T ← if n > 1 then Node(Node(Leaf(), n, Leaf()), n + 1, Leaf()) else Leaf()
main(n) : Int → (T, Int) ←
  t ← two(n)
  u ← Node(t, n, Leaf())
  size ← match t
    Node(Node(_, _, _), _, _) → 1
    _ → 2
  (u, size)
",
            &["0", "2", "5"],
            3,
        ),
        (
            "one-field-of-a-record-is-tested",
            "use std.seq as seq
use std.collections as c
pub type T ← Leaf | Node(T, Int, T)
two(n) : Int → T ← if n > 1 then Node(Node(Leaf(), n, Leaf()), n + 1, Leaf()) else Leaf()
main(n) : Int → (T, Int) ←
  t ← two(n)
  r ← ⟨a: t ∥ b: Some(two(n + 1))⟩
  u ← Node(t, n, Leaf())
  size ← match r
    ⟨a: Leaf() ∥ b: _⟩ → 1
    ⟨a: _ ∥ b: Some(Leaf())⟩ → 2
    _ → 3
  (u, size)
",
            &["0", "2", "5"],
            3,
        ),
        (
            "an-owner-grows-in-place-before-the-test",
            "use std.seq as seq
use std.collections as c
pub type T ← Leaf | Node(T, Int, T)
two(n) : Int → T ← if n > 1 then Node(Node(Leaf(), n, Leaf()), n + 1, Leaf()) else Leaf()
main(n) : Int → (Seq T, Int) ←
  xs ← map(i ↦ two(i), seq.range(0, n))
  t ← getOr(seq.get(n - 1, xs), Leaf())
  ys ← [..xs, Leaf()]
  size ← match t
    Leaf() → 1
    Node(Leaf(), _, _) → 2
    _ → 3
  (ys, size)
",
            &["0", "2", "5"],
            3,
        ),
        (
            "a-loop-state-is-tested-after-it-is-stored",
            "use std.seq as seq
use std.collections as c
pub type T ← Leaf | Node(T, Int, T)
two(n) : Int → T ← if n > 1 then Node(Node(Leaf(), n, Leaf()), n + 1, Leaf()) else Leaf()
step(s, i) : (T, Seq T, Int) × Int → (T, Seq T, Int) ←
  t ← s.0
  xs ← [..s.1, t]
  k ← match t
    Leaf() → 1
    _ → 10
  (Node(Leaf(), i, Leaf()), xs, s.2 + k)
main(n) : Int → (T, Seq T, Int) ← fold((s, i) ↦ step(s, i), (two(n), [], 0), seq.range(0, n))
",
            &["0", "2", "5"],
            3,
        ),
        (
            "a-record-is-made-after-the-store",
            "use std.seq as seq
use std.collections as c
pub type T ← Leaf | Node(T, Int, T)
two(n) : Int → T ← if n > 1 then Node(Node(Leaf(), n, Leaf()), n + 1, Leaf()) else Leaf()
main(n) : Int → (T, Int) ←
  t ← two(n)
  u ← Node(t, n, Leaf())
  r ← ⟨a: t ∥ b: n⟩
  size ← match r
    ⟨a: Leaf() ∥ b: _⟩ → 1
    _ → 2
  (u, size)
",
            &["0", "2", "5"],
            3,
        ),
        (
            "a-table-goes-through-a-box",
            "use std.seq as seq
use std.collections as c
pub type D ← D(Map Int (Seq Int)) | In(D)
start(n) : Int → Map Int (Seq Int) ← c.mapFromEntries([(0, seq.range(0, n)), (1, [n])])
main(n) : Int → (Map Int (Seq Int), D) ←
  m ← start(n)
  items ← c.mapGet(0, m)
  d ← D(m)
  more ← match d
    D(x) → c.mapInsert(0, [..items, n], x)
    In(_) → start(1)
  (more, d)
",
            &["0", "2", "5"],
            3,
        ),
        (
            "a-chosen-box-is-only-opened",
            "use std.seq as seq
use std.collections as c
pub type T ← Leaf | Node(T, Int, T)
two(n) : Int → T ← if n > 1 then Node(Node(Leaf(), n, Leaf()), n + 1, Leaf()) else Leaf()
main(n) : Int → (Int, T, T) ←
  a ← two(n)
  b ← two(n + 1)
  x ← if n > 1 then a else b
  y ← Node(x, 5, x)
  k ← match y
    Node(Node(_, v, _), w, _) → v + w
    _ → 0
  (k, a, b)
",
            &["0", "2", "5"],
            3,
        ),
        (
            "through-each-type",
            r#"pub type R ← R(Result R String)
pub type O ← O(Option O)
pub type P ← P((Int, Q))
pub type Q ← Q0 | Q(⟨p: P⟩)
depth(r) : R → Int ←
  match r
    R(Ok(R(Err(s)))) → length(s)
    R(Ok(_)) → 1
    R(Err(_)) → 0
main(n) : Int → (R, O, P, Int) ←
  r ← R(if n > 1 then Ok(R(Err("abc"))) else Err("d"))
  (r, O(Some(O(None()))), P((n, Q(⟨p: P((1, Q0()))⟩))), depth(r))
"#,
            &["0", "2", "5"],
            3,
        ),
        (
            "a-branch-returns-it-before-its-tag-is-tested",
            "use std.seq as seq
use std.collections as c
pub type T ← Leaf | Node(T, Int, T)
two(n) : Int → T ← if n > 1 then Node(Node(Leaf(), n, Leaf()), n + 1, Leaf()) else Leaf()
main(n) : Int → (T, Int) ←
  t ← two(n)
  u ← if n > 2 then t else Leaf()
  size ← match t
    Leaf() → 1
    _ → 2
  (u, size)
",
            &["0", "2", "5"],
            3,
        ),
        (
            "a-branch-returns-it-before-a-record-is-tested",
            "use std.seq as seq
use std.collections as c
pub type T ← Leaf | Node(T, Int, T)
two(n) : Int → T ← if n > 1 then Node(Node(Leaf(), n, Leaf()), n + 1, Leaf()) else Leaf()
main(n) : Int → (T, Int) ←
  t ← two(n)
  u ← if n > 2 then t else Leaf()
  r ← ⟨a: t ∥ b: n⟩
  size ← match r
    ⟨a: Leaf() ∥ b: _⟩ → 1
    _ → 2
  (u, size)
",
            &["0", "2", "5"],
            3,
        ),
        (
            "a-record-in-a-branch-before-its-box-is-tested",
            "use std.seq as seq
use std.collections as c
pub type T ← Leaf | Node(T, Int, T)
two(n) : Int → T ← if n > 1 then Node(Node(Leaf(), n, Leaf()), n + 1, Leaf()) else Leaf()
main(n) : Int → (⟨a: T ∥ b: Int⟩, Int) ←
  r ← ⟨a: two(n) ∥ b: n⟩
  u ← if n > 2 then r else ⟨a: Leaf() ∥ b: 7⟩
  size ← match r
    ⟨a: Leaf() ∥ b: _⟩ → 1
    _ → 2
  (u, size)
",
            &["0", "2", "5"],
            3,
        ),
        (
            "a-guard-returns-it-before-the-next-arm",
            "use std.seq as seq
use std.collections as c
pub type T ← Leaf | Node(T, Int, T)
two(n) : Int → T ← if n > 1 then Node(Node(Leaf(), n, Leaf()), n + 1, Leaf()) else Leaf()
top(t) : T → Int ←
  match t
    Leaf() → 0
    Node(_, v, _) → v
main(n) : Int → (T, Int) ←
  t ← two(n)
  match t
    _ if top(if n > 2 then t else Leaf()) > 100 → (Leaf(), 1)
    Leaf() → (Leaf(), 2)
    Node(l, v, _) → (l, v)
",
            &["0", "2", "5"],
            3,
        ),
        (
            "an-arm-returns-it-before-its-field-is-read",
            "use std.seq as seq
use std.collections as c
pub type T ← Leaf | Node(T, Int, T)
two(n) : Int → T ← if n > 1 then Node(Node(Leaf(), n, Leaf()), n + 1, Leaf()) else Leaf()
main(n) : Int → (T, T, Int) ←
  t ← two(n)
  match t
    Leaf() → (t, t, 0)
    Node(l, v, _) →
      u ← if v > 3 then t else Leaf()
      (u, l, v)
",
            &["0", "2", "5"],
            3,
        ),
        (
            "a-child-is-returned-before-its-parent-is-tested",
            "use std.seq as seq
use std.collections as c
pub type T ← Leaf | Node(T, Int, T)
two(n) : Int → T ← if n > 1 then Node(Node(Leaf(), n, Leaf()), n + 1, Leaf()) else Leaf()
left(t) : T → T ←
  match t
    Node(l, _, _) → l
    Leaf() → t
main(n) : Int → (T, Int) ←
  t ← two(n)
  l ← left(t)
  u ← if n > 2 then l else t
  size ← match l
    Leaf() → 1
    _ → 2
  (u, size)
",
            &["0", "2", "5"],
            3,
        ),
        (
            "a-loop-returns-it-before-its-tag-is-tested",
            "use std.seq as seq
use std.collections as c
pub type T ← Leaf | Node(T, Int, T)
two(n) : Int → T ← if n > 1 then Node(Node(Leaf(), n, Leaf()), n + 1, Leaf()) else Leaf()
step(s, i) : (T, Int) × Int → (T, Int) ←
  t ← Node(s.0, i, Leaf())
  u ← if i > 2 then t else s.0
  k ← match s.0
    Leaf() → 1
    _ → 10
  j ← match t
    Node(Leaf(), _, _) → 100
    _ → 1000
  (u, s.1 + k + j)
main(n) : Int → (T, Int) ← fold((s, i) ↦ step(s, i), (two(n), 0), seq.range(0, n))
",
            &["0", "2", "5"],
            3,
        ),
        (
            "tuple-after",
            r#"use std.seq as seq
use std.collections as c
pub type T ← Leaf | Node(T, Int, T)
pub type M ← End | Tab(Map String Int, M)
pub type B ← No | Buf(Seq Int, B)
two(n) : Int → T ← if n > 1 then Node(Node(Leaf(), n, Leaf()), n + 1, Leaf()) else Leaf()
top(t) : T → Int ←
  match t
    Leaf() → 0
    Node(_, v, _) → v
tab(n) : Int → Map String Int ← c.mapFromEntries(map(i ↦ (f"k{i}", i), seq.range(0, n + 2)))
main(n) : Int → (T, Int) ←
  t ← two(n)
  u ← if n > 2 then t else Leaf()
  p ← (t, n)
  k ← match p
    (Leaf(), _) → 1
    _ → 2
  (u, k)
"#,
            &["0", "2", "5"],
            3,
        ),
        (
            "option-after",
            r#"use std.seq as seq
use std.collections as c
pub type T ← Leaf | Node(T, Int, T)
pub type M ← End | Tab(Map String Int, M)
pub type B ← No | Buf(Seq Int, B)
two(n) : Int → T ← if n > 1 then Node(Node(Leaf(), n, Leaf()), n + 1, Leaf()) else Leaf()
top(t) : T → Int ←
  match t
    Leaf() → 0
    Node(_, v, _) → v
tab(n) : Int → Map String Int ← c.mapFromEntries(map(i ↦ (f"k{i}", i), seq.range(0, n + 2)))
main(n) : Int → (T, Int) ←
  t ← two(n)
  u ← if n > 2 then t else Leaf()
  p ← Some(t)
  k ← match p
    Some(Leaf()) → 1
    _ → 2
  (u, k)
"#,
            &["0", "2", "5"],
            3,
        ),
        (
            "record-after",
            r#"use std.seq as seq
use std.collections as c
pub type T ← Leaf | Node(T, Int, T)
pub type M ← End | Tab(Map String Int, M)
pub type B ← No | Buf(Seq Int, B)
two(n) : Int → T ← if n > 1 then Node(Node(Leaf(), n, Leaf()), n + 1, Leaf()) else Leaf()
top(t) : T → Int ←
  match t
    Leaf() → 0
    Node(_, v, _) → v
tab(n) : Int → Map String Int ← c.mapFromEntries(map(i ↦ (f"k{i}", i), seq.range(0, n + 2)))
main(n) : Int → (T, Int) ←
  t ← two(n)
  u ← if n > 2 then t else Leaf()
  p ← ⟨a: t ∥ b: n⟩
  k ← match p
    ⟨a: Leaf() ∥ b: _⟩ → 1
    _ → 2
  (u, k)
"#,
            &["0", "2", "5"],
            3,
        ),
        (
            "some-in-a-loop",
            r#"use std.seq as seq
use std.collections as c
pub type T ← Leaf | Node(T, Int, T)
pub type M ← End | Tab(Map String Int, M)
pub type B ← No | Buf(Seq Int, B)
two(n) : Int → T ← if n > 1 then Node(Node(Leaf(), n, Leaf()), n + 1, Leaf()) else Leaf()
top(t) : T → Int ←
  match t
    Leaf() → 0
    Node(_, v, _) → v
tab(n) : Int → Map String Int ← c.mapFromEntries(map(i ↦ (f"k{i}", i), seq.range(0, n + 2)))
f(s, i) : (T, Int) × Int → (T, Int) ←
  u ← if i > 1 then Node(s.0, i, Leaf()) else s.0
  p ← Some(s.0)
  k ← match p
    Some(Leaf()) → 1
    _ → 2
  (u, s.1 + k)
main(n) : Int → (T, Int) ← fold((s, i) ↦ f(s, i), (two(n), 0), seq.range(0, n))
"#,
            &["0", "2", "5"],
            3,
        ),
        (
            "changed-then-in-a-box",
            r#"use std.seq as seq
use std.collections as c
pub type T ← Leaf | Node(T, Int, T)
pub type M ← End | Tab(Map String Int, M)
pub type B ← No | Buf(Seq Int, B)
two(n) : Int → T ← if n > 1 then Node(Node(Leaf(), n, Leaf()), n + 1, Leaf()) else Leaf()
top(t) : T → Int ←
  match t
    Leaf() → 0
    Node(_, v, _) → v
tab(n) : Int → Map String Int ← c.mapFromEntries(map(i ↦ (f"k{i}", i), seq.range(0, n + 2)))
main(n) : Int → (Map String Int, Int) ←
  m ← tab(n)
  u ← c.mapInsert("a", n, m)
  b ← Tab(m, End())
  k ← match b
    Tab(x, _) → length(x)
    _ → 1
  (u, k)
"#,
            &["0", "2", "5"],
            3,
        ),
        (
            "joined-table-in-a-box",
            r#"use std.seq as seq
use std.collections as c
pub type T ← Leaf | Node(T, Int, T)
pub type M ← End | Tab(Map String Int, M)
pub type B ← No | Buf(Seq Int, B)
two(n) : Int → T ← if n > 1 then Node(Node(Leaf(), n, Leaf()), n + 1, Leaf()) else Leaf()
top(t) : T → Int ←
  match t
    Leaf() → 0
    Node(_, v, _) → v
tab(n) : Int → Map String Int ← c.mapFromEntries(map(i ↦ (f"k{i}", i), seq.range(0, n + 2)))
main(n) : Int → (M, Int) ←
  m ← tab(n)
  v ← if n > 2 then m else tab(1)
  b ← Tab(v, End())
  (b, length(m))
"#,
            &["0", "2", "5"],
            3,
        ),
        (
            "guard-projects",
            r#"use std.seq as seq
use std.collections as c
pub type T ← Leaf | Node(T, Int, T)
pub type M ← End | Tab(Map String Int, M)
pub type B ← No | Buf(Seq Int, B)
two(n) : Int → T ← if n > 1 then Node(Node(Leaf(), n, Leaf()), n + 1, Leaf()) else Leaf()
top(t) : T → Int ←
  match t
    Leaf() → 0
    Node(_, v, _) → v
tab(n) : Int → Map String Int ← c.mapFromEntries(map(i ↦ (f"k{i}", i), seq.range(0, n + 2)))
main(n) : Int → (T, Int) ←
  t ← two(n)
  match t
    Node(l, v, _) if top(l) > 3 → (t, 1)
    Node(l, v, _) → (l, v)
    _ → (t, 0)
"#,
            &["0", "2", "5"],
            3,
        ),
    ]);
}

/// A table finds a box by a key of several lanes, and keeps the box alive.
#[test]
fn boxes_are_values_of_composite_keys() {
    matches(&[
("pair-key-box-value", r#"use std.seq as seq
use std.collections as c
pub type T ← Leaf | Node(T, Int, T)
pub type J ← Null | Arr(Seq J)
pub type K ← K0 | Many(Seq K) | Boxed(T)
top(t) : T → Int ←
  match t
    Leaf() → 0
    Node(_, v, _) → v
mk(n) : Int → T ← if n > 1 then Node(Node(Leaf(), n, Leaf()), n + 1, Leaf()) else Leaf()
main(n) : Int → (Map (Int, String) T, Option T, Bool) ← (c.mapInsert((n, "b"), mk(n), c.mapFromEntries([((1, "a"), mk(4)), ((n, "b"), Leaf())])), c.mapLookup((1, "a"), c.mapFromEntries([((1, "a"), mk(n))])), containsKey((n, "a"), c.mapFromEntries([((1, "a"), mk(n))])))
"#, &["0", "2", "5"], 3),
("removed", "use std.seq as seq
use std.collections as c
pub type T ← Leaf | Node(T, Int, T)
pub type J ← Null | Arr(Seq J)
pub type K ← K0 | Many(Seq K) | Boxed(T)
top(t) : T → Int ←
  match t
    Leaf() → 0
    Node(_, v, _) → v
mk(n) : Int → T ← if n > 1 then Node(Node(Leaf(), n, Leaf()), n + 1, Leaf()) else Leaf()
main(n) : Int → Map (Int, Bool) (T, Seq T) ← c.mapRemove((n, true), c.mapFromEntries(map(i ↦ ((i, i > 1), (mk(i), [mk(i), Leaf()])), seq.range(0, n + 1))))
", &["0", "2", "5"], 3),
("grown", "use std.seq as seq
use std.collections as c
pub type T ← Leaf | Node(T, Int, T)
pub type J ← Null | Arr(Seq J)
pub type K ← K0 | Many(Seq K) | Boxed(T)
top(t) : T → Int ←
  match t
    Leaf() → 0
    Node(_, v, _) → v
mk(n) : Int → T ← if n > 1 then Node(Node(Leaf(), n, Leaf()), n + 1, Leaf()) else Leaf()
main(n) : Int → Map (Int, Int) T ← fold((m, i) ↦ c.mapInsert((i - quotient(i, 3) × 3, 1), Node(getOr(c.mapLookup((i - quotient(i, 3) × 3, 1), m), Leaf()), i, Leaf()), m), c.mapFromEntries([((0, 1), mk(n))]), seq.range(0, n))
", &["0", "2", "5"], 3),
("grouped-by-a-pair", "use std.seq as seq
use std.collections as c
pub type T ← Leaf | Node(T, Int, T)
pub type J ← Null | Arr(Seq J)
pub type K ← K0 | Many(Seq K) | Boxed(T)
top(t) : T → Int ←
  match t
    Leaf() → 0
    Node(_, v, _) → v
mk(n) : Int → T ← if n > 1 then Node(Node(Leaf(), n, Leaf()), n + 1, Leaf()) else Leaf()
main(n) : Int → Map (Int, Bool) (Seq T) ← c.groupBy(t ↦ (top(t), top(t) > 2), map(i ↦ mk(i), seq.range(0, n)))
", &["0", "2", "5"], 3),
("multimap", "use std.seq as seq
use std.collections as c
pub type T ← Leaf | Node(T, Int, T)
pub type J ← Null | Arr(Seq J)
pub type K ← K0 | Many(Seq K) | Boxed(T)
top(t) : T → Int ←
  match t
    Leaf() → 0
    Node(_, v, _) → v
mk(n) : Int → T ← if n > 1 then Node(Node(Leaf(), n, Leaf()), n + 1, Leaf()) else Leaf()
main(n) : Int → Map (Int, Int) (Seq T) ← c.multimapFromEntries(map(i ↦ ((i - quotient(i, 2) × 2, 0), mk(i)), seq.range(0, n)))
", &["0", "2", "5"], 3),
("key-recursive-below-a-seq-box-value", "use std.seq as seq
use std.collections as c
pub type T ← Leaf | Node(T, Int, T)
pub type J ← Null | Arr(Seq J)
pub type K ← K0 | Many(Seq K) | Boxed(T)
top(t) : T → Int ←
  match t
    Leaf() → 0
    Node(_, v, _) → v
mk(n) : Int → T ← if n > 1 then Node(Node(Leaf(), n, Leaf()), n + 1, Leaf()) else Leaf()
main(n) : Int → (Map J T, Int) ← (c.mapFromEntries([(Arr([Null()]), mk(n)), (Null(), Leaf())]), length(c.mapFromEntries([(Arr([]), mk(n)), (Arr([]), Leaf())])))
", &["0", "2", "5"], 3),
("entries-and-values", "use std.seq as seq
use std.collections as c
pub type T ← Leaf | Node(T, Int, T)
pub type J ← Null | Arr(Seq J)
pub type K ← K0 | Many(Seq K) | Boxed(T)
top(t) : T → Int ←
  match t
    Leaf() → 0
    Node(_, v, _) → v
mk(n) : Int → T ← if n > 1 then Node(Node(Leaf(), n, Leaf()), n + 1, Leaf()) else Leaf()
main(n) : Int → (Seq ((Int, Int), T), Seq T) ← (c.mapEntries(c.mapFromEntries([((n, 2), mk(n)), ((1, 2), Leaf())])), map(p ↦ p.1, c.mapEntries(c.mapFromEntries([((n, 2), mk(n))]))))
", &["0", "2", "5"], 3),
("box-holds-a-set", "pub type S ← S0 | S(Set (Int, Int), S)
main(n) : Int → (S, Bool) ←
  s ← S(setFromItems([(n, 1), (1, 1)]), S(setFromItems([(2, n)]), S0()))
  (s, holds(s, n))
holds(s, n) : S × Int → Bool ←
  match s
    S(_, S(x, _)) → containsKey((2, n), x)
    _ → false
", &["0", "2", "5"], 3),
    ]);
}

/// What a task captures, returns or sends crosses as an owner of its own, and
/// the task that made it keeps its value.
#[test]
fn tasks_exchange_recursive_values() {
    matches(&[
        (
            "result",
            "use std.task as task
use std.seq as seq
pub type T ← Leaf | Node(T, Int, T)
two(n) : Int → T ← if n > 1 then Node(Node(Leaf(), n, Leaf()), n + 1, Leaf()) else Leaf()
top(t) : T → Int ←
  match t
    Leaf() → 0
    Node(_, v, _) → v
left(t) : T → T ←
  match t
    Leaf() → t
    Node(l, _, _) → l
run(n, unit) ←
  child ← task.spawn(unit ↦ two(n), [])
  task.join(child)
main(n) : Int → Option T ← task.scope(run(n))
",
            &["0", "2", "3", "5"],
            4,
        ),
        (
            "capture",
            "use std.task as task
use std.seq as seq
pub type T ← Leaf | Node(T, Int, T)
two(n) : Int → T ← if n > 1 then Node(Node(Leaf(), n, Leaf()), n + 1, Leaf()) else Leaf()
top(t) : T → Int ←
  match t
    Leaf() → 0
    Node(_, v, _) → v
left(t) : T → T ←
  match t
    Leaf() → t
    Node(l, _, _) → l
run(n, unit) ←
  t ← two(n)
  child ← task.spawn(unit ↦ top(t), [])
  (task.join(child), t)
main(n) : Int → (Option Int, T) ← task.scope(run(n))
",
            &["0", "2", "3", "5"],
            4,
        ),
        (
            "captured-twice",
            "use std.task as task
use std.seq as seq
pub type T ← Leaf | Node(T, Int, T)
two(n) : Int → T ← if n > 1 then Node(Node(Leaf(), n, Leaf()), n + 1, Leaf()) else Leaf()
top(t) : T → Int ←
  match t
    Leaf() → 0
    Node(_, v, _) → v
left(t) : T → T ←
  match t
    Leaf() → t
    Node(l, _, _) → l
run(n, unit) ←
  t ← two(n)
  a ← task.spawn(unit ↦ Node(t, 1, t), [])
  b ← task.spawn(unit ↦ (left(t), t), [])
  (task.join(b), task.join(a), t)
main(n) : Int → (Option (T, T), Option T, T) ← task.scope(run(n))
",
            &["0", "2", "3", "5"],
            4,
        ),
        (
            "not-joined",
            "use std.task as task
use std.seq as seq
pub type T ← Leaf | Node(T, Int, T)
two(n) : Int → T ← if n > 1 then Node(Node(Leaf(), n, Leaf()), n + 1, Leaf()) else Leaf()
top(t) : T → Int ←
  match t
    Leaf() → 0
    Node(_, v, _) → v
left(t) : T → T ←
  match t
    Leaf() → t
    Node(l, _, _) → l
run(n, unit) ←
  t ← two(n)
  _ ← task.spawn(unit ↦ Node(t, 1, t), [])
  t
main(n) : Int → T ← task.scope(run(n))
",
            &["0", "2", "3", "5"],
            4,
        ),
        (
            "capture-from-a-view",
            "use std.task as task
use std.seq as seq
pub type T ← Leaf | Node(T, Int, T)
two(n) : Int → T ← if n > 1 then Node(Node(Leaf(), n, Leaf()), n + 1, Leaf()) else Leaf()
top(t) : T → Int ←
  match t
    Leaf() → 0
    Node(_, v, _) → v
left(t) : T → T ←
  match t
    Leaf() → t
    Node(l, _, _) → l
run(n, unit) ←
  t ← Node(two(n), n, Leaf())
  l ← left(t)
  child ← task.spawn(unit ↦ left(l), [])
  (task.join(child), l)
main(n) : Int → (Option T, T) ← task.scope(run(n))
",
            &["0", "2", "3", "5"],
            4,
        ),
        (
            "nested-tasks",
            "use std.task as task
use std.seq as seq
pub type T ← Leaf | Node(T, Int, T)
two(n) : Int → T ← if n > 1 then Node(Node(Leaf(), n, Leaf()), n + 1, Leaf()) else Leaf()
top(t) : T → Int ←
  match t
    Leaf() → 0
    Node(_, v, _) → v
left(t) : T → T ←
  match t
    Leaf() → t
    Node(l, _, _) → l
inner(t, unit) ←
  child ← task.spawn(unit ↦ left(t), [])
  (task.join(child), t)
run(n, unit) ←
  t ← two(n)
  child ← task.spawn(unit ↦ task.scope(inner(t)), [])
  (task.join(child), t)
main(n) : Int → (Option (Option T, T), T) ← task.scope(run(n))
",
            &["0", "2", "3", "5"],
            4,
        ),
        (
            "channel",
            "use std.task as task
use std.seq as seq
pub type T ← Leaf | Node(T, Int, T)
two(n) : Int → T ← if n > 1 then Node(Node(Leaf(), n, Leaf()), n + 1, Leaf()) else Leaf()
top(t) : T → Int ←
  match t
    Leaf() → 0
    Node(_, v, _) → v
left(t) : T → T ←
  match t
    Leaf() → t
    Node(l, _, _) → l
run(n, unit) ←
  ch ← task.channel(2, Leaf())
  t ← two(n)
  _ ← discard(task.send(ch.sender, t))
  _ ← discard(task.send(ch.sender, Node(t, 7, Leaf())))
  a ← task.receive(ch.receiver)
  b ← task.receive(ch.receiver)
  (a, b, t)
main(n) : Int → (Option T, Option T, T) ← task.scope(run(n))
",
            &["0", "2", "3", "5"],
            4,
        ),
        (
            "refused-by-a-closed-channel",
            "use std.task as task
use std.seq as seq
pub type T ← Leaf | Node(T, Int, T)
two(n) : Int → T ← if n > 1 then Node(Node(Leaf(), n, Leaf()), n + 1, Leaf()) else Leaf()
top(t) : T → Int ←
  match t
    Leaf() → 0
    Node(_, v, _) → v
left(t) : T → T ←
  match t
    Leaf() → t
    Node(l, _, _) → l
run(n, unit) ←
  ch ← task.channel(1, Leaf())
  _ ← task.closeReceive(ch.receiver)
  t ← two(n)
  back ← task.send(ch.sender, t)
  (back, t)
main(n) : Int → (Result Unit T, T) ← task.scope(run(n))
",
            &["0", "2", "3", "5"],
            4,
        ),
        (
            "producer-and-consumer",
            "use std.task as task
use std.seq as seq
pub type T ← Leaf | Node(T, Int, T)
two(n) : Int → T ← if n > 1 then Node(Node(Leaf(), n, Leaf()), n + 1, Leaf()) else Leaf()
top(t) : T → Int ←
  match t
    Leaf() → 0
    Node(_, v, _) → v
left(t) : T → T ←
  match t
    Leaf() → t
    Node(l, _, _) → l
produce(s, n, unit) ←
  _ ← fold((ok, i) ↦ isOk(task.send(s, two(i))), true, seq.range(0, n))
  _ ← task.closeSend(s)
  n
run(n, unit) ←
  ch ← task.channel(1, Leaf())
  child ← task.spawn(produce(ch.sender, n), [])
  got ← map(i ↦ task.receive(ch.receiver), seq.range(0, n + 1))
  (task.join(child), got)
main(n) : Int → (Option Int, Seq (Option T)) ← task.scope(run(n))
",
            &["0", "2", "3", "5"],
            4,
        ),
        (
            "collections-of-boxes",
            "use std.task as task
use std.seq as seq
use std.collections as c
pub type T ← Leaf | Node(T, Int, T)
two(n) : Int → T ← if n > 1 then Node(Node(Leaf(), n, Leaf()), n + 1, Leaf()) else Leaf()
top(t) : T → Int ←
  match t
    Leaf() → 0
    Node(_, v, _) → v
left(t) : T → T ←
  match t
    Leaf() → t
    Node(l, _, _) → l
run(n, unit) ←
  all ← map(i ↦ two(i), seq.range(0, n))
  m ← c.mapFromEntries(map(i ↦ (i, two(i)), seq.range(0, n)))
  a ← task.spawn(unit ↦ (length(all), all, c.mapInsert(1, Leaf(), m)), [])
  (task.join(a), all, m)
main(n) : Int → (Option (Int, Seq T, Map Int T), Seq T, Map Int T) ← task.scope(run(n))
",
            &["0", "2", "3", "5"],
            4,
        ),
        (
            "collection-changed-after-capture",
            "use std.task as task
use std.seq as seq
use std.collections as c
pub type T ← Leaf | Node(T, Int, T)
two(n) : Int → T ← if n > 1 then Node(Node(Leaf(), n, Leaf()), n + 1, Leaf()) else Leaf()
top(t) : T → Int ←
  match t
    Leaf() → 0
    Node(_, v, _) → v
left(t) : T → T ←
  match t
    Leaf() → t
    Node(l, _, _) → l
run(n, unit) ←
  m ← c.mapFromEntries([(n, two(n))])
  a ← task.spawn(unit ↦ m, [])
  x ← c.mapInsert(n, Leaf(), m)
  (task.join(a), x)
main(n) : Int → (Option (Map Int T), Map Int T) ← task.scope(run(n))
",
            &["0", "2", "3", "5"],
            4,
        ),
        (
            "mapconcurrent-over-boxes",
            "use std.task as task
use std.seq as seq
pub type T ← Leaf | Node(T, Int, T)
two(n) : Int → T ← if n > 1 then Node(Node(Leaf(), n, Leaf()), n + 1, Leaf()) else Leaf()
top(t) : T → Int ←
  match t
    Leaf() → 0
    Node(_, v, _) → v
left(t) : T → T ←
  match t
    Leaf() → t
    Node(l, _, _) → l
main(n) : Int → (Seq (T, Int), Seq T) ←
  all ← map(i ↦ two(i), seq.range(0, n))
  (task.mapConcurrent(2, t ↦ (left(t), top(t)), all, []), all)
",
            &["0", "2", "3", "5"],
            4,
        ),
        (
            "both",
            "use std.task as task
use std.seq as seq
pub type T ← Leaf | Node(T, Int, T)
two(n) : Int → T ← if n > 1 then Node(Node(Leaf(), n, Leaf()), n + 1, Leaf()) else Leaf()
top(t) : T → Int ←
  match t
    Leaf() → 0
    Node(_, v, _) → v
left(t) : T → T ←
  match t
    Leaf() → t
    Node(l, _, _) → l
main(n) : Int → ((T, T), T) ←
  t ← two(n)
  (task.both(unit ↦ left(t), unit ↦ Node(t, 1, t), []), t)
",
            &["0", "2", "3", "5"],
            4,
        ),
        (
            "message-with-options-and-records",
            r#"use std.task as task
use std.seq as seq
pub type T ← Leaf | Node(T, Int, T)
two(n) : Int → T ← if n > 1 then Node(Node(Leaf(), n, Leaf()), n + 1, Leaf()) else Leaf()
top(t) : T → Int ←
  match t
    Leaf() → 0
    Node(_, v, _) → v
left(t) : T → T ←
  match t
    Leaf() → t
    Node(l, _, _) → l
run(n, unit) ←
  t ← two(n)
  ch ← task.channel(2, (Some(Leaf()), ⟨a: Leaf() ∥ b: [Leaf()]⟩, "x"))
  _ ← discard(task.send(ch.sender, (None(), ⟨a: t ∥ b: [t, left(t)]⟩, f"{n}")))
  _ ← discard(task.send(ch.sender, (Some(t), ⟨a: Leaf() ∥ b: []⟩, "")))
  a ← task.receive(ch.receiver)
  (a, task.receive(ch.receiver), t)
main(n) : Int → (Option (Option T, ⟨a: T ∥ b: Seq T⟩, String), Option (Option T, ⟨a: T ∥ b: Seq T⟩, String), T) ← task.scope(run(n))
"#,
            &["0", "2", "3", "5"],
            4,
        ),
        (
            "error-of-a-task",
            "use std.task as task
use std.seq as seq
pub type T ← Leaf | Node(T, Int, T)
two(n) : Int → T ← if n > 1 then Node(Node(Leaf(), n, Leaf()), n + 1, Leaf()) else Leaf()
top(t) : T → Int ←
  match t
    Leaf() → 0
    Node(_, v, _) → v
left(t) : T → T ←
  match t
    Leaf() → t
    Node(l, _, _) → l
pub type E ← Bad(Int) | In(E)
run(n, unit) ←
  child ← task.spawn(unit ↦ if n > 2 then Err(In(Bad(n))) else Ok(two(n)), [])
  task.join(child)
main(n) : Int → Option (Result T E) ← task.scope(run(n))
",
            &["0", "2", "3", "5"],
            4,
        ),
        (
            "recursive-below-a-seq",
            "use std.task as task
use std.seq as seq
pub type T ← Leaf | Node(T, Int, T)
two(n) : Int → T ← if n > 1 then Node(Node(Leaf(), n, Leaf()), n + 1, Leaf()) else Leaf()
top(t) : T → Int ←
  match t
    Leaf() → 0
    Node(_, v, _) → v
left(t) : T → T ←
  match t
    Leaf() → t
    Node(l, _, _) → l
pub type J ← Null | Arr(Seq J)
run(n, unit) ←
  t ← fold((l, i) ↦ Arr([l, Null()]), Null(), seq.range(0, n))
  child ← task.spawn(unit ↦ (t, Arr([t])), [])
  (task.join(child), t)
main(n) : Int → (Option (J, J), J) ← task.scope(run(n))
",
            &["0", "2", "3", "5"],
            4,
        ),
        (
            "deep-in-a-task-text",
            r#"use std.task as task
use std.seq as seq
pub type T ← Leaf | Node(T, Int, T)
two(n) : Int → T ← if n > 1 then Node(Node(Leaf(), n, Leaf()), n + 1, Leaf()) else Leaf()
top(t) : T → Int ←
  match t
    Leaf() → 0
    Node(_, v, _) → v
left(t) : T → T ←
  match t
    Leaf() → t
    Node(l, _, _) → l
pub type L ← End | Cons(Int, L)
run(n, unit) ←
  l ← fold((l, i) ↦ Cons(i, l), End(), seq.range(0, n × 500))
  child ← task.spawn(unit ↦ length(f"{l}"), [])
  (task.join(child), length(f"{l}"))
main(n) : Int → (Option Int, Int) ← task.scope(run(n))
"#,
            &["0", "2", "3", "5"],
            4,
        ),
        (
            "every-crossing-in-a-loop",
            "use std.task as task
use std.seq as seq
pub type T ← Leaf | Node(T, Int, T)
two(n) : Int → T ← if n > 1 then Node(Node(Leaf(), n, Leaf()), n + 1, Leaf()) else Leaf()
top(t) : T → Int ←
  match t
    Leaf() → 0
    Node(_, v, _) → v
left(t) : T → T ←
  match t
    Leaf() → t
    Node(l, _, _) → l
once(n, i, unit) ←
  t ← Node(two(i), i, Node(Leaf(), n, two(5)))
  ch ← task.channel(2, Leaf())
  _ ← discard(task.send(ch.sender, t))
  _ ← discard(task.send(ch.sender, Node(t, 1, t)))
  a ← task.spawn(unit ↦ (t, [t, left(t)]), [])
  _ ← task.spawn(unit ↦ Node(t, 2, t), [])
  got ← task.receive(ch.receiver)
  both ← task.both(unit ↦ left(t), unit ↦ t, [])
  each ← task.mapConcurrent(2, x ↦ Node(x, 1, t), [t, both.0], [])
  k ← match got
    Some(x) → top(x)
    None() → 0
  j ← match task.join(a)
    Some(p) → top(p.0) + length(p.1)
    None() → 0
  k + j + length(each) + top(both.1)
main(n) : Int → Int ← fold((s, i) ↦ s + task.scope(once(n, i)), 0, seq.range(0, n))
",
            &["0", "40"],
            2,
        ),
    ]);
}

/// Values that a task holds, or that wait in a channel, when it fails or is
/// cancelled.
#[test]
fn stopped_tasks_release_recursive_values() {
    matches(&[
("left-in-a-channel", "use std.task as task
use std.seq as seq
pub type T ← Leaf | Node(T, Int, T)
two(n) : Int → T ← if n > 1 then Node(Node(Leaf(), n, Leaf()), n + 1, Leaf()) else Leaf()
top(t) : T → Int ←
  match t
    Leaf() → 0
    Node(_, v, _) → v
left(t) : T → T ←
  match t
    Leaf() → t
    Node(l, _, _) → l
run(n, unit) ←
  ch ← task.channel(3, Leaf())
  t ← two(n)
  _ ← discard(task.send(ch.sender, t))
  _ ← discard(task.send(ch.sender, Node(t, 7, t)))
  t
main(n) : Int → T ← task.scope(run(n))
", &["0", "2", "3", "5"], 4),
("a-task-fails", "use std.task as task
use std.seq as seq
pub type T ← Leaf | Node(T, Int, T)
two(n) : Int → T ← if n > 1 then Node(Node(Leaf(), n, Leaf()), n + 1, Leaf()) else Leaf()
top(t) : T → Int ←
  match t
    Leaf() → 0
    Node(_, v, _) → v
left(t) : T → T ←
  match t
    Leaf() → t
    Node(l, _, _) → l
run(n, unit) ←
  t ← two(n)
  a ← task.spawn(unit ↦ Node(t, quotient(6, n - 2), t), [])
  b ← task.spawn(unit ↦ t, [])
  (task.join(b), task.join(a))
main(n) : Int → (Option T, Option T) ← task.scope(run(n))
", &["0", "2", "3", "5"], 3),
("the-scope-fails", "use std.task as task
use std.seq as seq
pub type T ← Leaf | Node(T, Int, T)
two(n) : Int → T ← if n > 1 then Node(Node(Leaf(), n, Leaf()), n + 1, Leaf()) else Leaf()
top(t) : T → Int ←
  match t
    Leaf() → 0
    Node(_, v, _) → v
left(t) : T → T ←
  match t
    Leaf() → t
    Node(l, _, _) → l
run(n, unit) ←
  t ← two(n)
  ch ← task.channel(2, Leaf())
  _ ← discard(task.send(ch.sender, t))
  _ ← task.spawn(unit ↦ Node(t, 1, t), [])
  (t, quotient(6, n - 2))
main(n) : Int → (T, Int) ← task.scope(run(n))
", &["0", "2", "3", "5"], 3),
("mapconcurrent-fails", "use std.task as task
use std.seq as seq
pub type T ← Leaf | Node(T, Int, T)
two(n) : Int → T ← if n > 1 then Node(Node(Leaf(), n, Leaf()), n + 1, Leaf()) else Leaf()
top(t) : T → Int ←
  match t
    Leaf() → 0
    Node(_, v, _) → v
left(t) : T → T ←
  match t
    Leaf() → t
    Node(l, _, _) → l
main(n) : Int → Seq T ← task.mapConcurrent(2, i ↦ Node(two(i), quotient(6, 3 - i), Leaf()), seq.range(0, n), [])
", &["0", "2", "3", "5"], 3),
("mapconcurrent-returns-err", "use std.task as task
use std.seq as seq
pub type T ← Leaf | Node(T, Int, T)
two(n) : Int → T ← if n > 1 then Node(Node(Leaf(), n, Leaf()), n + 1, Leaf()) else Leaf()
top(t) : T → Int ←
  match t
    Leaf() → 0
    Node(_, v, _) → v
left(t) : T → T ←
  match t
    Leaf() → t
    Node(l, _, _) → l
pub type E ← Bad(T) | In(E)
f(i) : Int → Result T E ← if i > 2 then Err(In(Bad(two(i)))) else Ok(two(i))
main(n) : Int → Seq (Result T E) ← task.mapConcurrent(2, i ↦ f(i), seq.range(0, n), [])
", &["0", "2", "3", "5"], 4),
("cancelled-while-it-holds-boxes", "use std.task as task
use std.seq as seq
pub type T ← Leaf | Node(T, Int, T)
two(n) : Int → T ← if n > 1 then Node(Node(Leaf(), n, Leaf()), n + 1, Leaf()) else Leaf()
top(t) : T → Int ←
  match t
    Leaf() → 0
    Node(_, v, _) → v
left(t) : T → T ←
  match t
    Leaf() → t
    Node(l, _, _) → l
hold(t, r, unit) ←
  got ← task.receive(r)
  (got, t)
run(n, unit) ←
  ch ← task.channel(1, Leaf())
  t ← two(n)
  child ← task.spawn(hold(t, ch.receiver), [])
  _ ← task.yield()
  _ ← task.cancel(child)
  (task.join(child), t)
main(n) : Int → (Option (Option T, T), T) ← task.scope(run(n))
", &["0", "2", "3", "5"], 4),
("blocked-sender-is-cancelled", "use std.task as task
use std.seq as seq
pub type T ← Leaf | Node(T, Int, T)
two(n) : Int → T ← if n > 1 then Node(Node(Leaf(), n, Leaf()), n + 1, Leaf()) else Leaf()
top(t) : T → Int ←
  match t
    Leaf() → 0
    Node(_, v, _) → v
left(t) : T → T ←
  match t
    Leaf() → t
    Node(l, _, _) → l
fill(t, s, unit) ←
  _ ← discard(task.send(s, t))
  _ ← discard(task.send(s, Node(t, 1, t)))
  t
run(n, unit) ←
  ch ← task.channel(1, Leaf())
  t ← two(n)
  child ← task.spawn(fill(t, ch.sender), [])
  _ ← task.yield()
  _ ← task.cancel(child)
  got ← task.receive(ch.receiver)
  (task.join(child), got, t)
main(n) : Int → (Option T, Option T, T) ← task.scope(run(n))
", &["0", "2", "3", "5"], 4),
    ]);
}

/// A value that a crossing forgets would stay to the end of the program. Each
/// has 16 KB here, and all of them together do not fit in memory.
#[test]
fn crossings_leave_nothing_behind() {
    let source = "use std.task as task
use std.seq as seq
pub type B ← Nil | Big(Seq Int, B)
big(n) : Int → B ← Big(seq.range(n, n + 2000), Nil())
size(b) : B → Int ←
  match b
    Nil() → 0
    Big(x, _) → length(x)
sizeOf(b) : Option B → Int ←
  match b
    Some(x) → size(x)
    None() → 1
wait(b, r, unit) ←
  got ← task.receive(r)
  (got, b)
once(i, unit) ←
  b ← big(i)
  ch ← task.channel(2, Nil())
  _ ← discard(task.send(ch.sender, b))
  _ ← discard(task.send(ch.sender, Big([i], b)))
  got ← task.receive(ch.receiver)
  a ← task.spawn(unit ↦ Big([1], big(i)), [])
  _ ← task.spawn(unit ↦ (b, big(i)), [])
  other ← task.channel(1, Nil())
  blocked ← task.spawn(wait(big(i), other.receiver), [])
  _ ← task.yield()
  _ ← task.cancel(blocked)
  shut ← task.channel(1, Nil())
  _ ← task.closeReceive(shut.receiver)
  _ ← discard(task.send(shut.sender, big(i)))
  sides ← task.both(unit ↦ big(i), unit ↦ b, [])
  each ← task.mapConcurrent(2, x ↦ Big([i], x), [b, sides.0], [])
  sizeOf(got) + sizeOf(task.join(a)) + size(sides.1) + length(each)
main(n) : Int → Int ← fold((s, i) ↦ s + task.scope(once(i)), 0, seq.range(0, n))
";
    let packaged = Packaged::new();
    packaged.compare(&packaged.program("few", source), &[("", "3")]);
    let program = packaged.program("many", source);
    for backend in packaged::backends() {
        let (built, binary) = packaged.build(&program, backend);
        assert!(built.status.success(), "{backend}: {built:?}");
        let mut command = Command::new("sh");
        command.args(["-c", "ulimit -v 200000 && exec timeout 120 \"$0\" -"]);
        let output = call(command.arg(&binary), "20000");
        assert!(output.status.success(), "{backend}: {output:?}");
        assert_eq!(text(&output.stdout), "⟨result: 80060000⟩\n", "{backend}");
    }
}

/// Every operation that compares, hashes or looks up values, for types that
/// contain themselves directly, only in a sequence, or both.
#[test]
fn values_are_compared_and_used_as_keys() {
    let ops = "rev(v) ← map(i ↦ v[length(v) - 1 - i], seq.range(0, length(v)))
main(xs, ys) : Seq Int × Seq Int → (Seq Bool, Seq Bool, Int, Seq Int, Seq Bool, Seq Int, Seq Int, Seq Int) ←
  a ← map(t, xs)
  b ← map(t, ys)
  eq ← map(p ↦ p.0 = p.1, zip(a, b))
  whole ← [a = b, a ≠ b, a = a, [a] = [b], Some(a) = Some(b), (1, a) ≠ (1, b)]
  counts ← c.frequencies(a)
  set ← c.setFromItems(a)
  m ← c.mapFromEntries(zip(a, xs))
  grown ← fold((m, y) ↦ c.mapInsert(t(y), y × 10, m), m, ys)
  less ← fold((m, y) ↦ c.mapRemove(t(y), m), grown, seq.take(1, ys))
  tables ← [m = grown, grown = c.mapFromEntries(rev(c.mapEntries(grown))), set = c.setFromItems(rev(a)), c.setInsert(t(9), set) = set, c.mapFromEntries([(1, m)]) = c.mapFromEntries([(1, grown)]), c.mapFromEntries([(1, a)]) = c.mapFromEntries([(1, b)])]
  hits ← map(y ↦ if c.containsKey(t(y), m) then c.mapGet(t(y), m) else -1, ys)
  groups ← c.mapEntries(c.multimapFromEntries(zip(a, xs)))
  below ← c.setFromItems(map(p ↦ ([p.0], p.1), zip(a, map(x ↦ remainder(x, 2), xs))))
  (seq.concat([eq, whole]), tables, length(distinct(a)) + 100 × length(below), map(p ↦ p.1, c.mapEntries(counts)), map(y ↦ contains(t(y), a) or indexOf(t(y), a) = Some(1), ys), seq.concat([hits, map(p ↦ p.1, c.mapEntries(less))]), map(p ↦ sum(p.1), groups), map(p ↦ length(p.1), c.mapEntries(c.groupBy(x ↦ t(remainder(x, 4)), xs))))
";
    let types = [
        (
            "tree",
            "pub type T ← Leaf | Node(T, Int, T)
one(i) : Int → T ← Node(Leaf(), i, Leaf())
t(i) : Int → T ← if i = 0 then Leaf() else if i = 1 then one(1) else if i = 2 then Node(one(1), 2, Leaf()) else if i = 3 then Node(Leaf(), 2, one(1)) else Node(one(i), i, Node(one(1), 0, one(i)))
",
        ),
        (
            "json",
            "pub type T ← Null | Num(Int) | Text(String) | Arr(Seq T) | Obj(Seq (String, T))
wrap(j) : T → T ← Arr([Num(1), j, Text(\"a\")])
t(i) : Int → T ← if i = 0 then Null() else if i = 1 then Arr([]) else if i = 2 then Arr([Null()]) else if i = 3 then Obj([(\"a\", Num(1)), (\"b\", Arr([Text(\"x\")]))]) else fold((j, k) ↦ wrap(j), Num(i), seq.range(0, i))
",
        ),
        (
            "mixed",
            "pub type T ← End(Bool) | Pair(T, T) | Kids(Seq T) | Opt(Seq T, String) | Rec(⟨a: T ∥ b: Seq (Int, T)⟩) | Raw(Bytes, Rune)
two(i) : Int → T ← Pair(End(i > 3), Opt([End(true)], f\"{i}\"))
t(i) : Int → T ← if i = 0 then End(false) else if i = 1 then Kids([]) else if i = 2 then Kids([two(1), two(4), End(true)]) else if i = 3 then Rec(⟨a: two(2) ∥ b: [(1, two(3)), (2, Kids([two(3)]))]⟩) else if i = 4 then Raw(encodeUtf8(f\"é{i}\"), 'x') else Opt([], f\"{i}\")
",
        ),
    ];
    const INPUTS: &[&str] = &[
        "[[0,1,2,3,4,5,4,3,1,0,2],[0,1,3,2,4,5,6,1,1,0,2]]",
        "[[],[]]",
        // Sequences around the depth where the comparison leaves the stack.
        "[[7,7,7,20,16,17,18,15],[7,8,7,20,16,17,18,15]]",
        "[[33,40,33],[33,40,34]]",
    ];
    let packaged = Packaged::new();
    each(&types, |&(name, source)| {
        let source = format!("{USE}{source}{ops}");
        let program = packaged.program(name, &source);
        let cases: Vec<_> = INPUTS.iter().map(|input| ("", *input)).collect();
        let runs = packaged.compare(&program, &cases);
        assert!(
            runs.iter().all(|run| run.status.success()),
            "{name}: {runs:?}"
        );
    });
}

/// Tables with keys that are compared themselves lie between the shared parts.
/// The interpreter would not end here either.
#[test]
fn shared_parts_below_tables_are_compared_once() {
    let packaged = Packaged::new();
    let source = "use std.seq as seq
use std.collections as c
pub type K ← End(Int) | Two(K, K)
pub type V ← Num(Int) | Dict(Map K V)
key(i) : Int → K ← Two(Two(End(i), End(0)), End(1))
make(n, end) : Int × Int → V ← fold((t, i) ↦ Dict(c.mapFromEntries([(key(1), t), (key(2), t), (key(3), Num(i))])), Num(end), seq.range(0, n))
main(n) : Int → Seq Bool ← [make(n, 0) = make(n, 0), make(n, 0) = make(n, 1), make(n, 0) = make(n + 1, 0)]
";
    let program = packaged.program("tables", source);
    for backend in packaged::backends() {
        let (built, binary) = packaged.build(&program, backend);
        assert!(built.status.success(), "{backend}: {built:?}");
        for (n, expected) in [
            ("3", "[true, false, false]"),
            ("60", "[true, false, false]"),
        ] {
            let mut command = Command::new("sh");
            let output = call(
                command
                    .args(["-c", "exec timeout 60 \"$0\" -"])
                    .arg(&binary),
                n,
            );
            let expected = format!("⟨result: {expected}⟩\n");
            assert_eq!(text(&output.stdout), expected, "{backend} {n}: {output:?}");
        }
    }
}

const USE: &str = "use std.seq as seq
use std.collections as c
use std.seq (zipShortest as zip, contains, indexOf)
use std.math (remainder)
";

/// Tables in a value compare by key, at any depth.
#[test]
fn tables_in_recursive_values_ignore_their_order() {
    matches(&[(
        "tables",
        "use std.seq as seq
use std.collections as c
use std.math (remainder)
pub type V ← Num(Int) | Dict(Map String V) | Any(Map (Seq Int) V, Set (Int, String)) | Kids(Seq V) | Two(V, V)
step(v, k, turn) : V × Int × Bool → V ←
  a ← (\"z\", Num(k))
  b ← (\"k\", v)
  if remainder(k, 3) = 0 then Dict(c.mapFromEntries(if turn then [a, b] else [b, a]))
  else if remainder(k, 3) = 1 then Any(c.mapFromEntries(if turn then [([k], v), ([], Num(3))] else [([], Num(3)), ([k], v)]), c.setFromItems(if turn then [(1, \"x\"), (2, \"y\")] else [(2, \"y\"), (1, \"x\")]))
  else Two(Kids([v, Num(k)]), Num(1))
make(n, end, turn) : Int × Int × Bool → V ← fold((v, k) ↦ step(v, k, turn), Num(end), seq.range(0, n))
main(n) : Int → Seq Bool ←
  a ← make(n, 0, true)
  b ← make(n, 0, false)
  d ← make(n, 1, false)
  [a = b, a = d, a = a, [a, d] = [b, d], c.mapFromEntries([(1, a), (2, d)]) = c.mapFromEntries([(2, d), (1, b)]), Dict(c.mapFromEntries([(\"k\", a)])) = Dict(c.mapFromEntries([(\"l\", a)]))]
",
        &["0", "1", "2", "3", "15", "16", "17", "18", "19", "40"],
        10,
    )]);
}

/// Equality enters each pair of shared parts once. A hash takes time for each
/// path to them, as in the interpreter, but no memory.
#[test]
fn values_that_share_their_parts_are_compared() {
    let shared = "use std.seq as seq
use std.collections as c
pub type T ← Leaf | Low | Node(T, T)
make(n) : Int → T ← fold((t, i) ↦ Node(t, t), Leaf(), seq.range(0, n))
other(n) : Int → T ← fold((t, i) ↦ Node(t, t), Low(), seq.range(0, n))
";
    let source = format!(
        "{shared}main(n) : Int → (Bool, Bool, Bool, Int, Bool) ←
  t ← make(n)
  (t = make(n), t = Node(t, t), t = t, length(distinct([t, make(n), Node(t, Leaf())])), c.containsKey(make(n), c.setFromItems([Leaf(), t])))
"
    );
    matches(&[("few", source.leak(), &["0", "3", "14"], 3)]);
    // The interpreter would not end: 2 to the power of 60 paths.
    let packaged = Packaged::new();
    let source = format!(
        "{shared}main(n) : Int → Seq Bool ←
  t ← make(n)
  u ← Node(t, Leaf())
  v ← make(n)
  [t = t, [t] = [t], [(1, u)] = [(1, u)], u = Node(t, Leaf()), u = Node(t, t), u = Node(Node(t, t), Leaf()), t = v, [t, u] = [v, u], Node(t, u) = Node(v, t), t = other(n)]
"
    );
    let program = packaged.program("many", &source);
    for backend in packaged::backends() {
        let (built, binary) = packaged.build(&program, backend);
        assert!(built.status.success(), "{backend}: {built:?}");
        let mut command = Command::new("sh");
        let output = call(
            command
                .args(["-c", "exec timeout 60 \"$0\" -"])
                .arg(&binary),
            "60",
        );
        let expected =
            "⟨result: [true, true, true, true, false, false, true, true, false, false]⟩\n";
        assert_eq!(text(&output.stdout), expected, "{backend}: {output:?}");
    }
}

/// Small uses of each operation, of which some compare or hash only what lies
/// below a collection.
#[test]
fn recursive_values_below_others_are_keys() {
    matches(&[
        // Joined rows with such values on both sides, and as the key.
        (
            "joined",
            "use std.seq as seq
use std.math (remainder)
use std.table as table
pub type J ← Null | Num(Int) | Arr(Seq J)
inner(a, b) ← table.withRows(a, l ↦ table.withRows(b, r ↦ table.innerJoin(l, r, m ↦ table.values(m))))
outer(a, b) ← table.withRows(a, l ↦ table.withRows(b, r ↦ table.leftJoin(l, r, m ↦ table.values(m))))
j(i) : Int → J ← if remainder(i, 3) = 0 then Null() else Arr([Num(i), Arr([Num(i)])])
main(n) : Int → (Seq (Int, J, J), Seq (Int, J, Option J), Seq (J, String, Seq J), Seq (J, String, Option (Seq J))) ←
  left ← map(i ↦ (remainder(i, 4), j(i)), seq.range(0, n))
  right ← map(i ↦ (remainder(i, 5), j(i + 1)), seq.range(1, n + 1))
  names ← map(i ↦ (j(i), f\"l{i}\"), seq.range(0, n))
  lists ← map(i ↦ (j(i), [j(i), j(i + 1)]), seq.range(2, n + 2))
  (inner(left, right), outer(left, right), inner(names, lists), outer(names, lists))
",
            &["0", "1", "5", "13"],
            4,
        ),
        // More lanes than the copy of whole rows has places for, and just as many.
        (
            "many-shared-lanes",
            "use std.seq as seq
use std.collections as c
pub type W ← Leaf(Int) | Wide(Seq W, Seq W, Seq W, Seq W, Seq W, Seq W, Seq W, Seq W, String, Seq W)
pub type V ← End(Int) | Full(Seq V, Seq V, Seq V, Seq V, Seq V, Seq V, Seq V, String, Seq V)
w(i, x) : Int × W → W ← Wide([x], [], [Leaf(i)], [x, x], [], [], [Leaf(1)], [], f\"{i}\", [x, Leaf(9)])
v(i, x) : Int × V → V ← Full([x], [], [End(i)], [x, x], [], [], [End(1)], f\"{i}\", [x, End(9)])
main(n) : Int → (Bool, Seq W, Seq V, Int) ←
  a ← map(i ↦ w(i, w(1, Leaf(i))), seq.range(0, n))
  b ← map(i ↦ v(i, v(1, End(i))), seq.range(0, n))
  twice ← seq.append(seq.append(a, b2(a)), a)
  (seq.append(a, a) = seq.take(2 × n, twice), slice(0, quotient(n, 2), a), seq.append(slice(0, quotient(n, 2), b), slice(quotient(n, 2), n, b)), length(distinct(twice)) + length(distinct(seq.append(b, b))))
b2(xs) : Seq W → Seq W ← map(x ↦ x, xs)
",
            &["0", "1", "3"],
            3,
        ),
        // While tables are compared, a lookup meets keys that differ from the one
        // it looks for, and whose parts occur again in the values.
        (
            "keys-that-differ",
            "use std.seq as seq
use std.collections as c
pub type T ← Leaf(Int) | Node(T, T)
pub type K ← End(Int) | Two(K, K)
key(i) : Int → K ← Two(Two(End(i), End(i)), End(quotient(i, 2)))
table(ks, x) : Seq K × Int → Map K (Seq K) ← c.mapFromEntries(map(k ↦ (k, [k, ks[0], ks[x]]), ks))
main(n) : Int → Seq Bool ←
  ks ← map(i ↦ key(i), seq.range(0, n + 2))
  ls ← map(i ↦ key(n + 1 - i), seq.range(0, n + 2))
  a ← table(ks, 1)
  b ← c.mapFromEntries(map(k ↦ (k, c.mapGet(k, a)), ls))
  [a = b, a = table(ks, 0), a = c.mapInsert(key(n), [key(n)], b), [(1, a)] = [(1, b)], c.setFromItems(ks) = c.setFromItems(ls)]
",
            &["0", "1", "5", "300"],
            4,
        ),
        // The table has a sequence of its own, which later updates in place do
        // not reach.
        (
            "updated-after-insert",
            "use std.seq as seq
use std.collections as c
pub type T ← Leaf(Int) | Node(T, T)
turn((items, all), i) : (Seq T, Set (Seq T)) × Int → (Seq T, Set (Seq T)) ←
  more ← seq.append(items, [Node(Leaf(i), Leaf(0))])
  kept ← c.setInsert(more, all)
  (more, kept)
main(n) : Int → (Int, Seq (Seq T), Seq Bool) ←
  (last, all) ← fold((s, i) ↦ turn(s, i), ([Leaf(7)], c.setFromItems([])), seq.range(0, n))
  (length(all) + length(last), c.setItems(all), map(k ↦ c.containsKey(k, all), c.setItems(all)))
",
            &["0", "1", "5", "40"],
            4,
        ),
        (
            "equality",
            "use std.seq as seq
pub type Tree ← Leaf | Node(Tree, Int, Tree)
main(n) : Int → (Bool, Bool) ← (Node(Leaf(), n, Leaf()) = Node(Leaf(), 3, Leaf()), Leaf() ≠ Leaf())
",
            &["0", "3", "1"],
            3,
        ),
        (
            "equality-below",
            "use std.seq as seq
pub type Tree ← Leaf | Node(Tree, Int, Tree)
main(n) : Int → Bool ← [(n, Some(Leaf()))] = [(n, Some(Node(Leaf(), n, Leaf())))]
",
            &["0", "3", "1"],
            3,
        ),
        (
            "postcondition",
            "use std.seq as seq
pub type Tree ← Leaf | Node(Tree, Int, Tree)
make(n) : Int → Tree ← Node(Leaf(), n, Leaf())
pub main(n) : Int → Tree
  spec
    ensures result = make(n)
  ← make(n)
",
            &["0", "3", "1"],
            3,
        ),
        (
            "distinct",
            "use std.seq as seq
pub type Tree ← Leaf | Node(Tree, Int, Tree)
main(n) : Int → Seq Tree ← distinct([Leaf(), Node(Leaf(), n, Leaf()), Leaf()])
",
            &["0", "3", "1"],
            3,
        ),
        (
            "map-key",
            "use std.seq as seq
pub type Tree ← Leaf | Node(Tree, Int, Tree)
use std.collections as c
main(n) : Int → Int ← length(c.mapFromEntries([(Leaf(), n), (Node(Leaf(), n, Leaf()), n)]))
",
            &["0", "3", "1"],
            3,
        ),
        (
            "equal-tables",
            "use std.collections as c
pub type T ← Leaf | Node(T, Int, T)
main(n) : Int → Bool ← c.mapFromEntries([(1, Leaf())]) = c.mapFromEntries([(n, Leaf())])
",
            &["0", "3", "1"],
            3,
        ),
        (
            "distinct-below",
            "use std.collections as c
pub type T ← Leaf | Node(T, Int, T)
main(n) : Int → Int ← length(distinct([[Node(Leaf(), n, Leaf())], []]))
",
            &["0", "3", "1"],
            3,
        ),
        (
            "key-below",
            "use std.collections as c
pub type T ← Leaf | Node(T, Int, T)
main(n) : Int → Int ← length(setFromItems([(n, [Leaf()])]))
",
            &["0", "3", "1"],
            3,
        ),
        (
            "group-below",
            "use std.collections as c
pub type T ← Leaf | Node(T, Int, T)
main(n) : Int → Int ← length(c.groupBy(t ↦ [t], [Leaf(), Node(Leaf(), n, Leaf())]))
",
            &["0", "3", "1"],
            3,
        ),
    ]);
}

const ERRORS: &str = r#"use std.collections as c
pub type E ← Bad(String) | In(E, Seq String) | Many(Seq E) | Nil
pub type F ← Other(Int, String) | Two(Bool)
pub type G ← Loop(G, G) | End(Map String Int)
e(n) : Int → Result String E ←
  if n > 4 then Ok(f"ok {n}")
  else if n = 4 then Err(Nil())
  else if n = 3 then Err(Many([Bad(f"text number {n}"), Nil()]))
  else Err(In(In(Bad(f"text number {n} on the heap"), [f"{n}"]), [f"a{n}", "b"]))
f(n) : Int → Result String F ← if n > 3 then Ok(f"fine {n}") else if n = 2 then Err(Two(n > 1)) else Err(Other(n, f"other text {n} on the heap"))
g(n) : Int → Result Int G ←
  if n > 2 then Ok(n)
  else if n = 1 then Err(End(c.mapFromEntries([("k", n)])))
  else Err(Loop(End(c.mapFromEntries([("k", n), ("l", 2)])), Loop(End(c.mapFromEntries([])), End(c.mapFromEntries([("z", 9)])))))
"#;

/// A member of an error set that contains itself stays in its box. The other
/// members have their cases beside it, in any order.
#[test]
fn error_sets_have_recursive_members() {
    let inputs = ["0", "1", "2", "3", "4", "5"].map(|input| ("", input));
    let packaged = Packaged::new();
    let cases = [
        // Passed on by `?`, alone and from a smaller set into a larger one.
        (
            "passed",
            r#"main(n) : Int → Result String (ErrorSet (E, F)) ← Ok(f"{e(n)?} {f(n + 1)?}")
"#,
            1,
        ),
        (
            "widened",
            r#"two(n) : Int → Result String (ErrorSet (E, F)) ← Ok(f"{f(n + 2)?} {e(n)?}")
main(n) : Int → Result String (ErrorSet (F, G, E)) ← Ok(f"{g(n + 1)?} {two(n)?}")
"#,
            1,
        ),
        // Each constructor, below the first level too, with guards and `_`.
        (
            "matched",
            r#"depth(e) : E → String ←
  match e
    Bad(v) → f"bad {v}"
    In(In(_, ys), xs) → f"in in {ys} {xs}"
    In(e, _) → f"in {e}"
    Many(es) → f"many {length(es)} {es}"
    Nil() → "nil"
two(n) : Int → Result String (ErrorSet (F, G, E)) ← Ok(f"{f(n + 2)?} {g(n + 1)?} {e(n)?}")
main(n) : Int → (String, String) ←
  r ← two(n)
  s ← match r
    Ok(v) → v
    Err(In(In(e, ys), xs)) if length(xs) = n → f"guard {ys} {depth(e)}"
    Err(In(e, xs)) → f"{depth(e)} and {xs}"
    Err(Many([Bad(v), .._])) → v
    Err(Many(es)) → f"{es}"
    Err(Loop(End(m), g)) → f"{m} {g}"
    Err(Loop(_, g)) → f"loop {g}"
    Err(End(m)) → f"end {m}"
    Err(Other(v, t)) → f"{v} {t}"
    Err(other) → f"else {other}"
  (s, f"{r}")
"#,
            6,
        ),
        // Kept by a loop and in collections, and copied from there.
        (
            "kept",
            r#"two(n) : Int → Result String (ErrorSet (F, E)) ← Ok(f"{f(n + 1)?} {e(n)?}")
deep(r) : Result String (ErrorSet (F, E)) → Bool ←
  match r
    Err(Many(_)) → true
    Err(In(_, _)) → true
    _ → false
main(n) : Int → (Seq (Result String (ErrorSet (F, E))), Seq String, Result String (ErrorSet (F, E))) ←
  all ← map(two, [n, n + 1, n - 1, n, n + 2])
  (seen, last) ← fold(((seen, last), i) ↦ ([..seen, f"{last}"], if i = 3 then last else two(i)), ([], two(n)), [0, 1, 2, 3, 4, 5])
  (filter(deep, all), seen, last)
"#,
            6,
        ),
        // A whole result takes the wider type, also one that has no error. The
        // members are in the order of their names, so `G` is not the first.
        (
            "converted",
            r#"wide(n) : Int → Result Int (ErrorSet (F, G, E)) ← g(n)
held(n) : Int → (Option (Result Int (ErrorSet (F, G))), Int) ← (if n = 2 then None() else Some(g(n)), n)
main(n) : Int → (Result Int (ErrorSet (F, G, E)), Bool, (Option (Result Int (ErrorSet (F, G))), Int), Bool) ←
  (wide(n), wide(n) = wide(n + 1), held(n), held(n) = held(5))
"#,
            6,
        ),
        // The owner of a box is still there when its tag or a field is read.
        (
            "opened-late",
            r#"two(n) : Int → Result String (ErrorSet (F, E)) ← Ok(f"{f(n + 2)?} {e(n)?}")
inner(r) : Result String (ErrorSet (F, E)) → E ←
  match r
    Err(In(e, _)) → e
    Err(Many([e, .._])) → e
    _ → Nil()
main(n) : Int → (Seq (Result String (ErrorSet (F, E))), E, Seq String, Int) ←
  r ← two(n)
  all ← [r, two(n + 1)]
  names ← match r
    Err(_) if length([r]) = n → ["guard"]
    Err(In(In(_, xs), _)) if length([r, r]) = n → xs
    Err(In(_, xs)) → xs
    Err(Bad(v)) → [v]
    _ → []
  size ← match (r, two(n))
    (Err(In(_, _)), Err(In(_, xs))) → length(xs)
    (Err(Many(_)), Err(Many(es))) → 10 + length(es)
    _ → 0
  (all, inner(two(n)), names, size)
"#,
            6,
        ),
        (
            "stopped",
            r#"step(s, x) : Int × Int → Result Int (ErrorSet (E, F)) ← Ok(s + length(e(x)?) + length(f(x)?))
main(n) : Int → Result Int (ErrorSet (E, F)) ← tryFold(step, 0, [9, 8, 7, n, 6])
"#,
            1,
        ),
        (
            "from-tasks",
            r#"use std.task as task
two(n) : Int → Result String (ErrorSet (F, E)) ← Ok(f"{f(n + 1)?} {e(n)?}")
run(n, unit) ←
  one ← task.spawn(unit ↦ two(n), [])
  other ← task.spawn(unit ↦ two(n + 1), [])
  (task.join(one), task.join(other))
main(n) : Int → (Option (Result String (ErrorSet (F, E))), Option (Result String (ErrorSet (F, E)))) ← task.scope(run(n))
"#,
            6,
        ),
        (
            "compared",
            r#"two(n) : Int → Result String (ErrorSet (F, E)) ← Ok(f"{f(n + 1)?} {e(n)?}")
main(n) : Int → (Bool, Bool, Bool) ← (two(n) = two(n), two(n) = two(n + 1), [two(3), two(n)] = [two(3), two(n)])
"#,
            6,
        ),
    ];
    each(&cases, |&(name, main, succeed)| {
        let program = packaged.program(name, &format!("{ERRORS}{main}"));
        let runs = packaged.compare(&program, &inputs);
        let succeeded = runs.iter().filter(|run| run.status.success()).count();
        assert_eq!(succeeded, succeed, "{name}: {runs:?}");
    });
}

/// The report of a returned error set names the read that failed, also if the
/// error is in the box of a member, but not if it lies deeper.
#[test]
fn a_boxed_io_error_names_its_place() {
    let packaged = Packaged::new();
    let source = r#"use std.fs (tryReadText)
pub type E ← Io(IOError) | In(E) | Bad(Int)
pub type F ← Other(Int)
a(n) : Int → Result String E ←
  if n = 0 then mapErr(Io, tryReadText("missing"))
  else if n = 1 then mapErr(e ↦ In(Io(e)), tryReadText("missing"))
  else Ok("x")
b(n) : Int → Result Int F ← if n > 2 then Ok(n) else Err(Other(n))
main(n) : Int → Result Unit (ErrorSet (F, E)) ←
  _ ← a(n)?
  _ ← b(n)?
  Ok(())
"#;
    let grants = [
        format!("--fs-root={}", packaged.dir.path().display()),
        "--read=missing".into(),
    ];
    let mut program = packaged.program("io", source);
    program.effects = true;
    program.grants = &grants;
    let runs = packaged.compare(&program, &[("", "0"), ("", "1"), ("", "2"), ("", "3")]);
    let related = runs
        .iter()
        .map(|run| !run.status.success() && !packaged::diagnostic(run)["related"].is_null());
    assert_eq!(related.collect::<Vec<_>>(), [true, false, false, false]);
}

/// A box that `?` or a loop forgets would stay to the end of the program. Each
/// has 16 KB here, and all of them together do not fit in memory.
#[test]
fn error_sets_leave_nothing_behind() {
    let source = "use std.seq as seq
pub type E ← Big(Seq Int) | In(E)
pub type F ← Other(Int)
e(n) : Int → Result Int E ← if quotient(n, 3) × 3 = n then Ok(n) else Err(In(Big(seq.range(n, n + 2000))))
f(n) : Int → Result Int F ← if quotient(n, 2) × 2 = n then Ok(n) else Err(Other(n))
two(n) : Int → Result Int (ErrorSet (F, E)) ← Ok(e(n)? + f(n)?)
size(r) : Result Int (ErrorSet (F, E)) → Int ←
  match r
    Err(In(Big(xs))) → length(xs)
    Err(In(_)) → 1
    _ → 0
main(n) : Int → Int ←
  (total, last) ← fold(((s, last), i) ↦ (s + size(last) + size(two(i)), two(i)), (0, two(0)), seq.range(0, n))
  total + size(last)
";
    let packaged = Packaged::new();
    packaged.compare(&packaged.program("few", source), &[("", "7")]);
    let program = packaged.program("many", source);
    for backend in packaged::backends() {
        let (built, binary) = packaged.build(&program, backend);
        assert!(built.status.success(), "{backend}: {built:?}");
        let mut command = Command::new("sh");
        command.args(["-c", "ulimit -v 200000 && exec timeout 120 \"$0\" -"]);
        let output = call(command.arg(&binary), "30000");
        assert!(output.status.success(), "{backend}: {output:?}");
        assert_eq!(text(&output.stdout), "⟨result: 80000000⟩\n", "{backend}");
    }
}

/// Each of these runs in the interpreter. A build names what is missing.
#[test]
fn unsupported_uses_are_refused_by_name() {
    let packaged = Packaged::new();
    let cases: [(&str, &str, &str, &str); 1] = [
        // Its instances never end, and each is twice as large as the last.
        (
            "grows",
            "pub opaque type Nest[a] ← Flat(Type a) | Deep(Nest[(Type a, Type a)])
main(n) : Int → Int ←
  t : Nest[Int] ← Flat(n)
  match t
    Flat(x) → x
    Deep(_) → 0
",
            "constructor",
            "aggregate layout is too complex",
        ),
    ];
    each(&cases, |&(name, source, operation, why)| {
        let program = packaged.program(name, source);
        packaged.refuses(&program, ("", "3"), (operation, why));
    });
}

/// The printer recurses for the outer levels of a value and keeps what lies
/// deeper in a list. The text is the same on both sides of that limit, with
/// more text and other deep values before and after each one.
#[test]
fn text_does_not_depend_on_the_depth_of_a_value() {
    const DEPTHS: &[&str] = &["1", "7", "14", "15", "16", "17", "18", "33", "50"];
    matches(&[
        (
            "sequences",
            "use std.seq as seq
pub type J ← Null | Num(Int) | Arr(Seq J)
side(i) : Int → J ← Arr([Arr([Num(i)]), Arr([]), Null()])
main(n) : Int → (J, Int, J) ←
  t ← fold((l, i) ↦ Arr([side(i), l, Num(i), side(0 - i)]), Null(), seq.range(0, n))
  (t, n, Arr([t]))
",
            DEPTHS,
            9,
        ),
        (
            "boxes-maps-and-options",
            r#"use std.seq as seq
use std.collections as c
pub type J ← Null | Two(J, J) | Tab(Map String J) | Maybe(Option J) | Both(⟨a: Seq J ∥ b: Int⟩)
step(l, i) : J × Int → J ←
  k ← i - quotient(i, 4) × 4
  if k = 0 then Two(Two(Null(), Null()), l)
  else if k = 1 then Tab(c.mapFromEntries([("a", Null()), ("b", l), ("c", Tab(c.mapFromEntries([("d", Null())])))]))
  else if k = 2 then Maybe(Some(l))
  else Both(⟨a: [Null(), l, Two(l, Null())] ∥ b: i⟩)
main(n) : Int → (J, String) ←
  t ← fold((l, i) ↦ step(l, i), Null(), seq.range(0, if n > 18 then 18 else n))
  (t, f"{t} and {[t]}")
"#,
            DEPTHS,
            9,
        ),
        (
            "opaque",
            "use std.seq as seq
pub opaque type O ← Low | Up(Seq O)
main(n) : Int → Seq (O, Int) ← [(fold((l, i) ↦ Up([l, l]), Low(), seq.range(0, quotient(n, 5))), n)]
",
            DEPTHS,
            9,
        ),
    ]);
}

/// Neither making a value, nor writing or releasing it, needs a stack that
/// grows with its depth.
#[test]
fn deep_values_fit_in_a_small_stack() {
    let packaged = Packaged::new();
    let list = "use std.seq as seq\npub type L ← End | Cons(Int, L)\nlist(n) : Int → L ← fold((l, i) ↦ Cons(i, l), End(), seq.range(0, n))\n";
    let first = "main(n) : Int → Int ←\n  match list(n)\n    End() → 0\n    Cons(v, _) → v\n";
    let left = "use std.seq as seq\npub type J ← Null | Arr(Seq J) | Two(J, J)\nmain(n) : Int → J ← fold((l, i) ↦ Two(Arr([l]), Null()), Null(), seq.range(0, n))\n";
    let run = |name: &str, source: String, n: usize, expected: String| {
        let program = packaged.program(name, &source);
        for backend in packaged::backends() {
            let (built, binary) = packaged.build(&program, backend);
            assert!(built.status.success(), "{name} {backend}: {built:?}");
            let mut command = Command::new("sh");
            command.args(["-c", "ulimit -s 1024 && exec timeout 120 \"$0\" -"]);
            let output = call(command.arg(&binary), &n.to_string());
            assert!(
                output.status.success(),
                "{name} {backend}: {:?}",
                output.status
            );
            // Without the text, which has a megabyte.
            assert!(text(&output.stdout) == expected, "{name} {backend}");
        }
    };
    let million = 1_000_000;
    run(
        "made",
        format!("{list}{first}"),
        million,
        format!("⟨result: {}⟩\n", million - 1),
    );
    let n = 100_000;
    let items: String = (0..n).rev().map(|i| format!("Cons({i}, ")).collect();
    let expected = format!("⟨result: {items}End(){}⟩\n", ")".repeat(n));
    run(
        "printed",
        format!("{list}main(n) : Int → L ← list(n)\n"),
        n,
        expected,
    );
    let expected = format!(
        "⟨result: {}Null(){}⟩\n",
        "Two(Arr([".repeat(n),
        "]), Null())".repeat(n)
    );
    run("left", left.into(), n, expected);
    // Equality, and a hash, from the last field and from the first.
    let ask = "main(n) : Int → (Bool, Bool, Int, Bool) ← (make(n, 0) = make(n, 0), make(n, 0) = make(n, 1), length(distinct([make(n, 0), make(n, 1), make(n, 0)])), c.containsKey(make(n, 1), c.setFromItems([make(n, 0), make(n, 1)])))\n";
    for (name, case, step, end) in [
        ("compared", "Cons(Int, L)", "Cons(i, l)", "Cons(end, End())"),
        (
            "compared-first",
            "Cons(L, Int)",
            "Cons(l, i)",
            "Cons(End(), end)",
        ),
    ] {
        let source = format!(
            "use std.seq as seq\nuse std.collections as c\npub type L ← End | {case}\nmake(n, end) : Int × Int → L ← fold((l, i) ↦ {step}, {end}, seq.range(0, n))\n{ask}"
        );
        run(
            name,
            source,
            million,
            "⟨result: (true, false, 2, true)⟩\n".into(),
        );
    }
    // Types that contain themselves only in a Seq or a Map.
    let source = format!(
        "use std.seq as seq\nuse std.collections as c\npub type J ← Num(Int) | Arr(Seq J)\nmake(n, end) : Int × Int → J ← fold((l, i) ↦ Arr([l, Num(i)]), Num(end), seq.range(0, n))\n{ask}"
    );
    run(
        "compared-below",
        source,
        million,
        "⟨result: (true, false, 2, true)⟩\n".into(),
    );
    let below = "use std.seq as seq\npub type J ← Null | Arr(Seq J)\nmain(n) : Int → J ← fold((l, i) ↦ Arr([l]), Null(), seq.range(0, n))\n";
    let expected = format!("⟨result: {}Null(){}⟩\n", "Arr([".repeat(n), "])".repeat(n));
    run("below", below.into(), n, expected);
    let hidden = "use std.seq as seq\npub opaque type O ← Low | Up(Seq O)\nmain(n) : Int → O ← fold((l, i) ↦ Up([l]), Low(), seq.range(0, n))\n";
    run(
        "hidden",
        hidden.into(),
        million,
        "⟨result: <opaque O>⟩\n".into(),
    );
    let maps = "use std.seq as seq
use std.collections as c
pub type J ← Null | Num(Int) | Obj(Map String J)
down(v) : J → J ←
  match v
    Obj(m) → c.mapGet(\"k\", m)
    _ → v
main(n) : Int → (J, Int, Bool) ←
  t ← fold((l, i) ↦ Obj(c.mapFromEntries([(\"k\", l), (\"i\", Num(i))])), Num(7), seq.range(0, n))
  copies ← map(i ↦ (i, t, [t]), seq.range(0, n))
  (fold((v, i) ↦ down(v), t, seq.range(0, n)), length(copies), down(t) = down(copies[n - 1].1))
";
    let expected = "⟨result: (Num(7), 1000000, true)⟩\n".into();
    run("maps", maps.into(), million, expected);
    let tasks = "use std.seq as seq
use std.task as task
pub type J ← Null | Num(Int) | Arr(Seq J)
make(n) : Int → J ← fold((l, i) ↦ Arr([Num(i), l]), Null(), seq.range(0, n))
run(n, unit) ←
  ch ← task.channel(2, Null())
  v ← make(n)
  _ ← discard(task.send(ch.sender, v))
  child ← task.spawn(unit ↦ Arr([v]), [])
  got ← task.receive(ch.receiver)
  (got = Some(v), task.join(child) = Some(Arr([make(n)])))
main(n) : Int → (Bool, Bool) ← task.scope(run(n))
";
    let expected = "⟨result: (true, true)⟩\n".into();
    run("tasks", tasks.into(), million, expected);
}
