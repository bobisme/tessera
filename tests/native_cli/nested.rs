//! Collections whose elements own storage, and updates that extend the old
//! owner. Every element kind runs the same programs, so no pair of a kind and
//! an alias depends on someone writing it down.
use super::{flat, fs, values};
use std::path::Path;

/// Three distinct values of every element kind, as JSON.
const ITEMS: [(&str, &str, [&str; 3]); 17] = [
    ("int", "Int", ["0", "1", "-5"]),
    ("string", "String", ["\"\"", "\"é\"", "\"abc\""]),
    ("ints", "Seq Int", ["[]", "[1]", "[2,3]"]),
    ("strings", "Seq String", ["[]", "[\"é\",\"\"]", "[\"b\"]"]),
    ("bools", "Seq Bool", ["[]", "[true]", "[false,true]"]),
    ("reals", "Seq Real", ["[]", "[1.5]", "[-0.0,2.0]"]),
    ("runes", "Seq Rune", ["[]", "[\"é\"]", "[\"a\",\"b\"]"]),
    ("deep", "Seq (Seq Int)", ["[]", "[[]]", "[[1],[2,3]]"]),
    (
        "deep-text",
        "Seq (Seq String)",
        ["[]", "[[]]", "[[\"a\"],[\"b\",\"\"]]"],
    ),
    (
        "triple",
        "(Int, String, Bool)",
        ["[1,\"a\",true]", "[1,\"\",false]", "[-2,\"é\",true]"],
    ),
    (
        "owned-field",
        "(String, Seq Int)",
        ["[\"a\",[]]", "[\"a\",[1]]", "[\"b\",[1,2]]"],
    ),
    // Equal rows whose bits differ.
    (
        "real-field",
        "(Real, Int)",
        ["[0.0,1]", "[-0.0,1]", "[2.5,3]"],
    ),
    (
        "record",
        "R",
        [
            "{\"a\":1,\"b\":\"x\",\"c\":[\"p\"]}",
            "{\"a\":1,\"b\":\"x\",\"c\":[]}",
            "{\"a\":0,\"b\":\"\",\"c\":[\"q\",\"\"]}",
        ],
    ),
    (
        "option",
        "Option Int",
        ["null", "{\"some\":4}", "{\"some\":0}"],
    ),
    (
        "option-text",
        "Option String",
        ["null", "{\"some\":\"\"}", "{\"some\":\"z\"}"],
    ),
    (
        "option-seq",
        "Option (Seq Int)",
        ["null", "{\"some\":[]}", "{\"some\":[1,2]}"],
    ),
    (
        "map",
        "Map String (Seq Int)",
        ["[]", "[[\"a\",[1]]]", "[[\"b\",[]],[\"a\",[1]]]"],
    ),
];

const COMMON: &str = "use std.collections as c
use std.seq as seq
type R ← ⟨a: Int ∥ b: String ∥ c: Seq String⟩
one(x) : {i} → {s} ← [x]
nil() : () → {s} ← []
";

/// An element view that outlives an update of its parent, a slice kept while
/// the parent grows, and an element and a whole sequence appended to itself.
const ALIAS: &str = "main(xs, y, n) : {s} × {i} × Int → ({s}, {i}, {s}, {s}, {s}, Bool, {s}, {i}) ←
  a ← seq.append(xs, one(y))
  view ← a[0]
  part ← slice(0, 1, a)
  b ← seq.append(a, one(a[0]))
  c ← seq.append(b, b)
  d ← fold((s, x) ↦ seq.append(s, one(x)), nil(), c)
  (xs, view, part, b, c, d = c, filter(map(x ↦ x ≠ y, c), c), c[n])
";

/// The old value is read after the update, directly and across loops.
const LATER: &str = "grow(s, y) : {s} × {i} → {s} ← seq.append(s, one(y))
main(xs, y, n) : {s} × {i} × Int → ({s}, {s}, {s}, Bool, Bool, Bool, Option ({s})) ←
  a ← grow(xs, y)
  b ← iterate(s ↦ grow(s, y), n, a)
  c ← iterate(s ↦ seq.append(s, s), n, a)
  e ← if n = 1 then a else grow(b, y)
  (a, b, c, a = b, a[0] = c[length(c) - 1], e = grow(b, y), if n = 0 then None() else Some(e))
";

/// A map of sequences built one item at a time, whose found value outlives a
/// later update, against the grouping that builds it at once.
const TABLE: &str = "start() : () → Seq (String, {s}) ← []
push(m, k, v) : Map String ({s}) × String × {i} → Map String ({s}) ←
  old ← if c.containsKey(k, m) then c.mapGet(k, m) else nil()
  c.mapInsert(k, seq.append(old, one(v)), m)
