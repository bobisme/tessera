use super::{HEAP_CHECK, TESSERA, call, fs, success};
use std::{
    path::Path,
    process::Command,
    sync::atomic::{AtomicUsize, Ordering},
};

type Case = (&'static str, &'static str, &'static [&'static str]);
pub type Build<'a> = dyn Fn(&str, &Path, &Path, &Path) -> Command + Sync + 'a;

const TABLE_OPERATIONS: &[Case] = &[
    (
        "integer-map-equal",
        "main(left, right) : Map Int Int × Map Int Int → Bool ← left = right\n",
        &[
            "[[],[]]",
            "[[],[[1,0]]]",
            "[[[7,1],[-3,4],[7,2]],[[-3,4],[7,2]]]",
            "[[[7,1],[-3,4]],[[-3,4],[7,2]]]",
            "[[[7,1],[-3,4]],[[-4,4],[7,1]]]",
            "[[[9223372036854775807,-9223372036854775808],[-9223372036854775808,0]],[[-9223372036854775808,0],[9223372036854775807,-9223372036854775808]]]",
        ],
    ),
    (
        "integer-set-unequal",
        "main(left, right) : Set Int × Set Int → Bool ← left ≠ right\n",
        &[
            "[[],[]]",
            "[[7,-3,7],[-3,7]]",
            "[[7,-3],[-3,8]]",
            "[[-9223372036854775808,9223372036854775807],[-9223372036854775808]]",
        ],
    ),
    (
        "integer-frequency-order",
        "main(xs) : Seq Int → Map Int Int ← frequencies(xs)\n",
        &[
            "[[]]",
            "[[7,2,7,-4,2,7]]",
            "[[9223372036854775807,0,-9223372036854775808,0,9223372036854775807]]",
        ],
    ),
    (
        "integer-frequency-equality",
        "main(left, right) : Seq Int × Seq Int → Bool ← frequencies(left) = frequencies(right)\n",
        &["[[],[]]", "[[7,2,7], [2,7,7]]", "[[7,2,7], [2,7,2]]"],
    ),
    (
        "integer-frequency-lookup",
        "main(xs, key) : Seq Int × Int → Int ← mapGet(key, frequencies(xs))\n",
        &["[[],0]", "[[7,-4,7],0]", "[[7,-4,7],7]"],
    ),
    // A list literal is an array with a fixed length (bn-26lx7).
    (
        "integer-literal-tables",
        "main(n) : Int → (Bool, Set Int, Vec Int _, Map Int Int) ← (containsKey(n, setFromItems([1, 5])), setFromItems([5, n, 5]), distinct([5, n, 1, n]), frequencies([n, 5, n]))\n",
        &["1", "5", "-9223372036854775808"],
    ),
    (
        "integer-literal-filter",
        "main(xs) : Seq Int → Seq Int ← filter(x ↦ containsKey(x, setFromItems([1, 5])), xs)\n",
        &["[[]]", "[[5,2,1,5,-1]]"],
    ),
    (
        "integer-literal-local",
        "main(n) : Int → (Int, Bool) ←\n  known ← setFromItems([n, 1, n])\n  (length(known), containsKey(2, known))\n",
        &["1", "2"],
    ),
    (
        "i64-literal-tables",
        "main(n) : I64 → (Set I64, Vec I64 _, Map I64 Int) ← (setFromItems([n, n]), distinct([n, toI64(2), n]), frequencies([n, toI64(2), n]))\n",
        &["2", "-9223372036854775808"],
    ),
];

