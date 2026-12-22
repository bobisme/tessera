//! Values that an update moves out of a map and back, compared with the
//! interpreter. Sizes lie on both sides of the one below which a value stays in
//! the arena of its map.
use super::{flat, fs, values};
use std::path::Path;

const HEAD: &str = "use std.collections as c
use std.seq as seq
nil() : () → Seq Int ← []
one(x) : Int → Seq Int ← [x]
";

const PROGRAMS: &[(&str, &str, &[&str])] = &[
    // A record with every kind of field. The failure falls after the sequence
    // was moved out and before its map gets it back.
    (
        "record",
        "type G ← ⟨name: String ∥ items: Seq Int ∥ words: Seq String ∥ inner: Map Int (Seq Int) ∥ n: Int⟩
word(s) : String → Seq String ← [s]
push(m, k, i, stop) : Map String G × String × Int × Int → Map String G ←
  g ← c.mapGet(k, m)
  items ← seq.append(g.items, one(i))
  last ← items[if i = stop then 0 - 1000 else 0]
  inner ← c.mapInsert(i, one(last), g.inner)
  c.mapInsert(k, ⟨g ∥ items: items ∥ words: seq.append(g.words, word(g.name)) ∥ inner: inner ∥ n: g.n + 1⟩, m)
main(n, k, stop) : Int × String × Int → Map String G ←
  start ← c.mapFromEntries([(\"a\", ⟨name: \"x\" ∥ items: one(7) ∥ words: word(\"w\") ∥ inner: c.mapFromEntries([(0, nil())]) ∥ n: 0⟩), (\"b\", ⟨name: \"\" ∥ items: nil() ∥ words: word(\"\") ∥ inner: c.mapFromEntries([(5, one(5))]) ∥ n: 1⟩)])
  iterate(s ↦ (push(s.0, k, s.1, stop), s.1 + 1), n, (start, 0)).0
",
        &["[0, \"a\", 9]", "[3, \"a\", 9]", "[150, \"a\", 200]", "[150, \"a\", 149]", "[150, \"b\", 70]", "[2, \"z\", 9]", "[3, \"a\", 0]"],
    ),
    // A map in a map, updated through both, under a new and an old key.
    (
        "inner",
        "type Inner ← Map Int (Seq Int)
empty() : () → Inner ← c.mapFromEntries([(9, nil())])
push(o, i, k) : Option Inner × Int × Int → Option Inner ←
  Some(c.mapUpdate(k, p ↦ Some(seq.append(getOr(p, nil()), one(i))), getOr(o, empty())))
main(n, k) : Int × Int → (Map Int Inner, Map Int Inner) ←
  a ← c.mapFromEntries([(1, c.mapFromEntries([(2, one(0))]))])
  b ← iterate(s ↦ (c.mapUpdate(k, o ↦ push(o, s.1, 2), s.0), s.1 + 1), n, (a, 0)).0
  d ← iterate(s ↦ (c.mapUpdate(1, o ↦ push(o, s.1, s.1), s.0), s.1 + 1), n, (b, 0)).0
  (b, d)
",
        &["0 1", "2 1", "200 1", "200 3"],
    ),
    // An update that removes its key.
    (
        "gone",
        "next(o, n) : Option (Seq Int) × Int → Option (Seq Int) ←
  s ← seq.append(getOr(o, nil()), one(n))
  if length(s) > n then None() else Some(s)
main(n, k) : Int × Int → (Map Int (Seq Int), Int) ←
  a ← c.mapFromEntries([(0, one(1)), (1, one(2)), (2, nil())])
  m ← iterate(m ↦ c.mapUpdate(k, o ↦ next(o, n), m), n + 2, a)
  (m, length(a))
",
        &["1 0", "5 1", "100 1", "100 2", "100 7", "70 0"],
    ),
    // A failed update returns the map from before it.
    (
        "err",
        "type M ← Map Int (Seq Int)
push(m, i, stop) : M × Int × Int → Result M M ←
  s ← seq.append(c.mapGet(0, m), one(i))
  if i = stop then Err(m) else Ok(c.mapInsert(0, s, m))
step(r, i, stop) : Result M M × Int × Int → Result M M ← match r
  Ok(m) → push(m, i, stop)
  Err(m) → Err(m)
main(n, stop) : Int × Int → Result M M ←
  a ← c.mapFromEntries([(0, one(1)), (1, one(2))])
  iterate(s ↦ (step(s.0, s.1, stop), s.1 + 1), n, (Ok(a), 0)).0
",
        &["0 0", "3 1", "150 200", "150 100"],
    ),
    // Texts, and texts in a sequence.
    (
        "text",
        "longer(x) : String → String ← f\"{x}é\"
shown(x) : Int → String ← f\"{x}\"
main(n, k) : Int × String → (Map String String, Map String (Seq String)) ←
  a ← c.mapFromEntries([(\"a\", \"x\"), (\"b\", \"\")])
  b ← c.mapFromEntries([(\"a\", [\"x\"]), (\"b\", [\"\"])])
  m ← iterate(m ↦ c.mapInsert(k, longer(c.mapGet(k, m)), m), n, a)
  s ← iterate(m ↦ c.mapInsert(k, seq.append(c.mapGet(k, m), [shown(length(c.mapGet(k, m)))]), m), n, b)
  (m, s)
",
        &["[0, \"a\"]", "[3, \"b\"]", "[300, \"a\"]", "[1, \"z\"]"],
    ),
    // A variant that holds maps of itself.
    (
        "tree",
        "type J ← Null | Num(Int) | Arr(Seq J) | Obj(Map String J)
single(x) : J → Seq J ← [x]
push(j, x) : J × J → J ← match j
  Null() → Arr(single(x))
  Num(n) → Arr([Num(n), x])
  Arr(xs) → Arr(seq.append(xs, single(x)))
  Obj(m) → Obj(c.mapInsert(\"k\", push1(c.mapGet(\"k\", m), x), m))
push1(j, x) : J × J → J ← match j
  Arr(xs) → Arr(seq.append(xs, single(x)))
  Null() → Arr(single(x))
  _ → j
deep(j, n) : J × Int → J ← iterate(a ↦ push(a, Obj(c.mapFromEntries([(\"k\", Num(n)), (\"z\", Null())]))), n, j)
main(n) : Int → (J, J, J, Map Int J) ←
  o ← Obj(c.mapFromEntries([(\"k\", Null()), (\"y\", Num(1))]))
  m ← iterate(m ↦ c.mapInsert(3, push(c.mapGet(3, m), Num(n)), m), n, c.mapFromEntries([(3, o), (4, o)]))
  (deep(Null(), n), deep(Num(2), n), deep(o, n), m)
",
        &["0", "1", "3", "90"],
    ),
    // One key under several names, and a value stored under another key.
    (
        "keys",
        "type K ← ⟨k: Int ∥ j: Int ∥ m: Map Int (Seq Int)⟩
grow(s) : K → K ←
  v ← seq.append(c.mapGet(s.k, s.m), one(s.j))
  ⟨s ∥ m: c.mapInsert(s.j, v, s.m)⟩
same(s) : K → K ← ⟨s ∥ m: c.mapInsert(s.k, seq.append(c.mapGet(s.k, s.m), one(length(c.mapGet(s.j, s.m)))), s.m)⟩
twice(s) : K → K ←
  v ← seq.append(c.mapGet(s.k, s.m), one(3))
  w ← c.mapInsert(s.k, v, s.m)
  ⟨s ∥ m: c.mapInsert(s.k, seq.append(c.mapGet(s.k, w), v), w)⟩
main(n, k, j) : Int × Int × Int → (K, K, K, K) ←
  a ← ⟨k: k ∥ j: j ∥ m: c.mapFromEntries([(0, one(1)), (1, one(2)), (2, iterate(s ↦ seq.append(s, one(4)), 100, nil()))])⟩
  (a, iterate(grow, n, a), iterate(same, n, a), iterate(twice, 3, a))
",
        &["3 0 0", "3 0 1", "80 1 1", "80 2 1", "80 1 2", "1 0 7", "1 7 0"],
    ),
    // Values that leave an arm or enter a loop before they are changed.
    (
        "branch",
        "type M ← Map Int (Seq Int)
f(m, i, n) : M × Int × Int → M ←
  v ← if i = 2 then c.mapGet(1, m) else c.mapGet(0, m)
  w ← seq.append(v, one(i))
  if i < n - 1 then c.mapInsert(0, w, m) else c.mapInsert(1, w, m)
g(m, i) : M × Int → M ←
  v ← c.mapGet(0, m)
  if i > 50 then c.mapInsert(0, seq.append(v, one(i)), m) else if i = 3 then m else c.mapInsert(0, seq.append(seq.append(v, one(i)), v), c.mapRemove(1, m))
h(m, i) : M × Int → M ←
  w ← fold((s, x) ↦ seq.append(s, one(x + i)), c.mapGet(0, m), [1, 2])
  c.mapInsert(0, w, m)
main(n) : Int → (M, M, M) ←
  a ← c.mapFromEntries([(0, one(1)), (1, one(2))])
  (iterate(s ↦ (f(s.0, s.1, n), s.1 + 1), n, (a, 0)).0, iterate(s ↦ (g(s.0, s.1), s.1 + 1), if n > 8 then 8 else n, (a, 0)).0, iterate(s ↦ (h(s.0, s.1), s.1 + 1), n, (a, 0)).0)
",
        &["0", "1", "4", "100"],
    ),
    // One field moves while others get a new value, whatever they held.
    (
        "fresh",
        "type G ← ⟨items: Seq Int ∥ tags: Map Int (Seq Int) ∥ rows: Seq (Seq Int)⟩
tag(i) : Int → Map Int (Seq Int) ← c.mapFromEntries([(i, one(i)), (i + 1, nil())])
row(i) : Int → Seq (Seq Int) ← [one(i), nil(), [i, i]]
push(m, k, i) : Map Int G × Int × Int → Map Int G ←
  g ← c.mapGet(k, m)
  c.mapInsert(k, ⟨items: seq.append(g.items, one(i)) ∥ tags: tag(i) ∥ rows: row(i)⟩, m)
main(n, keys) : Int × Int → Map Int G ←
  start ← iterate(s ↦ (c.mapInsert(s.1, ⟨items: nil() ∥ tags: tag(0) ∥ rows: row(0)⟩, s.0), s.1 + 1), keys, (c.mapFromEntries([(0, ⟨items: nil() ∥ tags: tag(0) ∥ rows: row(0)⟩)]), 0)).0
  iterate(s ↦ (push(s.0, s.1 - quotient(s.1, keys) × keys, s.1), s.1 + 1), n, (start, 0)).0
",
        &["0 1", "5 2", "200 1", "400 7"],
    ),
];

/// Appends, long and short values, removals, copies to another key and older
/// maps that are read again, in a random order.
const MIX: &str = "type M ← Map Int (Seq Int)
type S ← ⟨m: M ∥ old: M ∥ kept: Seq Int⟩
fill(s, k, n) : Seq Int × Int × Int → Seq Int ← iterate(s ↦ seq.append(s, one(k)), n, s)
grow(o, x) : Option (Seq Int) × Int → Option (Seq Int) ← Some(seq.append(getOr(o, nil()), one(x)))
more(o, k) : Option (Seq Int) × Int → Option (Seq Int) ← Some(fill(getOr(o, nil()), k, 70))
short(o) : Option (Seq Int) → Option (Seq Int) ← if length(getOr(o, nil())) > 60 then None() else o
step(s, x) : S × Int → S ←
  op ← quotient(x, 10)
  k ← x - op × 10
  has ← c.containsKey(k, s.m)
  if op = 0 then ⟨s ∥ m: c.mapUpdate(k, o ↦ grow(o, x), s.m)⟩ else if op = 1 then ⟨s ∥ m: c.mapUpdate(k, o ↦ more(o, k), s.m)⟩ else if op = 2 then ⟨s ∥ m: c.mapRemove(k, s.m)⟩ else if op = 3 then ⟨s ∥ old: s.m⟩ else if op = 4 then ⟨s ∥ m: c.mapInsert(k, one(k), s.m)⟩ else if op = 7 then ⟨s ∥ m: c.mapUpdate(k, short, s.m)⟩ else if op = 8 then ⟨s ∥ m: s.old⟩ else if has then found(s, op, k, x) else s
found(s, op, k, x) : S × Int × Int × Int → S ←
  v ← c.mapGet(k, s.m)
  if op = 5 then ⟨s ∥ m: c.mapInsert(k + 1, seq.append(v, one(x)), s.m)⟩ else ⟨s ∥ kept: v ∥ m: c.mapInsert(k, seq.append(v, one(x)), s.m)⟩
main(xs) : Seq Int → (S, Bool) ←
  start ← c.mapFromEntries([(0, nil())])
  s ← fold(step, ⟨m: start ∥ old: start ∥ kept: nil()⟩, xs)
  (s, s.m = s.old)
";

pub fn verify(root: &Path, backend: &str, tools: &Path, build: &flat::Build<'_>) {
    let mut cases: Vec<(String, String, Vec<String>)> = PROGRAMS
        .iter()
        .map(|&(name, source, inputs)| {
            let inputs = inputs.iter().map(|&input| input.to_owned()).collect();
            (format!("moves-{name}"), [HEAD, source].concat(), inputs)
        })
        .collect();
    let mut state = 11u64;
    let mut draw = |below: u64| {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (state >> 33) % below
    };
    let mixes: Vec<_> = (0..24)
        .map(|_| {
            // Few keys, so that most steps meet a value from an earlier one.
            let steps: Vec<_> = (0..40).map(|_| draw(9) * 10 + draw(3)).collect();
            format!("[{steps:?}]")
        })
        .collect();
    cases.push(("moves-mix".into(), [HEAD, MIX].concat(), mixes));
    let cases: Vec<_> = cases
        .iter()
        .map(|(name, source, inputs)| {
            let stock = name == "moves-mix";
            ((name.as_str(), source.as_str(), &inputs[..]), stock)
        })
        .collect();
    flat::compare(root, backend, tools, build, &cases);

    let source = "main(n) : Int → Map Int (Seq Int) ← iterate(m ↦ c.mapInsert(n, seq.append(c.mapGet(n, m), one(1)), m), n, c.mapFromEntries([(n, nil())]))\n";
    fs::write(root.join("moves-map.tes"), [HEAD, source].concat()).unwrap();
    values::older_package(
        root,
        backend,
        tools,
        (
            "flat-moves",
            "nested values that move out of their collection",
        ),
        &["moves-map"],
        "main(xs, s) : Seq Int × String → (Seq (Seq Int), String) ← ([xs, xs], s)\n",
        "⟨result: ([[7, -3], [7, -3]], \"é\")⟩\n",
    );
}