main(xs, k) : Seq (String, {i}) × String → (Map String ({s}), Option ({s}), Map String ({s}), Map String ({s}), Bool, Bool, Seq (String, {s})) ←
  m ← fold((m, x) ↦ push(m, x.0, x.1), c.mapFromEntries(start()), xs)
  seen ← if c.containsKey(k, m) then Some(c.mapGet(k, m)) else None()
  n ← push(m, k, xs[0].1)
  (m, seen, n, c.mapRemove(k, n), m = c.multimapFromEntries(xs), c.mapInsert(k, nil(), m) = c.mapInsert(k, nil(), n), c.mapEntries(n))
";

/// Values that grow inside a map: under one key, a new one and another one,
/// from a map that is read again, by themselves, and past the size from which
/// a value has its own block.
const MOVE: &str = "push(m, k, v) : Map Int ({s}) × Int × {i} → Map Int ({s}) ←
  c.mapUpdate(k, o ↦ Some(seq.append(getOr(o, nil()), one(v))), m)
main(xs, y, n) : {s} × {i} × Int → (Map Int ({s}), Map Int ({s}), Map Int ({s}), {s}, Map Int ({s}), Bool, {i}) ←
  a ← c.mapFromEntries([(0, xs), (1, nil())])
  b ← iterate(m ↦ push(m, 0, y), n, a)
  d ← push(push(b, 2, y), 0, y)
  e ← iterate(m ↦ c.mapInsert(1, seq.append(c.mapGet(0, m), one(y)), m), 2, b)
  f ← iterate(m ↦ c.mapInsert(0, seq.append(c.mapGet(0, m), c.mapGet(0, m)), m), 2, d)
  g ← iterate(m ↦ c.mapInsert(0, seq.append(c.mapGet(0, m), one(c.mapGet(0, m)[0])), m), n, d)
  (a, d, c.mapRemove(0, f), c.mapGet(1, e), g, b = d, c.mapGet(0, f)[n])
";

fn matrix(part: &str) -> Vec<(String, String, Vec<String>)> {
    let mut programs = Vec::new();
    for (name, item, [a, b, c]) in ITEMS {
        let rows = [
            "[]".into(),
            format!("[{a}]"),
            format!("[{a},{b},{c}]"),
            format!("[{c},{c},{a}]"),
        ];
        let calls = |last: [(&str, i64); 3]| {
            let calls = rows
                .iter()
                .flat_map(|x| last.iter().map(move |(y, n)| format!("[{x},{y},{n}]")));
            calls.collect::<Vec<_>>()
        };
        let entries = [
            "[]".into(),
            format!("[[\"b\",{c}]]"),
            format!("[[\"b\",{c}],[\"é\",{a}],[\"b\",{b}]]"),
            format!("[[\"\",{c}],[\"b\",{a}],[\"a\",{b}],[\"b\",{c}],[\"\",{c}]]"),
        ];
        let tables = entries
            .iter()
            .flat_map(|x| ["b", "z"].map(|k| format!("[{x},\"{k}\"]")));
        for (program, source, inputs) in [
            ("alias", ALIAS, calls([(a, 0), (c, 3), (b, -1)])),
            ("later", LATER, calls([(a, 0), (c, 1), (b, 3)])),
            ("table", TABLE, tables.collect()),
            ("move", MOVE, calls([(a, 0), (c, 3), (b, 90)])),
        ] {
            if program == part {
                let source = [COMMON, source]
                    .concat()
                    .replace("{s}", &format!("Seq ({item})"))
                    .replace("{i}", item);
                programs.push((format!("nested-{program}-{name}"), source, inputs));
            }
        }
    }
    programs
}

pub fn verify_matrix(
    root: &Path,
    backend: &str,
    tools: &Path,
    build: &flat::Build<'_>,
    part: &str,
) {
    let matrix = matrix(part);
    let cases: Vec<_> = matrix
        .iter()
        .map(|(name, source, inputs)| {
            let stock = matches!(name.as_str(), "nested-alias-record" | "nested-table-ints");
            ((name.as_str(), source.as_str(), &inputs[..]), stock)
        })
        .collect();
    assert_eq!(cases.len(), ITEMS.len());
    flat::compare(root, backend, tools, build, &cases);
}

const JSON: &str = "use std.collections as c
use std.seq as seq
type J ← Null | Num(Int) | Str(String) | Arr(Seq J) | Obj(Map String J)
one(x) : J → Seq J ← [x]
nil() : () → Seq J ← []
";

