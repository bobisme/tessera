//! Table keys that are not one Int, Rune or String, in packaged native programs
//! (bn-11b26, bn-16eq3).
#![cfg(all(
    feature = "native-cranelift",
    target_os = "linux",
    target_env = "gnu",
    target_arch = "x86_64"
))]

#[path = "support/packaged.rs"]
mod packaged;

use packaged::{Packaged, each};

const USE: &str = "use std.collections as c
use std.table as table
use std.math (remainder)
use std.seq (append, range)
inner(a, b) ← table.withRows(a, l ↦ table.withRows(b, r ↦ table.innerJoin(l, r, m ↦ table.values(m))))
outer(a, b) ← table.withRows(a, l ↦ table.withRows(b, r ↦ table.leftJoin(l, r, m ↦ table.values(m))))
";

/// `(name, source, inputs)`. Every run succeeds.
type Case = (&'static str, &'static str, &'static [&'static str]);

fn matches(cases: &[Case]) {
    let packaged = Packaged::new();
    each(cases, |&(name, source, inputs)| {
        let program = packaged.program(name, &format!("{USE}{source}"));
        let cases: Vec<_> = inputs.iter().map(|input| ("", *input)).collect();
        let runs = packaged.compare(&program, &cases);
        assert!(
            runs.iter().all(|run| run.status.success()),
            "{name}: {runs:?}"
        );
    });
}

