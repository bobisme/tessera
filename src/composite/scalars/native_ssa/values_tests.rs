//! Variants, Result and Option through the private word ABI: every published
//! payload is an independent owner, and a failure or refused allocation at any
//! point releases each payload that was live.
use super::rows::tests::compare_in;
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