/// A variant below its own collections, and arguments of every layout. The
/// last field is whether stock Rust is compared too.
const PROGRAMS: &[(&str, &str, &[&str], bool)] = &[
    (
        "tree-wrap",
        "main(n) : Int → J ← iterate(a ↦ Arr([a, Num(n), Str(f\"{n}\")]), n, Null())\n",
        &["0", "1", "5"],
        true,
    ),
    (
        "tree-map",
        "main(ks) : Seq String → J ← fold((a, k) ↦ Obj(c.mapFromEntries([(k, a), (\"z\", Num(1))])), Null(), ks)\n",
        &["[[]]", "[[\"a\",\"z\",\"é\"]]"],
        false,
    ),
    (
        // Keys compare without order at every level, and items with it.
        "tree-equal",
        "make(n) : Int → J ← Arr([Num(n), Obj(c.mapFromEntries([(\"a\", Num(n)), (\"b\", Null())]))])
turned(n) : Int → J ← Arr([Num(n), Obj(c.mapFromEntries([(\"b\", Null()), (\"a\", Num(n))]))])
swapped(n) : Int → J ← Arr([Obj(c.mapFromEntries([(\"b\", Null()), (\"a\", Num(n))])), Num(n)])
main(a, b) : Int × Int → (Bool, Bool, Bool) ← (make(a) = make(b), make(a) = turned(b), turned(a) = swapped(b))\n",
        &["1 1", "1 2"],
        true,
    ),
    (
        "tree-self",
        "main(xs) : Seq Int → (J, Int) ←
  a ← fold((s, x) ↦ seq.append(s, one(Num(x))), nil(), xs)
  b ← seq.append(a, one(Arr(a)))
  (Arr(b), length(a))\n",
        &["[[]]", "[[1,2]]"],
        false,
    ),
    (
        "tree-match",
        "size(j) : J → Int ← match j
  Null() → 0
  Num(n) → n
  Str(_) → 1
  Arr(xs) → length(xs)
  Obj(m) → length(c.mapEntries(m))
main(n) : Int → Seq Int ← map(size, [Null(), Num(n), Str(\"q\"), Arr([Null(), Num(n)]), Obj(c.mapFromEntries([(\"k\", Null())]))])\n",
        &["4"],
        false,
    ),
    (
        "variant-items",
        "type V ← A | B(Seq Int) | C(String, Option (Seq String))
main(n) : Int → (Seq V, V, Bool) ←
  xs ← [A(), B([n, 2]), C(\"x\", None()), C(\"y\", Some([\"p\", \"\"]))]
  (xs, xs[n], xs[n] = xs[1])\n",
        &["0", "1", "3", "4"],
        true,
    ),
    (
        // A variant argument is refused when it is read, as the interpreter does.
        "tree-argument",
        "main(j) : J → J ← j\n",
        &["[1]", "{}"],
        false,
    ),
    (
        "nested-argument",
        "main(xs, m) : Seq (Seq (Int, Option String)) × Map Int (Map String Real) → (Seq (Seq (Int, Option String)), Map Int (Map String Real), Bool) ← (xs, m, m = c.mapFromEntries(c.mapEntries(m)))\n",
        &[
            "[[],[]]",
            "[[[[1,null],[2,{\"some\":\"é\"}]],[]],[[1,[[\"a\",1.5]]],[2,[]],[1,[]]]]",
            "[[[[1,{\"some\":2}]]],[]]",
            "[[[[1]]],[]]",
            "[[[1]],[]]",
            "[[1],[]]",
            "[1,[]]",
            "[[],[[1,[[\"a\",\"b\"]]]]]",
            "[[],[[1,[[1,1.5]]]]]",
            "[[],[[1]]]",
            "[[],1]",
        ],
        false,
    ),
    (
        "no-parameters",
        "main() : () → Seq (Seq String) ← seq.append(wrap(\"a\"), wrap(\"b\"))\nwrap(x) : String → Seq (Seq String) ← [[x], []]\n",
        &["", "1"],
        false,
    ),
];

pub fn verify(root: &Path, backend: &str, tools: &Path, build: &flat::Build<'_>) {
    let sources: Vec<_> = PROGRAMS
        .iter()
        .map(|(_, source, ..)| [JSON, source].concat())
        .collect();
    let cases: Vec<_> = PROGRAMS
        .iter()
        .zip(&sources)
        .map(|(&(name, _, inputs, stock), source)| ((name, source.as_str(), inputs), stock))
        .collect();
    flat::compare(root, backend, tools, build, &cases);

    let updated = "main(xs) : Seq Int → Seq Int ← fold((s, x) ↦ seq.append(s, map(y ↦ y + x, [0])), map(x ↦ x, xs), xs)\n";
    let source = format!(
        "use std.seq as seq\ntype V ← A(Seq Int) | B\nkind(v) : V → Int ← match v\n  A(xs) → length(xs)\n  B() → 0\n{updated}"
    );
    fs::write(root.join("updated.tes"), source).unwrap();
    values::older_package(
        root,
        backend,
        tools,
        ("flat-nested", "nested collections and updates in place"),
        // A nested result, a nested argument and an update in place.
        &["tree-wrap", "nested-argument", "updated"],
        "type V ← A(Seq Int) | B\nmain(xs, s) : Seq Int × String → (V, String) ← (A(xs), s)\n",
        "⟨result: (A([7, -3]), \"é\")⟩\n",
    );
}