const SEQUENCE_OPERATIONS: &[Case] = &[
    (
        "integer-mapped-literal-tables",
        "main(n) : Int → (Seq Int, Map Int Int) ←\n  parts ← map(k ↦ quotient(n, k), [1, 2, n])\n  (distinct(parts), frequencies(parts))\n",
        &["2", "7", "0"],
    ),
    (
        "flat-literal",
        "main(x) : Int → Seq Int ← [1, x, -3]\n",
        &["0", "-9223372036854775808", "1 2", "x"],
    ),
    (
        "flat-captured-map",
        "main(xs, delta) : Seq I64 × I64 → Seq I64 ← map(x ↦ x + delta, xs)\n",
        &["[[],1]", "[[1,2,3],-4]", "[[0,1],9223372036854775807]"],
    ),
    (
        "flat-scan",
        "use std.seq as seq\nmain(xs) : Seq I64 → Seq I64 ← seq.scanAfter((total, x) ↦ total + x, 100, xs)\n",
        &[
            "[[]]",
            "[[1,2,3]]",
            "[[9223372036854775807,1]]",
            "[[1,9223372036854775807,-1]]",
        ],
    ),
    (
        "flat-scan-seed",
        "use std.seq as seq\nmain(xs) : Seq I64 → Seq I64 ← seq.scanWithSeed((total, x) ↦ total + x, 100, xs)\n",
        &["[[]]", "[[1,2,3]]", "[[9223372036854775807]]"],
    ),
    (
        "flat-append",
        "use std.seq as seq\nmain(xs, ys) : Seq Int × Seq Int → Seq Int ← seq.append(xs, ys)\n",
        &[
            "[[],[]]",
            "[[1,2],[]]",
            "[[],[3]]",
            "[[1,2],[3,-9223372036854775808]]",
            "[[1],[true]]",
        ],
    ),
    (
        "flat-concat",
        "use std.seq as seq\nparts(a, b) : Seq Int × Seq Int → Seq (Seq Int) ← [a, b, a]\nmain(xs, ys) : Seq Int × Seq Int → Seq Int ← seq.concat(parts(xs, ys))\n",
        &["[[],[]]", "[[1,2],[3]]", "[[],[7]]"],
    ),
    (
        "flat-concat-callback",
        "use std.seq as seq\nmain(xs, ys) : Seq Int × Seq Int → Seq Int ← seq.concat(map(x ↦ if quotient(12, x) > 3 then xs else ys, xs))\n",
        &["[[],[9]]", "[[1,6],[9]]", "[[1,0,6],[9]]"],
    ),
    (
        "flat-map-indexed",
        "use std.seq as seq\nmain(xs, k) : Seq I64 × Int → Seq I64 ← seq.mapIndexed((i, x) ↦ if i = k then 9 else toI64(i) × 10 + x, xs)\n",
        &[
            "[[],0]",
            "[[5,6,7],1]",
            "[[5,6,7],-1]",
            "[[0,9223372036854775807],0]",
        ],
    ),
    (
        "flat-partition",
        "use std.seq as seq\nmain(xs) : Seq Int → (Seq Int, Seq Int) ← seq.partition(x ↦ quotient(6, x) > 0, xs)\n",
        &["[[]]", "[[1,-2,7,3]]", "[[1,0,3]]"],
    ),
    (
        "flat-interleave",
        "use std.seq as seq\nmain(xs, ys) : Seq Int × Seq Int → Seq Int ← seq.interleave(map(x ↦ quotient(6, x), xs), ys)\n",
        &["[[],[]]", "[[1,2,3],[4]]", "[[1],[4,5]]", "[[0,1],[4]]"],
    ),
    (
        "flat-set-option",
        "use std.seq as seq\nmain(xs, k) : Seq Int × Int → Option (Seq Int) ← seq.set(k, 9, xs)\n",
        &["[[],0]", "[[5,6,7],1]", "[[5,6,7],-1]", "[[5,6,7],3]"],
    ),
    // Bool and (Int, Int) items lie in a span of words, as Int items do
    // (bn-2ussc). A pair has two words, and the errors count items.
    (
        "pair-slice",
        "main(xs, a, b) : Seq (Int, Int) × Int × Int → Seq (Int, Int) ← slice(a, b, xs)\n",
        &[
            "[[],0,0]",
            "[[[1,2],[3,4],[5,6]],0,3]",
            "[[[1,2],[3,4],[5,6]],1,2]",
            "[[[1,2],[3,4],[5,6]],3,3]",
            "[[[1,2],[3,4],[5,6]],1,4]",
            "[[[1,2],[3,4],[5,6]],2,1]",
            "[[[1,2]],-1,1]",
            "[[[1,2]],0,9223372036854775807]",
        ],
    ),
    (
        "bool-slice",
        "main(xs, a, b) : Seq Bool × Int × Int → (Seq Bool, Int) ←\n  part ← slice(a, b, xs)\n  (part, length(filter(x ↦ x, part)))\n",
        &[
            "[[],0,0]",
            "[[true,false,true],1,3]",
            "[[true,false,true],1,4]",
            "[[true],-1,0]",
        ],
    ),
    (
        "pair-filter",
        "main(xs, ys, k) : Seq (Int, Int) × Seq Int × Int → (Seq (Int, Int), Seq (Int, Int)) ← (filter(((a, b)) ↦ quotient(b, a) > k, xs), filter(p ↦ containsKey(p.0, setFromItems(ys)), xs))\n",
        &[
            "[[],[],0]",
            "[[[1,5],[2,-9],[1,7]],[2],0]",
            "[[[1,5],[2,-9],[1,7]],[1,2],100]",
            "[[[9223372036854775807,-9223372036854775808],[3,4]],[3],-3]",
            "[[[1,5],[0,1]],[1],0]",
        ],
    ),
    (
        "pair-windows",
        "use std.seq as seq\nmain(xs, n) : Seq (Int, Int) × Int → (Result (Seq (Seq (Int, Int))) Int, Seq (Int, Seq (Int, Int)), Seq (Int, Int)) ← (seq.windows(n, xs), seq.chunkBy(p ↦ p.0, xs), seq.dropLast(1, xs))\n",
        &["[[],1]", "[[[1,2],[1,4],[5,6]],2]", "[[[1,2],[1,4],[5,6]],4]"],
    ),
    (
        "bool-windows",
        "use std.seq as seq\nmain(xs, n) : Seq Bool × Int → (Result (Seq (Seq Bool)) Int, Seq (Bool, Seq Bool), Option (Seq Bool)) ← (seq.windows(n, xs), seq.chunkBy(x ↦ x, xs), seq.removeAt(0, xs))\n",
        &["[[true],1]", "[[true,true,false],2]"],
    ),
    (
        "distinct-by",
        "use std.seq as seq\nuse std.math (remainder)\nmain(xs, k) : Seq Int × Int → Seq Int ← seq.distinctBy(x ↦ remainder(x, k), xs)\n",
        &["[[],3]", "[[1,4,2,7,-1],3]", "[[1],0]"],
    ),
    (
        "flat-slice",
        "main(xs, a, b) : Seq Int × Int × Int → Seq Int ← slice(a, b, map(x ↦ quotient(6, x), xs))\n",
        &[
            "[[1,2,3],1,3]",
            "[[1,2,3],2,1]",
            "[[1,2,3],1,4]",
            "[[1,2,3],-1,-2]",
            "[[1,2,3],9,-2]",
            "[[1,0,3],-1,-2]",
        ],
    ),
    (
        "flat-filter-mismatch",
        "main(xs, ys) : Seq Int × Seq Int → Seq Int ← filter(map(y ↦ quotient(6, y) > 1, ys), xs)\n",
        &["[[7,8,9],[1,6,2]]", "[[7,8],[1]]", "[[7,8],[0]]"],
    ),
    // Loops that run as one. The first loop to fail is the one to report,
    // even if a later loop fails at an earlier item.
    (
        "flat-joined-positions",
        "main(xs) : Seq I64 → Seq Int ←\n  sums ← scan((t, x) ↦ t + x, 0, xs)\n  places ← scan((at, _) ↦ at + 1, -1, xs)\n  filter(at ↦ quotient(12, xs[at]) > 2 and sums[at] ≥ 0, places)\n",
        &[
            "[[]]",
            "[[1,2,3]]",
            "[[9,9]]",
            "[[1,-5,2,9]]",
            "[[0,9223372036854775807,1]]",
            "[[1,0]]",
        ],
    ),
    (
        "flat-joined-order",
        "main(xs, k) : Seq Int × Int → Seq Int ←\n  halves ← map(x ↦ quotient(6, x - k), xs)\n  more ← map(x ↦ quotient(6, x), halves)\n  scan((t, x) ↦ t + quotient(6, x), 0, more)\n",
        &[
            "[[],0]",
            "[[1,2,3],0]",
            "[[9,1,0],0]",
            "[[1,2,9,3],0]",
            "[[1,2,3],3]",
        ],
    ),
    (
        "flat-joined-stored",
        "use std.seq as seq\nmain(xs) : Seq I64 → Seq I64 ←\n  twice ← map(x ↦ x × 2, xs)\n  large ← filter(x ↦ x > 4, twice)\n  total ← fold((t, x) ↦ t + x, 0, twice)\n  seq.concat([twice, large, [total]])\n",
        &["[[]]", "[[1,2,3,4]]", "[[1,4611686018427387904]]"],
    ),
    (
        "flat-joined-bytes",
        "use std.bytes as bytes\nmain(text) : String → Seq Int ←\n  data ← encodeUtf8(text)\n  codes ← map(byte ↦ toInt(byte), bytes.toSeq(data))\n  inside ← scan((open, code) ↦ if code = 34 then 1 - open else open, 0, codes)\n  places ← scan((at, _) ↦ at + 1, -1, codes)\n  filter(at ↦ codes[at] = 44 and inside[at] = 0, places)\n",
        &[r#"["" ]"#, r#"["a,\"b,c\",d"]"#, r#"[",,"]"#],
    ),
    // The first loop to fail reads past the end or divides by zero. A later
    // one divides by zero at an earlier item, after a tag of -2.
    (
        "flat-joined-match",
        "use std.bytes as bytes\nnear(data: Bytes, at: Int) → Int ← toInt(data[at + 1])\ntag(data: Bytes, at: Int, code: Int, d: Int) → Int ←\n  match code\n    34 → near(data, at)\n    44 | 10 if at + 1 < length(data) → quotient(at, d)\n    _ →\n      match ()\n        _ if code > 100 → at\n        _ → -1\nmain(text, d) : String × Int → Seq Int ←\n  data ← encodeUtf8(text)\n  codes ← map(byte ↦ toInt(byte), bytes.toSeq(data))\n  places ← scan((at, _) ↦ at + 1, -1, codes)\n  tags ← map(at ↦ tag(data, at, codes[at], d), places)\n  filter(x ↦ quotient(7, x + 2) ≥ 0, tags)\n",
        &[
            r#"["",1]"#,
            r#"["a\"b,z\n",2]"#,
            r#"["a,b\"",2]"#,
            r#"["a,b",0]"#,
            r#"["ab,,c\"",-1]"#,
        ],
    ),
    // Bindings evaluate `b` first; the inline quotient fails last.
    (
        "flat-record-order",
        "main(xs, ys) : Seq Int × Seq I64 → ⟨a: Seq Int ∥ p: (Seq I64, Bool) ∥ n: Int⟩ ←\n  b ← map(y ↦ y + 1, ys)\n  a ← map(x ↦ quotient(6, x), xs)\n  ⟨a: a ∥ p: (b, length(xs) > 1) ∥ n: quotient(8, length(ys))⟩\n",
        &[
            "[[1,2],[3]]",
            "[[1,0],[9223372036854775807]]",
            "[[1,0],[]]",
            "[[1,2],[]]",
        ],
    ),
    // One owner, a loan and a repeated owner each publish independently.
    (
        "flat-record-shared",
        "use std.seq as seq\nmain(xs, k) : Seq Int × Int → ⟨a: Option (Seq Int) ∥ b: Seq Int ∥ c: Option (Seq Int) ∥ r: F64⟩ ←\n  a ← seq.set(k, 9, xs)\n  ⟨a: a ∥ b: xs ∥ c: a ∥ r: 0.5⟩\n",
        &["[[],0]", "[[1,2],1]"],
    ),
    (
        "flat-variant-sequence",
        "use std.seq as seq\nmain(xs, k) : Seq Int × Int → Seq Int ←\n  match seq.set(k, 9, xs)\n    Some(items) → map(x ↦ quotient(9, x), items)\n    None() → []\n",
        &["[[1,2],1]", "[[1,2],5]", "[[1,0],0]", "[[1,0],1]"],
    ),
];

/// Every element is a copy that its collection owns; admission, order,
/// duplicates and rendering match the interpreter.
const TEXT_OPERATIONS: &[Case] = &[
    (
        "text-word-count",
        "use std.text (lower, words)\nmain(text) : String → Map String Int ← frequencies(words(lower(text)))\n",
        &[
            r#"[""]"#,
            r#"["b! A b!"]"#,
            r#"["ΑΣ\u2003ας\u00a0ΑΣ e\u0301 \u00e9"]"#,
            "[7]",
        ],
    ),
    // Neither parameter nor result is a table, but the program builds one.
    (
        "text-distinct",
        "use std.collections as c\nmain(xs) : Seq Int → Int ← length(c.setFromItems(xs))\n",
        &["[[]]", "[[4,-1,4]]"],
    ),
    (
        "text-map",
        "use std.text (lower)\nmain(xs, s) : Seq String × String → Seq (String, Int) ← map(w ↦ (if w = s then \"=\" else lower(w), quotient(6, length(w))), xs)\n",
        &[
            r#"[[],""]"#,
            r#"[["É","ab","😀 \"\\\n"],"ab"]"#,
            r#"[["a","","b"],"a"]"#,
            r#"[["a",3],"a"]"#,
            r#"["a","a"]"#,
        ],
    ),
    (
        "text-fold",
        "main(xs, s) : Seq String × String → String ← fold((a, b) ↦ if a < b then b else a, s, xs)\n",
        &[r#"[[],"q"]"#, r#"[["é","","e\u0301","z"],"a"]"#],
    ),
    (
        "text-index",
        "main(xs, k) : Seq String × Int → String ← xs[k]\n",
        &[
            r#"[["","é"],0]"#,
            r#"[["","é"],1]"#,
            r#"[["é"],1]"#,
            r#"[["é"],-1]"#,
        ],
    ),
    (
        "text-pairs",
        "main(xs, r) : Seq (Rune, String) × Rune → Seq (Rune, String) ←\n  start ← if r = 'x' then 1 else 0\n  slice(start, length xs, xs)\n",
        &[
            r#"[[["é","a"],["\"","\t"]],"x"]"#,
            r#"[[],"x"]"#,
            r#"[[["ab","a"]],"x"]"#,
            r#"[[["a",1]],"x"]"#,
            r#"[[["a"]],"x"]"#,
            r#"[[["a","b"]],"xy"]"#,
        ],
    ),
    (
        "text-table",
        "main(m, s, n) : Map String Int × String × Int → ⟨get: Int ∥ grown: Map String Int ∥ shrunk: Map String Int ∥ same: Bool⟩ ←\n  grown ← mapInsert(s, n, m)\n  ⟨get: mapGet(s, m) ∥ grown: grown ∥ shrunk: mapRemove(s, grown) ∥ same: grown = m⟩\n",
        &[
            r#"[[["é",1],["",2],["é",3]],"é",9]"#,
            r#"[[["é",1],["",2]],"",2]"#,
            r#"[[["é",1]],"e\u0301",9]"#,
            r#"[[["é",1],[2,2]],"é",9]"#,
            r#"[[["é",1],["b","c"]],"é",9]"#,
            r#"[[["é",1],["b"]],"é",9]"#,
            r#"[{"é":1},"é",9]"#,
        ],
    ),
    (
        "text-values",
        "main(m, xs) : Map Int String × Set String → ⟨v: Map Int String ∥ s: Set String ∥ e: Seq (Int, String) ∥ n: Int⟩ ← ⟨v: m ∥ s: setInsert(\"\", xs) ∥ e: mapEntries(m) ∥ n: length(xs)⟩\n",
        &[
            r#"[[],[]]"#,
            r#"[[[2,"b"],[1,""],[2,"é"]],["q","é","q"]]"#,
            r#"[[],["q",1]]"#,
            r#"[[],"q"]"#,
        ],
    ),
    (
        "text-record",
        "use std.seq as seq\nuse std.text (words)\nmain(s, xs, k) : String × Seq Int × Int → ⟨w: Seq String ∥ first: Option String ∥ p: (String, Seq Int) ∥ r: Seq Rune ∥ q: Int⟩ ←\n  w ← words(s)\n  ⟨w: w ∥ first: seq.get(k, w) ∥ p: (s, xs) ∥ r: toRunes(s) ∥ q: quotient(length w, xs[k])⟩\n",
        &[
            r#"["b \u3000é",[1,2],1]"#,
            r#"["b",[1,2],1]"#,
            r#"["b",[0],0]"#,
            r#"["b",[0],4]"#,
        ],
    ),
];

pub(super) fn verify(root: &Path, backend: &str, tools: &Path, build: &Build<'_>) {
    let cases: &[Case] = &[
        (
            "flat-get",
            "use std.seq (get as lookup)\nmain(xs, i) : Seq Int × Int → Option Int ← lookup(i, xs)\n",
            &[
                "[[],0]",
                "[[7,-3],1]",
                "[[7,-3],-1]",
                "[[7,-3],9223372036854775807]",
            ],
        ),
        (
            "flat-index",
            "main(xs, i) : Seq Int × Int → Int ← xs[i]\n",
            &[
                "[[],0]",
                "[[7,-3],0]",
                "[[7,-3],1]",
                "[[7,-3],2]",
                "[[7,-3],-1]",
                "[[7,-3],-9223372036854775808]",
                "[[7,-3],9223372036854775807]",
                "[[7,\"wrong\"],0]",
                "[[7,3],0.0]",
                "[[7,3]]",
                "[[7],0] trailing",
                "[]",
                "{}",
            ],
        ),
        (
            "flat-map",
            "step(x) : I64 → I64 ← if x < 0 then quotient(1, x + 1) else x + 1\nmain(xs) : Seq I64 → Seq I64 ← map(step, xs)\n",
            &[
                "[[]]",
                "[[1,2,3]]",
                "[[0,-1,9223372036854775807]]",
                "[[0,9223372036854775807,-1]]",
            ],
        ),
        (
            "flat-fold",
            "main(xs, seed) : Seq I64 × I64 → I64 ← fold((state, item) ↦ state × 10 + item, seed, xs)\n",
            &[
                "[[],9]",
                "[[1,2,3],0]",
                "[[2,1,3],0]",
                "[[1],9223372036854775807]",
            ],
        ),
        (
            "flat-map-entries",
            "main(rows) : Seq (Int, Int) → Seq (Int, Int) ← mapEntries(mapFromEntries(rows))\n",
            &[
                "[[]]",
                "[[[7,23],[-3,4],[7,5]]]",
                "[[[1,2,3]]]",
                "[[[1,false]]]",
            ],
        ),
        (
            "flat-map-reinsert",
            "main(table, key) : Map Int Int × Int → Map Int Int ← mapInsert(key, 99, mapRemove(key, table))\n",
            &[
                "[[],7]",
                "[[[7,23],[-3,4],[7,5]],7]",
                "[[[7,23],[-3,4]],2]",
                "[[[7,23],[-3,null]],2]",
            ],
        ),
        (
            "flat-map-lookup",
            "main(table, key) : Map Int Int × Int → Int ← mapGet(key, table)\n",
            &["[[],7]", "[[[7,23],[-3,4],[7,5]],7]", "[[[7,23],[-3,4]],2]"],
        ),
        (
            "flat-set",
            "main(items, key) : Set Int × Int → Set Int ← setInsert(key, setRemove(key, items))\n",
            &[
                "[[],7]",
                "[[7,-3,7,2],7]",
                "[[7,-3,2],4]",
                "[[7,\"wrong\"],0]",
            ],
        ),
        (
            "flat-sort",
            "main(table) : Map Int Int → String ← serializeSorted(table)\n",
            &["[[]]", "[[[7,23],[-3,4],[7,5]]]"],
        ),
        (
            "text-sort",
            "main(m, xs) : Map String String × Set Rune → ⟨m: String ∥ xs: String⟩ ← ⟨m: serializeSorted(m) ∥ xs: serializeSorted(xs)⟩\n",
            &[
                "[[],[]]",
                r#"[[["é","\u0001\u007f"],["e\u0301","\"\\\n"],["","é"]],["b","é","\"","b"]]"#,
            ],
        ),
        (
            "flat-unicode",
            "use std.text (lower)\nmain(table, text) : Map Int Int × String → Int ← length(lower(text)) + length(table)\n",
            &[r#"[[],""]"#, r#"[[[7,23]],"AΣ İ AΣA"]"#],
        ),
        (
            "flat-nested-length",
            "main(xs) : Seq Int → Int ← length(map(x ↦ xs, xs))\n",
            &["[[]]", "[[1,2]]"],
        ),
        (
            "flat-nested-result",
            "use std.seq as seq\nmain(xs, w) : Seq Int × Int → Result (Seq (Seq Int)) Int ← seq.windows(w, xs)\n",
            &["[[1,2,3],2]", "[[1,2,3],0]", "[[],1]"],
        ),
        (
            "text-nested",
            "main(m) : Map String (Seq String) → Int ← length(m)\n",
            &["[[]]", r#"[[["a",["b"]],["a",[]]]]"#, r#"[[["a",[1]]]]"#],
        ),
        (
            "text-bool-field",
            "main(xs) : Seq String → Seq (String, Bool) ← map(w ↦ (w, true), xs)\n",
            &["[[]]", r#"[["é",""]]"#],
        ),
        (
            "flat-mask-result",
            "main(xs) : Seq Int → Seq Bool ← map(x ↦ x > 0, xs)\n",
            &["[[]]", "[[1,-1]]"],
        ),
    ];
    let flat = cases.iter().map(|&case| (case, false));
    let compared = SEQUENCE_OPERATIONS
        .iter()
        .chain(TABLE_OPERATIONS)
        .chain(TEXT_OPERATIONS)
        .map(|&case| (case, true));
    let cases: Vec<_> = flat.chain(compared).collect();
    compare(root, backend, tools, build, &cases);

    // A refusal comes before any artifact is published.
    for (name, source, fragment) in [
        // Only a program with effects can hold an I/O error.
        (
            "sorted-io-error",
            "use std.io as io\nabsent(n) : Int → Option IOError ← None()\nmain(n) : Int → Result Unit IOError ← io.print(serializeSorted(mapFromEntries([(n, absent(n))])))\n",
            "native builds do not support the operation 'serializeSorted'",
        ),
        // Unlike `[]`, these arms hold an element, which has to change.
        (
            "nested-empty-arm",
            "main(k, s) : Int × String → Int ← length(if k > 2 then [[]] else [[s]])\n",
            "every element converted to a wider element type",
        ),
        (
            "none-arm",
            "main(k, s) : Int × String → Int ← length(if k > 2 then [None()] else [Some(s)])\n",
            "every element converted to a wider element type",
        ),
    ] {
        let source_path = root.join(format!("{name}.tes"));
        let binary = root.join(format!("{backend}-{name}"));
        fs::write(&source_path, source).unwrap();
        let refused = build(backend, &source_path, &binary, tools)
            .arg("--json")
            .output()
            .unwrap();
        let diagnostic: serde_json::Value = serde_json::from_slice(&refused.stderr)
            .unwrap_or_else(|_| panic!("{name}: {refused:?}"));
        assert_eq!(refused.status.code(), Some(1), "{name}: {refused:?}");
        assert!(refused.stdout.is_empty() && !binary.exists(), "{name}");
        assert_eq!(
            diagnostic["class"], "unsupported_target",
            "{name}: {diagnostic}"
        );
        assert!(
            diagnostic["message"].as_str().unwrap().contains(fragment),
            "{name}: {diagnostic}"
        );
    }

    // A package requirement without the capability must not select a
    // different compiler or even start an application link.
    let current = root.join("requirement.json");
    let runtime = root.join("runtime");
    let mut requirement: serde_json::Value =
        serde_json::from_slice(&fs::read(&current).unwrap()).unwrap();
    let manifest_name = "runtime-manifest.json";
    let mut manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(runtime.join(manifest_name)).unwrap()).unwrap();
    assert_eq!(manifest["identity"], requirement["identity"]);
    // A consistent package from before structured results: its launcher
    // cannot decode them, but still serves the plain profile.
    let older = root.join("without-structured.json");
    let old_runtime = root.join(format!("{backend}-older-runtime"));
    let mut old = requirement.clone();
    let features = old["identity"]["features"].as_array_mut().unwrap();
    assert!(features.iter().any(|feature| feature == "flat-structured"));
    features.retain(|feature| feature != "flat-structured");
    fs::write(&older, old.to_string()).unwrap();
    let mut old_manifest = manifest.clone();
    // A package from after structured results but before text collections.
    let without_text = root.join("without-text.json");
    let mut before_text = requirement.clone();
    let features = before_text["identity"]["features"].as_array_mut().unwrap();
    assert!(features.iter().any(|feature| feature == "flat-text"));
    features.retain(|feature| feature != "flat-text");
    fs::write(&without_text, before_text.to_string()).unwrap();
    let mut text_manifest = manifest.clone();
    text_manifest["identity"]["features"] = before_text["identity"]["features"].clone();
    let text_runtime = root.join(format!("{backend}-before-text-runtime"));
    old_manifest["identity"]["features"] = old["identity"]["features"].clone();
    let features = requirement["identity"]["features"].as_array_mut().unwrap();
    assert!(features.iter().any(|feature| feature == "flat-collections"));
    features.retain(|feature| feature != "flat-collections");
    let missing = root.join("without-flat.json");
    fs::write(&missing, requirement.to_string()).unwrap();
    let stale = root.join(format!("{backend}-stale-runtime"));
    manifest["identity"]["features"] = requirement["identity"]["features"].clone();
    for (directory, manifest) in [
        (&stale, &manifest),
        (&old_runtime, &old_manifest),
        (&text_runtime, &text_manifest),
    ] {
        fs::create_dir(directory).unwrap();
        let helpers = manifest["tools"].as_object();
        let components = manifest["components"].as_object().unwrap().iter();
        for (_, component) in components.chain(helpers.into_iter().flatten()) {
            let file = component["file"].as_str().unwrap();
            fs::hard_link(runtime.join(file), directory.join(file)).unwrap();
        }
        fs::write(directory.join(manifest_name), manifest.to_string()).unwrap();
    }

    let scratch = root.join(format!("{backend}-flat-missing"));
    fs::create_dir(&scratch).unwrap();
    let output = scratch.join("app");
    let compile = |name: &str, directory: &Path, request: &Path| {
        Command::new(TESSERA)
            .arg("build")
            .arg(root.join(format!("{name}.tes")))
            .args(["--backend", backend, "--runtime-dir"])
            .arg(directory)
            .arg("--runtime-requirement")
            .arg(request)
            .arg("--dump-ssa")
            .arg(scratch.join("app.ssa"))
            .arg("--dependency-inventory")
            .arg("-o")
            .arg(&output)
            .env("PATH", tools)
            .output()
            .unwrap()
    };
    let structured = "does not advertise structured flat results";
    let text = "does not advertise flat text collections";
    for (name, directory, request, diagnostic) in [
        (
            "flat-get",
            &runtime,
            &missing,
            "does not advertise flat collections",
        ),
        ("flat-get", &stale, &current, "runtime features mismatch"),
        ("flat-partition", &old_runtime, &older, structured),
        // One Seq Int result, but its diagnostic needs two integers.
        ("flat-slice", &old_runtime, &older, structured),
        ("text-word-count", &text_runtime, &without_text, text),
        ("text-index", &text_runtime, &without_text, text),
        ("text-distinct", &text_runtime, &without_text, text),
        ("text-record", &text_runtime, &without_text, text),
        // A current requirement does not excuse the older package.
        (
            "text-index",
            &text_runtime,
            &current,
            "runtime features mismatch",
        ),
        (
            "flat-partition",
            &old_runtime,
            &current,
            "runtime features mismatch",
        ),
    ] {
        let failed = compile(name, directory, request);
        assert!(!failed.status.success() && failed.stdout.is_empty());
        let written: Vec<_> = fs::read_dir(&scratch).unwrap().collect();
        assert!(written.is_empty(), "{name}: {written:?}");
        assert!(
            String::from_utf8_lossy(&failed.stderr).contains(diagnostic),
            "{failed:?}"
        );
    }
    success(&compile("flat-partition", &text_runtime, &without_text));
    fs::remove_dir_all(&scratch).unwrap();
    fs::create_dir(&scratch).unwrap();
    success(&compile("flat-get", &old_runtime, &older));
    let run = call(&mut Command::new(&output), tools, "[[7,-3],1]");
    assert_eq!(run.stdout, "⟨result: Some(-3)⟩\n".as_bytes());
}

/// Compare each packaged program with the interpreter, and with a stock build
/// if asked, for text and JSON output.
pub fn compare<S: AsRef<str> + Sync>(
    root: &Path,
    backend: &str,
    tools: &Path,
    build: &Build<'_>,
    cases: &[((&str, &str, &[S]), bool)],
) {
    let check = |&((name, source, inputs), compare_stock): &((&str, &str, &[S]), bool)| {
        let source_path = root.join(format!("{name}.tes"));
        let binary = root.join(format!("{backend}-{name}"));
        fs::write(&source_path, source).unwrap();
        success(
            &build(backend, &source_path, &binary, tools)
                .output()
                .unwrap(),
        );
        let stock = compare_stock.then(|| {
            let stock = root.join(format!("{backend}-{name}-stock"));
            success(
                &Command::new(TESSERA)
                    .arg("build")
                    .arg(&source_path)
                    .args(["--backend", "rust", "-o"])
                    .arg(&stock)
                    .output()
                    .unwrap(),
            );
            stock
        });
        let mut passed = false;
        for (at, input) in inputs.iter().enumerate() {
            let input = input.as_ref();
            // `--json` only changes how a failure prints, so one success per
            // program is enough to compare in both modes.
            let mut succeeded = false;
            for json in [true, false] {
                if succeeded && at != 0 {
                    break;
                }
                let mut reference = Command::new(TESSERA);
                reference.arg("run").arg(&source_path);
                let mut artifact = Command::new(&binary);
                // A double or early release fails under a checking allocator.
                if Path::new(HEAP_CHECK).exists() {
                    artifact.env("LD_PRELOAD", HEAP_CHECK);
                    let tunables = "glibc.malloc.check=3:glibc.malloc.perturb=165";
                    artifact.env("GLIBC_TUNABLES", tunables);
                }
                if json {
                    reference.arg("--json");
                    artifact.arg("--json");
                }
                let expected = call(&mut reference, tools, input);
                let actual = call(&mut artifact, tools, input);
                succeeded = expected.status.success();
                passed |= succeeded;
                if let Some(stock) = &stock {
                    let mut command = Command::new(stock);
                    if json {
                        command.arg("--json");
                    }
                    let result = call(&mut command, tools, input);
                    if super::limit::stopped_at_limit(&result, &expected, json) {
                        // Packaged code has to stop there too.
                        assert!(super::limit::stopped_at_limit(&actual, &expected, json));
                        continue;
                    }
                    assert_eq!(
                        (result.status.code(), &result.stdout),
                        (expected.status.code(), &expected.stdout),
                        "stock {name} {input} (json={json})",
                    );
                    if json && !expected.status.success() {
                        let diagnostic = |output: &[u8]| -> serde_json::Value {
                            serde_json::from_slice(output).unwrap()
                        };
                        assert_eq!(
                            diagnostic(&result.stderr),
                            diagnostic(&expected.stderr),
                            "stock {name} {input}",
                        );
                    } else {
                        // Stock text locates some arithmetic failures with a
                        // `line N: ` prefix; the JSON check pins provenance.
                        let mut text = String::from_utf8(result.stderr).unwrap();
                        if !TABLE_OPERATIONS.iter().any(|case| case.0 == name)
                            && let Some((line, rest)) =
                                text.strip_prefix("line ").and_then(|t| t.split_once(": "))
                            && line.parse::<usize>().is_ok()
                        {
                            text = rest.to_owned();
                        }
                        assert_eq!(text.as_bytes(), expected.stderr, "stock {name} {input}");
                    }
                }
                if super::limit::stopped_at_limit(&actual, &expected, json) {
                    continue;
                }
                assert_eq!(
                    (actual.status.code(), actual.stdout, actual.stderr),
                    (expected.status.code(), expected.stdout, expected.stderr),
                    "{backend} {name} {input} (json={json})",
                );
            }
        }
        // Variants cannot be arguments.
        let refused = matches!(name, "variant-in" | "tree-argument");
        assert_eq!(passed, !refused, "{name}: successful inputs");
    };
    // Each case has its own files, and most of its time is a stock build.
    let next = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                while let Some(case) = cases.get(next.fetch_add(1, Ordering::Relaxed)) {
                    check(case);
                }
            });
        }
    });
}