/// The first and last values of a key stay as in `run`, for each operation.
#[test]
fn tables_with_tuple_keys_follow_run() {
    matches(&[
        (
            "changes",
            "main(xs) : Seq (String, Int) → (Set (String, Int), Seq (String, Int), Seq (String, Int), Map (String, Int) Int, Bool, Map (Int, String) String, Map (Int, String) String, String, Set (String, Int), Set (String, Int), Bool, Map (Int, String) (Seq String)) ←
  s ← c.setFromItems(xs)
  m ← c.mapFromEntries(map(x ↦ ((x.1, x.0), x.0), xs))
  m2 ← c.mapInsert((7, \"q\"), \"new\", m)
  m3 ← c.mapRemove((1, \"a\"), m2)
  groups ← c.multimapFromEntries(map(x ↦ ((x.1, x.0), x.0), xs))
  (s, c.setItems(s), distinct(xs), c.frequencies(xs), c.containsKey((\"a\", 1), s), m2, m3, c.mapGet((7, \"q\"), m2), c.setInsert((\"z\", 0), s), c.setRemove((\"a\", 1), s), s = c.setFromItems(distinct(xs)), groups)
",
            &[
                r#"[[["a",1],["b",2],["a",1],["",2],["a",2]]]"#,
                r#"[[["q",7],["1",1],["",11]]]"#,
                "[[]]",
            ],
        ),
        (
            "arguments",
            "main(m, n) : Map (String, Int) (Seq Int) × Int → (Map (String, Int) (Seq Int), Seq ((String, Int), Seq Int), Map Int (Map (String, Int) (Seq Int)), Bool, Int) ←
  k ← (\"k\", n)
  m1 ← c.mapInsert(k, [n], m)
  m2 ← fold((t, i) ↦ c.mapInsert(k, append(c.mapGet(k, t), [i]), t), m1, [1, 2, 3])
  nested ← c.mapFromEntries([(1, m), (2, m2)])
  (m2, c.mapEntries(m2), nested, c.mapGet(2, nested) = m2, fold((a, e) ↦ a + length(e.1) + e.0.1, 0, c.mapEntries(m2)))
",
            &[
                r#"[[[["k",3],[5]],[["k",4],[]],[["k",3],[8,9]],[["",3],[1]]],3]"#,
                "[[],0]",
            ],
        ),
        // Both have the lanes Int, Int and Int, and differ in the key alone. The
        // first, the last and the other values of a key are different.
        (
            "ends",
            "main(xs) : Seq (Int, Int, Int) → (Set (Int, Int, Int), Map Int (Int, Int), Map (Int, Int) Int, Seq (Int, Int, Int)) ←
  (c.setFromItems(xs), c.mapFromEntries(map(x ↦ (x.0, (x.1, x.2)), xs)), c.mapFromEntries(map(x ↦ ((x.0, x.1), x.2), xs)), c.setItems(c.setFromItems(xs)))
",
            &["[[[1,2,3],[1,2,4],[1,3,3],[1,2,3],[1,2,5],[2,2,3]]]", "[[]]"],
        ),
        (
            "joins",
            "main(a, b) : Seq ((String, Bool), Int) × Seq ((String, Bool), String) → (Seq ((String, Bool), Int, String), Seq ((String, Bool), Int, Option String), Seq (Bool, Int, Int)) ←
  flags ← map(p ↦ (p.0.1, p.1), a)
  (inner(a, b), outer(a, b), inner(flags, flags))
",
            &[
                r#"[[[["a",true],1],[["a",false],2],[["",true],3],[["a",true],4]],[[["a",true],"x"],[["",false],"y"],[["a",true],""]]]"#,
                r#"[[[["a",true],1]],[]]"#,
                "[[],[]]",
            ],
        ),
    ]);
}

/// Keys of every other type: Bool, Bytes, sequences, records and variants. The
/// lanes of a case that is not selected take no part.
#[test]
fn keys_of_every_type_follow_run() {
    matches(&[
        (
            "types",
            "type Color ← Red | Green | Mix(Int, String)
pick(n) : Int → Color ← if n = 0 then Red() else if n = 1 then Green() else Mix(n, f\"m{n}\")
again(n) : Int → Color ← match pick(n + 1)
  Mix(k, s) → if k = 2 then Green() else Mix(k - 1, f\"m{n}\")
  Green → Red()
  Red → Red()
ints(x) : Int → Seq Int ← map(y ↦ x + y, range(0, remainder(x, 3) + 1))
strs(x) : Int → Seq String ← map(y ↦ f\"{x}é\", range(0, remainder(x, 3)))
main(xs) : Seq Int → (Map Bool Int, Seq Bool, Map Color Int, Seq Bool, Map (Seq Int) (Seq Int), Map Bytes Int, Map (Seq String) Int, Set Bool, Map ⟨a: Bytes ∥ b: Seq Int⟩ Int, Set (Int, Color)) ←
  flags ← map(x ↦ x > 1, xs)
  colors ← fold((m, x) ↦ c.mapInsert(pick(x), x, m), c.mapFromEntries([(Red(), 9)]), xs)
  bytes ← fold((m, x) ↦ c.mapInsert(encodeUtf8(f\"b{x}\"), x, m), c.mapFromEntries([(encodeUtf8(\"\"), 9)]), xs)
  (c.frequencies(flags), distinct(flags), colors, map(x ↦ c.containsKey(again(x), colors), xs), c.multimapFromEntries(map(x ↦ (ints(x), x), xs)), bytes, c.frequencies(map(x ↦ strs(x), xs)), c.setFromItems(flags), c.frequencies(map(x ↦ ⟨a: encodeUtf8(f\"{x}\") ∥ b: ints(x)⟩, xs)), c.setFromItems(map(x ↦ (x, again(x)), xs)))
"
            ,
            &["[[1,2,3,1,0,3]]", "[[0]]", "[[]]"],
        ),
    ]);
}

/// Enough keys that the index grows, and prefixes that a hash of the bytes
/// alone would confuse.
#[test]
fn many_keys_and_split_texts_stay_apart() {
    matches(&[(
        "many",
        "main(n) : Int → (Int, Int, Int, Bool, Seq Bool) ←
  keys ← map(i ↦ (remainder(i, 97), f\"{remainder(i, 89)}\"), range(0, n))
  t ← fold((m, k) ↦ c.mapInsert(k, k.0, m), c.mapFromEntries([((0, \"x\"), 1)]), keys)
  u ← fold((m, k) ↦ c.mapRemove(k, m), t, keys)
  pairs ← [(\"ab\", \"c\"), (\"a\", \"bc\"), (\"\", \"abc\"), (\"abc\", \"\")]
  s ← c.setFromItems([(\"ab\", \"c\"), (\"abc\", \"\")])
  (length(t), length(distinct(keys)), length(u), t = c.mapFromEntries(reverse(c.mapEntries(t))), map(p ↦ c.containsKey(p, s), pairs))
",
        &["[0]", "[1]", "[20000]"],
    )]);
}
