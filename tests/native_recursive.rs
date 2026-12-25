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

/// Each of these runs in the interpreter. A build names what is missing.
#[test]
fn unsupported_uses_are_refused_by_name() {
    const KEYS: &str =
        "values of a recursive type cannot be compared or used as keys yet (bn-11b26)";
    const TASKS: &str = "tasks cannot exchange values of a recursive type yet (bn-25fu4)";
    const ERRORS: &str = "a recursive error cannot be passed into an error set yet (bn-23smp)";
    let packaged = Packaged::new();
    let cases: [(&str, &str, &str, &str); 15] = [
        (
            "equality",
            "use std.seq as seq
pub type Tree ← Leaf | Node(Tree, Int, Tree)
main(n) : Int → (Bool, Bool) ← (Node(Leaf(), n, Leaf()) = Node(Leaf(), 3, Leaf()), Leaf() ≠ Leaf())
",
            "equality",
            KEYS,
        ),
        (
            "equality-below",
            "use std.seq as seq
pub type Tree ← Leaf | Node(Tree, Int, Tree)
main(n) : Int → Bool ← [(n, Some(Leaf()))] = [(n, Some(Node(Leaf(), n, Leaf())))]
",
            "equality",
            KEYS,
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
            "equality",
            KEYS,
        ),
        (
            "distinct",
            "use std.seq as seq
pub type Tree ← Leaf | Node(Tree, Int, Tree)
main(n) : Int → Seq Tree ← distinct([Leaf(), Node(Leaf(), n, Leaf()), Leaf()])
",
            "distinct",
            KEYS,
        ),
        (
            "map-key",
            "use std.seq as seq
pub type Tree ← Leaf | Node(Tree, Int, Tree)
use std.collections as c
main(n) : Int → Int ← length(c.mapFromEntries([(Leaf(), n), (Node(Leaf(), n, Leaf()), n)]))
",
            "mapFromEntries",
            KEYS,
        ),
        (
            "error-set-matched",
            "pub type E ← Bad(Int) | In(E)
pub type F ← Other(Int)
a(n) : Int → Result Int E ← if n > 2 then Ok(n) else Err(In(Bad(n)))
b(n) : Int → Result Int F ← if n > 1 then Ok(n) else Err(Other(n))
both(n) : Int → Result Int (ErrorSet (E, F)) ← Ok(b(n)? + a(n)?)
main(n) : Int → Int ←
  match both(n)
    Ok(v) → v
    Err(In(Bad(v))) → 1000 + v
    Err(In(_)) → 1500
    Err(Bad(v)) → 2000 + v
    Err(Other(v)) → 3000 + v
",
            "type ascription",
            ERRORS,
        ),
        (
            "task-result",
            "use std.task as task
use std.seq as seq
pub type Tree ← Leaf | Node(Tree, Int, Tree)
run(n, unit) ←
  child ← task.spawn(unit ↦ Node(Leaf(), n, Leaf()), [])
  task.join(child)
main(n) : Int → Option Tree ← task.scope(run(n))
",
            "spawn",
            TASKS,
        ),
        (
            "task-capture",
            "use std.task as task
use std.seq as seq
pub type Tree ← Leaf | Node(Tree, Int, Tree)
value(t) : Tree → Int ←
  match t
    Leaf() → 0
    Node(_, v, _) → v
run(n, unit) ←
  tree ← Node(Leaf(), n, Leaf())
  child ← task.spawn(unit ↦ value(tree), [])
  (task.join(child), tree)
main(n) : Int → (Option Int, Tree) ← task.scope(run(n))
",
            "spawn",
            TASKS,
        ),
        (
            "channel",
            "use std.task as task
use std.seq as seq
pub type Tree ← Leaf | Node(Tree, Int, Tree)
run(n, unit) ←
  c ← task.channel(2, Leaf())
  _ ← task.send(c.sender, Node(Leaf(), n, Leaf()))
  task.receive(c.receiver)
main(n) : Int → Option Tree ← task.scope(run(n))
",
            "send",
            TASKS,
        ),
        (
            "seq-of-boxes-to-a-task",
            "use std.task as task
use std.seq as seq
pub type Tree ← Leaf | Node(Tree, Int, Tree)
run(n, unit) ←
  all ← [Leaf(), Node(Leaf(), n, Leaf())]
  child ← task.spawn(unit ↦ length(all), [])
  task.join(child)
main(n) : Int → Option Int ← task.scope(run(n))
",
            "spawn",
            TASKS,
        ),
        (
            "equal-tables",
            "use std.collections as c
pub type T ← Leaf | Node(T, Int, T)
main(n) : Int → Bool ← c.mapFromEntries([(1, Leaf())]) = c.mapFromEntries([(n, Leaf())])
",
            "equality",
            KEYS,
        ),
        (
            "distinct-below",
            "use std.collections as c
pub type T ← Leaf | Node(T, Int, T)
main(n) : Int → Int ← length(distinct([[Node(Leaf(), n, Leaf())], []]))
",
            "distinct",
            KEYS,
        ),
        (
            "key-below",
            "use std.collections as c
pub type T ← Leaf | Node(T, Int, T)
main(n) : Int → Int ← length(setFromItems([(n, [Leaf()])]))
",
            "setFromItems",
            KEYS,
        ),
        (
            "group-below",
            "use std.collections as c
pub type T ← Leaf | Node(T, Int, T)
main(n) : Int → Int ← length(c.groupBy(t ↦ [t], [Leaf(), Node(Leaf(), n, Leaf())]))
",
            "groupEntries",
            KEYS,
        ),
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
}
