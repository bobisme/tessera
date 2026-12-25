//! Variants, Result and Option through the private word ABI: every published
//! payload is an independent owner, and a failure or refused allocation at any
//! point releases each payload that was live.
use super::rows::tests::{compare_in, compare_linked, link};
use serde_json::{Value, json};

const TYPES: &str =
    "use std.text as text\ntype T ← Text(String) | Both(String, String) | Num(Int) | Hollow\n";

fn compare(
    body: &str,
    params: &[&str],
    layout: &[(&'static str, &'static str)],
    end: &str,
    cases: &[Value],
) {
    compare_in(true, &format!("{TYPES}{body}"), params, layout, end, cases);
}

#[test]
fn variant_payloads_move_or_copy_at_every_join() {
    compare(
        "pick(x, s) : Int × String → T ←
  held ← f\"{s}{x}\"
  if x = 0 then Text(s) else if x = 1 then Both(held, held) else if x = 2 then Num(length(held)) else Hollow()
show(t) : T → (String, Option String) ← match t
  Text(a) if length(a) > 2 → (f\"long {a}\", Some(a))
  Text(a) → (a, None())
  Both(a, b) → (a, Some(f\"{b}.\"))
  Num(n) → (digits(6, n - 2), None())
  Hollow → (\"\", Some(\"\"))
digits(a, b) : Int × Int → String ←
  q ← quotient(a, b)
  f\"{q}\"
main(x, s) : Int × String → (String, Option String) ← show(pick(x, s))
",
        &["Int", "String"],
        &[("⟨result: (", "String"), (", ", "?String")],
        ")⟩",
        &[
            json!([0, "é"]),
            json!([0, "é🦀λ"]),
            json!([0, ""]),
            json!([2, "a"]),
            json!([2, "ab"]),
            json!([3, "x"]),
            json!([1, "é"]),
        ],
    );
}

#[test]
fn early_result_exits_release_the_owners_in_scope() {
    compare(
        "step(x, s) : Int × String → Result String T ←
  if x < 0 then Err(Both(f\"{s}<\", s)) else if x > 9 then Err(Num(x)) else Ok(divide(x, f\"{s}:\"))
divide(x, s) : Int × String → String ←
  q ← quotient(12, x)
  f\"{s}{q}\"
both(a, b, s) : Int × Int × String → Result String T ←
  p ← step(a, s)?
  q ← step(b, p)?
  Ok(f\"{p}|{q}\")
main(a, b, s) : Int × Int × String → (Option String, Option String, Int) ← match both(a, b, s)
  Ok(v) → (Some(v), None(), 0)
  Err(Both(l, r)) → (Some(l), Some(r), 1)
  Err(Num(n)) → (None(), None(), n)
  Err(_) → (None(), None(), -1)
",
        &["Int", "Int", "String"],
        &[("⟨result: (", "?String"), (", ", "?String"), (", ", "Int")],
        ")⟩",
        &[
            json!([-1, 1, "é"]),
            json!([1, -1, "é"]),
            json!([10, 1, ""]),
            json!([1, 10, "s"]),
            json!([1, 0, "s"]),
            json!([0, 1, ""]),
            json!([3, 4, "🦀"]),
        ],
    );
}

#[test]
fn loop_states_hold_one_owner_for_each_live_payload() {
    compare(
        "next(t, w) : T × String → T ← match t
  Hollow → Text(w)
  Text(s) → Both(s, f\"{s}{w}\")
  Both(a, b) if length(a) = length(b) → Num(quotient(4, length(a) - 1))
  Both(a, b) → Both(b, a)
  Num(n) → Num(n + 1)
add(s, w) : String × String → Result String T ← if w = \"stop\" then Err(Text(s)) else Ok(f\"{s}{w}\")
main(ws) : Seq String → (String, Option String, String) ←
  t ← fold(next, Hollow(), ws)
  r ← tryFold(add, \"^\", ws)
  e ← foldWhile((s, w) ↦ if length(s) > 3 then Stop(f\"{s}!\") else Continue(f\"{w}{s}\"), \"-\", ws)
  a ← match t
    Text(s) → s
    Both(a, b) → f\"{a}/{b}\"
    Num(n) → f\"{n}\"
    Hollow → \"none\"
  b ← match r
    Ok(s) → Some(s)
    Err(Text(s)) if length(s) > 2 → Some(f\"at {s}\")
    Err(_) → None()
  (a, b, e)
",
        &["Seq String"],
        &[
            ("⟨result: (", "String"),
            (", ", "?String"),
            (", ", "String"),
        ],
        ")⟩",
        &[
            json!([[]]),
            json!([["é"]]),
            json!([["stop"]]),
            json!([["a", "", "b"]]),
            json!([["a", "bc", "stop", "d"]]),
            json!([["", "", "x"]]),
            json!([["é", "🦀", "abc", "d", "ef"]]),
        ],
    );
}

#[test]
fn fallbacks_mapped_errors_and_views_stay_owned() {
    compare(
        "parse(s) : String → Result String Int ← if length(s) > 3 then Err(length(s)) else Ok(text.trim(f\" {s} \"))
main(o, k) : String × Int → (String, Option String, Option (Seq Int)) ←
  held ← f\"{o}?\"
  kept ← if k > 0 then Some(o) else None()
  a ← kept → getOr(held)
  r ← parse(o) → mapErr(n ↦ f\"{n}{o}\")
  b ← match r
    Ok(v) if k > 1 → None()
    Ok(v) → Some(v)
    Err(e) → Some(e)
  xs ← [k, quotient(9, k - 5)]
  (a, b, if k > 0 then Some(xs) else None())
",
        &["String", "Int"],
        &[
            ("⟨result: (", "String"),
            (", ", "?String"),
            (", ", "?Seq Int"),
        ],
        ")⟩",
        &[
            json!(["", 0]),
            json!([" é ", 1]),
            json!(["abcd", 0]),
            json!(["a", 5]),
            json!(["ab", 2]),
            json!(["abcd", 1]),
        ],
    );
}

#[test]
fn entries_that_share_a_table_block_stay_ordered_and_owned() {
    compare(
        "use std.collections as c
type R ← Rows(Seq (String, Int)) | Table(Map String Int) | Words(Seq Int)
hold(m, k) : Map String Int × Int → R ←
  if k = 0 then Rows(c.mapEntries(m)) else if k = 1 then Table(m) else Words([k, k])
main(a, b, k) : Map String Int × Map String Int × Int → (Bool, Bool, Int, String) ←
  x ← hold(a, k)
  y ← hold(b, k)
  n ← match (x, Some(c.mapEntries(b)))
    (Rows(l), Some(r)) if l = r → quotient(6, length(l) - 1)
    (Table(l), Some(r)) if l = c.mapFromEntries(r) → length(r)
    (_, r) → if r = Some(c.mapEntries(a)) then 7 else 8
  z ← fold((s, i) ↦ if s = y then x else y, x, [1, 2, 3])
  t ← match z
    Rows(l) → c.serializeSorted(c.mapInsert(\"z\", n, c.mapFromEntries(l)))
    Table(l) → c.serializeSorted(l)
    Words(l) → c.serializeSorted(c.setFromItems(l))
  (x = y, c.mapEntries(a) = c.mapEntries(b), n, t)
",
        &["Map String Int", "Map String Int", "Int"],
        &[
            ("⟨result: (", "Bool"),
            (", ", "Bool"),
            (", ", "Int"),
            (", ", "String"),
        ],
        ")⟩",
        &[0, 1, 2]
            .into_iter()
            .flat_map(|k| {
                [
                    json!([[], [], k]),
                    json!([[["é", 1]], [["é", 1]], k]),
                    json!([[["é", 1], ["", 2]], [["", 2], ["é", 1]], k]),
                    json!([[["é", 1], ["", 2]], [["é", 1], ["", 2]], k]),
                    json!([[["é", 1], ["", 2]], [["é", 1]], k]),
                ]
            })
            .collect::<Vec<_>>(),
    );
}

#[test]
fn each_segment_starts_from_the_seed_and_ends_with_its_owners() {
    // Only `std.segmented` may name these operations, and it never passes
    // offsets that they refuse. So a linked program is given them here.
    let dir = tempfile::tempdir().unwrap();
    let mut linked = link(
        dir.path(),
        "main(o, xs, k) : Seq Int × Seq String × Int → (Seq String, Seq String, String) ←
  seed ← f\"{k}é\"
  last ← scan((s, x) ↦ f\"{s}{x}\", seed, xs)
  every ← scan((s, x) ↦ if length(x) = 1 then f\"{quotient(k, length(s) - 2)}{x}\" else s, seed, xs)
  (last, every, seed)
",
    );
    for (from, to) in [
        ("last ← scan(", "last ← reduceSegments("),
        ("every ← scan(", "every ← scanSegments("),
        ("seed, xs)", "seed, o, xs)"),
    ] {
        assert!(linked.source.contains(from), "{}", linked.source);
        linked.source = linked.source.replace(from, to);
    }
    let cases = [
        json!([[0, 2, 2, 3], ["ab", "", "é🦀"], 7]),
        json!([[0, 0, 3, 3], ["ab", "x", "yy"], 10]),
        // The offsets are checked before any step, also if there are none.
        json!([[], [], 7]),
        json!([[], ["x"], 7]),
        json!([[1, 1], ["x"], 7]),
        json!([[0, 2], ["x"], 7]),
        json!([[0, 1], ["x", "y"], 7]),
        json!([[0, 2, 1, 2], ["x", "y"], 7]),
        json!([[-1, 1], ["x"], 7]),
        // The first step divides by zero.
        json!([[0, 1], ["x"], 7]),
        json!([[0], [], 7]),
        json!([[0, 0, 0], [], 7]),
        json!([[0, 1, 1, 3], ["ab", "", "é🦀"], 12]),
    ];
    let layout = &[
        ("⟨result: (", "Seq String"),
        (", ", "Seq String"),
        (", ", "String"),
    ];
    let params = ["Seq Int", "Seq String", "Int"];
    compare_linked(true, dir.path(), &linked, &params, layout, ")⟩", &cases);
}

/// The rows of a join own copies of both sides, which are released once after
/// every refused allocation.
#[test]
fn joined_rows_are_released_after_every_refusal() {
    let program = "use std.table as table
labels(n) : Int → Seq String ← [f\"label {n} on the heap\", \"\"]
main(names, ids, n) : Seq (String, Int) × Seq (String, Int) × Int → ⟨a: Seq String ∥ b: Seq Int ∥ c: Seq Int ∥ d: Seq String ∥ e: Int⟩ ←
  tagged ← map(p ↦ (p.0, labels(p.1)), ids)
  last ← table.withRows(names, l ↦ table.withRows(tagged, r ↦ table.innerJoin(l, r, m ↦ map(row ↦ row.2[0], table.values(m)))))
  kept ← table.withRows(names, l ↦ table.withRows(ids, r ↦ table.leftJoin(l, r, m ↦ table.values(m))))
  numbers ← map(p ↦ (p.1, length(p.0)), ids)
  both ← table.withRows(numbers, l ↦ table.innerJoin(l, l, m ↦ map(row ↦ row.1 + row.2, table.values(m))))
  ⟨a: map(row ↦ row.0, kept) ∥ b: map(row ↦ getOr(row.2, -1), kept) ∥ c: both ∥ d: last ∥ e: quotient(6, n)⟩
";
    compare_in(
        true,
        program,
        &["Seq (String, Int)", "Seq (String, Int)", "Int"],
        &[
            ("⟨a: ", "Seq String"),
            (", b: ", "Seq Int"),
            (", c: ", "Seq Int"),
            (", d: ", "Seq String"),
            (", e: ", "Int"),
        ],
        "⟩",
        &[
            json!([[], [], 1]),
            json!([[["a", 1]], [], 1]),
            json!([[], [["a", 1]], 1]),
            json!([[["a", 1], ["é", 2]], [["é", 3], ["a", 4], ["é", 3]], 0]),
            json!([
                [["a", 1], ["é", 2], ["", 5], ["a", 6]],
                [["é", 3], ["a", 4], ["é", 3], ["b", 9]],
                2
            ]),
        ],
    );
}

/// The same for keys that hold boxes and sequences, deep enough that a lookup
/// needs memory too.
#[test]
fn recursive_keys_are_released_after_every_refusal() {
    let program = "use std.collections as c
use std.seq as seq
use std.table as table
type T ← Leaf(String) | Node(T, Seq T, Int)
make(s, n) : String × Int → T ← fold((t, i) ↦ Node(t, [Leaf(s)], i), Leaf(s), seq.range(0, n))
main(names, n) : Seq String × Int → ⟨a: Int ∥ b: Seq Int ∥ c: Seq Int ∥ d: Bool ∥ e: Int⟩ ←
  keys ← map(s ↦ make(s, n), names)
  entries ← map(k ↦ (k, [n, 1]), keys)
  t ← c.mapInsert(make(\"new\", n), [n, 2], c.mapFromEntries(entries))
  u ← c.mapRemove(make(\"a\", n), t)
  s ← c.setInsert([make(\"\", 1)], c.setFromItems(map(k ↦ [k], keys)))
  g ← c.multimapFromEntries(map(k ↦ (k, n), keys))
  counts ← c.frequencies(keys)
  joined ← table.withRows(entries, l ↦ table.innerJoin(l, l, m ↦ map(row ↦ row.2[0], table.values(m))))
  first ← distinct(keys)
  nested ← c.mapFromEntries([(1, t), (2, u)])
  ⟨a: length(c.mapGet(make(\"new\", n), t)) + length(s) ∥ b: map(e ↦ e.1 + length(c.mapGet(e.0, g)), c.mapEntries(counts)) ∥ c: joined ∥ d: map(s ↦ make(s, n), names) = keys and make(\"a\", n) ≠ make(\"b\", n) or nested = c.mapInsert(2, t, nested) ∥ e: length(u) + length(first)⟩
";
    compare_in(
        true,
        program,
        &["Seq String", "Int"],
        &[
            ("⟨a: ", "Int"),
            (", b: ", "Seq Int"),
            (", c: ", "Seq Int"),
            (", d: ", "Bool"),
            (", e: ", "Int"),
        ],
        "⟩",
        &[
            json!([[], 1]),
            json!([["a"], 18]),
            json!([["a", "é", "a", ""], 18]),
        ],
    );
}

/// The compiler and the runtime agree on the depth from which a comparison needs
/// memory, also for a type that is not recursive.
#[test]
fn deeply_nested_types_report_a_refused_comparison() {
    for depth in [15, 16, 17] {
        let mut body = String::from("  v1 ← [[s], [], [s]]\n");
        for level in 2..=depth {
            body += &format!("  v{level} ← [v{}, []]\n", level - 1);
        }
        let program = format!(
            "use std.collections as c\nmake(s) ←\n{body}  v{depth}\nmain(s, t) : String × String → ⟨a: Bool ∥ b: Bool ∥ c: Bool⟩ ← ⟨a: make(s) = make(t) ∥ b: c.containsKey(make(t), c.setFromItems([make(s)])) ∥ c: c.mapFromEntries([(1, make(s))]) = c.mapFromEntries([(1, make(t))])⟩\n"
        );
        compare_in(
            true,
            &program,
            &["String", "String"],
            &[("⟨a: ", "Bool"), (", b: ", "Bool"), (", c: ", "Bool")],
            "⟩",
            &[json!(["a", "b"]), json!(["a", "a"])],
        );
    }
}

/// Tables, sets, groups and joins by a key of several lanes own copies of it,
/// which are released once after every refused allocation.
#[test]
fn composite_keys_are_released_after_every_refusal() {
    let program = "use std.collections as c
use std.table as table
type Key ← ⟨name: String ∥ parts: Seq String ∥ id: Int⟩
key(s, n) : String × Int → Key ← ⟨name: s ∥ parts: [s, \"on the heap\"] ∥ id: n⟩
labels(s) : String → Seq String ← [s, \"\"]
main(names, n) : Seq String × Int → ⟨a: Seq String ∥ b: Seq Int ∥ c: Seq String ∥ d: Seq String ∥ e: Int⟩ ←
  keys ← map(s ↦ key(s, n), names)
  entries ← map(k ↦ (k, labels(k.name)), keys)
  t ← c.mapInsert(key(\"new\", n), names, c.mapFromEntries(entries))
  u ← c.mapRemove(key(\"a\", n), t)
  s ← c.setInsert(key(\"\", 1), c.setFromItems(keys))
  g ← c.multimapFromEntries(map(k ↦ (k, k.id), keys))
  counts ← c.frequencies(keys)
  joined ← table.withRows(entries, l ↦ table.innerJoin(l, l, m ↦ map(row ↦ row.2[0], table.values(m))))
  first ← distinct(keys)
  ⟨a: c.mapGet(key(\"new\", n), t) ∥ b: map(e ↦ e.1 + length(c.mapGet(e.0, g)), c.mapEntries(counts)) ∥ c: joined ∥ d: map(k ↦ k.parts[0], c.setItems(s)) ∥ e: quotient(100 × length(u) + length(first), n)⟩
";
    compare_in(
        true,
        program,
        &["Seq String", "Int"],
        &[
            ("⟨a: ", "Seq String"),
            (", b: ", "Seq Int"),
            (", c: ", "Seq String"),
            (", d: ", "Seq String"),
            (", e: ", "Int"),
        ],
        "⟩",
        &[
            json!([[], 1]),
            json!([["a"], 0]),
            json!([["a", "é", "a", ""], 1]),
        ],
    );
}
