//! Extents that a declared type fixes, in packaged Cranelift and LLVM builds.
//! Most inputs must fail in the interpreter, for the reason a case names, and
//! the packaged builds must fail alike under a checking allocator.
#![cfg(all(
    feature = "native-cranelift",
    target_os = "linux",
    target_arch = "x86_64",
    target_env = "gnu"
))]

#[path = "support/packaged.rs"]
mod packaged;

use packaged::{Packaged, call, diagnostic, each, text};
use std::process::Command;

/// An input and the failure it needs: an operation and part of its message,
/// or nothing if the run succeeds.
type Input = (&'static str, Option<(&'static str, &'static str)>);
type Case = (&'static str, &'static str, &'static [Input]);

const fn result(message: &'static str) -> Option<(&'static str, &'static str)> {
    Some(("result", message))
}

const RESULTS: &[Case] = &[
    (
        "record",
        "main(p) : ⟨a: Vec Int _⟩ → ⟨a: Vec Int 2⟩ ← p\n",
        &[
            (r#"[{"a":[1,2]}]"#, None),
            (
                r#"[{"a":[1]}]"#,
                result("result: shape [1] does not match expected [2]"),
            ),
            (r#"[{"a":[]}]"#, result("shape [0]")),
        ],
    ),
    (
        "vector",
        "main(xs) : Seq (Vec Int _) → Vec Int 2 ← xs[0]\n",
        &[("[[[1,2]]]", None), ("[[[1,2,3]]]", result("shape [3]"))],
    ),
    (
        // Each output is named, and the first mismatch is reported.
        "several",
        "main(xs) : Seq (Vec Int _) → ⟨a: Vec Int 1 ∥ b: (Vec Int 2, Option (Vec Int 3))⟩ ← ⟨a: xs[0] ∥ b: (xs[1], Some(xs[2]))⟩\n",
        &[
            ("[[[1],[1,2],[1,2,3]]]", None),
            ("[[[],[],[]]]", result("a: shape [0]")),
            ("[[[1],[],[]]]", result("expected [2]")),
            ("[[[1],[1,2],[]]]", result("expected [3]")),
        ],
    ),
    (
        "option",
        "main(p) : ⟨a: Option (Vec Int _)⟩ → ⟨a: Option (Vec Int 2)⟩ ← p\n",
        &[
            (r#"[{"a":null}]"#, None),
            (r#"[{"a":{"some":[1,2]}}]"#, None),
            (r#"[{"a":{"some":[]}}]"#, result("shape [0]")),
        ],
    ),
    (
        "both-cases",
        "main(xs) : Seq (Vec Int _) → Result (Vec Int 2) (Vec Int 3) ← if length(xs) = 1 then Ok(xs[0]) else Err(xs[1])\n",
        &[
            ("[[[1,2]]]", None),
            ("[[[1,2,3]]]", result("expected [2]")),
            // The extent comes before the report of a returned error.
            ("[[[1],[1,2]]]", result("expected [3]")),
            ("[[[1],[1,2,3]]]", result("entry returned Err")),
        ],
    ),
    (
        // The early return has no vector to compare.
        "early-return",
        "g(a) : Seq (Vec Int _) → Result Int String ← if length(a) = 1 then Ok(3) else Err(\"longer than any inline text\")
main(xs) : Seq (Vec Int _) → Result (Vec Int 2, Int) String ←
  n ← g(xs)?
  Ok((xs[0], n))\n",
        &[
            ("[[[1,2]]]", None),
            ("[[[1]]]", result("shape [1]")),
            ("[[[1],[1]]]", result("entry returned Err")),
        ],
    ),
    (
        "transition",
        "step(xs) : Seq (Vec Int _) → Transition (Vec Int _) (Vec Int _) ← if length(xs) = 1 then Continue(xs[0]) else Stop(xs[1])\nmain(xs) : Seq (Vec Int _) → Transition (Vec Int 2) (Vec Int 3) ← step(xs)\n",
        &[
            ("[[[1,2]]]", None),
            ("[[[1],[1,2,3]]]", None),
            ("[[[1,2,3]]]", result("expected [2]")),
            ("[[[1,2],[1,2]]]", result("expected [3]")),
        ],
    ),
    (
        "items",
        "main(xs) : Seq (Vec Int _) → Seq (Vec Int 2) ← xs\n",
        &[
            ("[[]]", None),
            ("[[[1,2],[3,4]]]", None),
            ("[[[1,2],[3,4,5],[6]]]", result("shape [3]")),
            ("[[[1,2],[3,4],[]]]", result("shape [0]")),
        ],
    ),
    (
        // One row is compared completely before the next.
        "item-records",
        "main(xs) : Seq ⟨a: Vec Int _ ∥ s: String ∥ b: Option (Vec Int _)⟩ → Seq ⟨a: Vec Int 1 ∥ s: String ∥ b: Option (Vec Int 2)⟩ ← xs\n",
        &[
            (r#"[[{"a":[1],"s":"x","b":null}]]"#, None),
            (
                r#"[[{"a":[1],"s":"longer than any inline text","b":{"some":[1]}},{"a":[],"s":"","b":null}]]"#,
                result("shape [1] does not match expected [2]"),
            ),
            (
                r#"[[{"a":[1],"s":"x","b":{"some":[1,2]}},{"a":[],"s":"","b":{"some":[]}}]]"#,
                result("shape [0] does not match expected [1]"),
            ),
        ],
    ),
    (
        "map-values",
        "main(m) : Map String (Vec Int _) → Map String (Vec Int 2) ← m\n",
        &[
            ("[[]]", None),
            (r#"[[["b",[1,2]],["a",[3,4]]]]"#, None),
            (
                r#"[[["b",[1,2]],["c",[3]],["a",[1,2,3]]]]"#,
                result("shape ["),
            ),
        ],
    ),
    (
        // A name is the length that its input had.
        "named",
        "main(a, xs) : Vec Int n × Seq (Vec Int _) → ⟨x: Vec Int n ∥ y: (Int, Vec Int n)⟩ ← ⟨x: xs[0] ∥ y: (1, xs[1])⟩\n",
        &[
            ("[[1,2],[[1,2],[3,4]]]", None),
            ("[[],[[],[]]]", None),
            ("[[1,2],[[1],[]]]", result("shape [1] does not match expected [2]")),
            ("[[1,2],[[1,2],[]]]", result("shape [0] does not match expected [2]")),
        ],
    ),
    (
        "named-field",
        "main(p, xs) : ⟨s: String ∥ v: Vec Int n⟩ × Seq (Vec Int _) → Vec Int n ← xs[0]\n",
        &[
            (r#"[{"s":"x","v":[1]},[[5]]]"#, None),
            (r#"[{"s":"x","v":[1]},[[5,6]]]"#, result("expected [1]")),
        ],
    ),
];

const fn input(message: &'static str) -> Option<(&'static str, &'static str)> {
    Some(("input", message))
}

/// Inputs that share a name have one length (bn-f3xbs). The lengths are
/// compared before any argument is decoded, so a mismatch comes before the
/// report of a malformed argument.
const NAMES: &[Case] = &[
    (
        "shared",
        "main(a, b, s) : Vec Int n × Vec Int n × String → Int ← sum(a) + sum(b) + length(s)\n",
        &[
            (r#"[[1,2],[3,4],"longer than any inline text"]"#, None),
            (r#"[[],[],"s"]"#, None),
            (
                r#"[[1],[1,2],"s"]"#,
                input("Nat 'n' from argument 1 axis 0 is 1, but argument 2 axis 0 has 2"),
            ),
            (
                r#"[[],[1],"s"]"#,
                input("is 0, but argument 2 axis 0 has 1"),
            ),
            (
                r#"[[1],[],"s"]"#,
                input("is 1, but argument 2 axis 0 has 0"),
            ),
            // A malformed argument beside a mismatch, and alone.
            (r#"[["x"],[1,2],"s"]"#, input("Nat 'n'")),
            (r#"[[1],[1,2],5]"#, input("Nat 'n'")),
            (r#"[["x"],[1],"s"]"#, input("argument 1: ")),
            (r#"[[1],[1.5],"s"]"#, input("argument 2: ")),
            (r#"[[1],5,"s"]"#, input("argument 2: ")),
            (r#"[5,[1],"s"]"#, input("argument 1: ")),
            (
                r#"[[1],[1,2]]"#,
                input("expected 3 scalar arguments, got 2"),
            ),
            // The number of arguments, and the JSON, come first.
            (
                r#"[[1],[1,2],"s",0]"#,
                input("expected 3 scalar arguments, got 4"),
            ),
            (
                r#"[[1],[1,2]"#,
                input("EOF while parsing a list at line 1 column 10"),
            ),
            (r#"[[1],[1,2],"#, input("EOF while parsing a value")),
            (r#"[[1],[1,2],"s"] 5"#, input("trailing characters")),
            ("{}", input("invalid type: map")),
            ("", input("EOF while parsing a value")),
            // No array gives a length.
            (r#"[5,null,"s"]"#, input("argument 1: cannot infer Nat 'n'")),
        ],
    ),
    (
        // The first of three gives the length.
        "three",
        "main(a, m, b, s, c) : Vec Int n × Vec Int m × Vec Int n × String × Vec Int n → (Int, Int) ← (length(a) + length(b) + length(c), length(m))\n",
        &[
            (r#"[[1],[1,2,3],[2],"s",[3]]"#, None),
            (
                r#"[[1],[],[2,3],"s",[3,4]]"#,
                input("from argument 1 axis 0 is 1, but argument 3 axis 0 has 2"),
            ),
            (
                r#"[[1],[],[2],"s",[]]"#,
                input("from argument 1 axis 0 is 1, but argument 5 axis 0 has 0"),
            ),
            // The next one gives it if the first is malformed.
            (
                r#"[null,[],[2],"s",[]]"#,
                input("from argument 3 axis 0 is 1, but argument 5 axis 0 has 0"),
            ),
        ],
    ),
    (
        // Two names, both wrong: the one found first is reported.
        "two-names",
        "main(a, b, c, d, s) : Vec Int n × Vec Int m × Vec Int m × Vec Int n × String → Int ← sum(a) + sum(b) + sum(c) + sum(d)\n",
        &[
            (r#"[[1],[2,3],[4,5],[6],"s"]"#, None),
            (
                r#"[[1],[2,3],[4],[5,6],"s"]"#,
                input("Nat 'm' from argument 2"),
            ),
            (
                r#"[[1],[2,3],[4,5],[],"s"]"#,
                input("Nat 'n' from argument 1"),
            ),
        ],
    ),
    (
        "fields",
        "main(p) : ⟨a: Vec Int n ∥ s: String ∥ b: Vec Int n⟩ → String ← f\"{sum(p.a)} {sum(p.b)} {p.s}\"\n",
        &[
            (
                r#"[{"a":[1],"s":"longer than any inline text","b":[2]}]"#,
                None,
            ),
            // The order of the signature, not of the input.
            (
                r#"[{"b":[2,3],"s":"x","a":[1]}]"#,
                input("Nat 'n' from argument 1.a axis 0 is 1, but argument 1.b axis 0 has 2"),
            ),
            (
                r#"[{"a":[1],"s":"x"}]"#,
                input("argument 1: expected ⟨a: Vec Int 1 ∥ s: String ∥ b: Vec Int 1⟩"),
            ),
            (
                r#"[{"a":[1],"b":[1],"c":1}]"#,
                input("argument 1: expected ⟨a: Vec Int 1"),
            ),
            (r#"[{"s":"x"}]"#, input("argument 1: cannot infer Nat 'n'")),
            (r#"[{"a":[1],"b":[],"c":1}]"#, input("Nat 'n'")),
            (r#"[[[1],[2]]]"#, input("argument 1: ")),
        ],
    ),
    (
        // An array and a field share a name. The program takes the item at
        // the last argument, and would fail on 7.
        "array-and-field",
        "main(a, r, k) : Vec Int n × ⟨t: String ∥ v: Vec Int n⟩ × Int → Int ← length(a) + r.v[k]\n",
        &[
            (r#"[[1],{"t":"x","v":[4]},0]"#, None),
            (r#"[[1],{"t":"x","v":[4]},7]"#, Some(("index", ""))),
            (
                r#"[[1],{"t":"x","v":[4,5]},7]"#,
                input("Nat 'n' from argument 1 axis 0 is 1, but argument 2.v axis 0 has 2"),
            ),
            (r#"[[1],{"t":"x","v":[4,5]},"k"]"#, input("Nat 'n'")),
            (r#"[[1],{"t":5,"v":[4,5]},0]"#, input("Nat 'n'")),
            (
                r#"[["x"],{"t":5,"v":[4]},"k"]"#,
                input("argument 1: expected Int"),
            ),
            (
                r#"[[1],{"t":5,"v":[4]},"k"]"#,
                input("argument 2: field t: "),
            ),
            (
                r#"[[1],{"v":[4]},"k"]"#,
                input("argument 2: expected ⟨t: String ∥ v: Vec Int 1⟩"),
            ),
        ],
    ),
    (
        // The type in a message has the lengths, at every level, and the text
        // of the other types.
        "types",
        "main(a, p) : Vec Int n × (⟨x: Vec Int n ∥ i: Int[0..9]⟩, Vec Int 2, ⟨o: Option Int ∥ m: Map String Int ∥ q: Seq (Int, String) ∥ u: Unit ∥ y: (Vec Int n, Seq Bool)⟩) → Int ← length(a) + length(p.2.y.0)\n",
        &[
            (
                r#"[[1],5]"#,
                input("argument 2: expected (⟨x: Vec Int 1 ∥ i: Int[0..9]⟩, Vec Int 2, "),
            ),
            (
                r#"[[1],[5,[1,2],6]]"#,
                input("member 1: expected ⟨x: Vec Int 1 ∥ i: Int[0..9]⟩"),
            ),
            (r#"[[1],[{"x":[1],"i":10},[1,2],6]]"#, input("Int[0..9]")),
            (r#"[[1],[{"x":[1],"i":1},[1],6]]"#, input("member 2: ")),
            (
                r#"[[1],[{"x":[1],"i":1},[1,2],6]]"#,
                input("member 3: expected ⟨o: Option Int ∥ m: Map String Int"),
            ),
        ],
    ),
    (
        "nested",
        "main(p, q) : (String, ⟨x: (Vec Int n, Int) ∥ y: Vec Int m⟩) × (Vec Int m, Vec Int n) → (Int, Vec Int n, Vec Int m) ← (p.1.x.1, q.1, p.1.y)\n",
        &[
            (r#"[["s",{"x":[[1],2],"y":[]}],[[],[3]]]"#, None),
            (
                r#"[["s",{"x":[[1],2],"y":[]}],[[],[3,4]]]"#,
                input("Nat 'n' from argument 1.1.x.0 axis 0 is 1, but argument 2.1 axis 0 has 2"),
            ),
            (
                r#"[["s",{"x":[[1],2],"y":[]}],[[5],[3,4]]]"#,
                input("Nat 'm' from argument 1.1.y axis 0 is 0, but argument 2.0 axis 0 has 1"),
            ),
            // Too few and too many members.
            (r#"[["s"],[[5],[3,4]]]"#, input("argument 1: ")),
            (
                r#"[["s",{"x":[[1],2],"y":[]}],[[],[3],[4]]]"#,
                input("argument 2: "),
            ),
        ],
    ),
    (
        // The result has the length that all of them have.
        "result",
        "main(a, b, xs) : Vec Int n × Vec Int n × Seq (Vec Int _) → Vec Int n ← xs[length(b) - 1]\n",
        &[
            ("[[1],[2],[[3]]]", None),
            (
                "[[1],[2],[[3,4]]]",
                result("shape [2] does not match expected [1]"),
            ),
            ("[[1],[2,3],[[3,4],[5,6]]]", input("Nat 'n'")),
        ],
    ),
];

/// A name that only one input has. Every length is found before any argument is
/// decoded, so a missing one comes before a malformed argument (bn-2jtn4).
const NAMES_USED_ONCE: &[Case] = &[
    (
        "once-later",
        "main(s, a) : String × Vec Int n → Int ← sum(a)\n",
        &[
            (r#"["s",[1,2]]"#, None),
            (r#"["s",[]]"#, None),
            (
                "[5,6]",
                input("argument 2: cannot infer Nat 'n' from empty input axes"),
            ),
            ("[5,[1]]", input("argument 1: expected String")),
            (r#"["s",["x"]]"#, input("argument 2: expected Int")),
            (r#"["s",null]"#, input("argument 2: cannot infer Nat 'n'")),
        ],
    ),
    (
        "once-field",
        "main(p, s) : ⟨v: Vec Int n ∥ s: String⟩ × String → Int ← sum(p.v)\n",
        &[
            (r#"[{"v":[1,2],"s":"a"},"x"]"#, None),
            (
                r#"[{"v":[1,2]},"x"]"#,
                input("argument 1: expected ⟨v: Vec Int 2 ∥ s: String⟩"),
            ),
            (
                r#"[{"v":[],"s":"a","t":1},"x"]"#,
                input("argument 1: expected ⟨v: Vec Int 0 ∥ s: String⟩"),
            ),
            (
                r#"[{"s":"a"},"x"]"#,
                input("argument 1: cannot infer Nat 'n'"),
            ),
            (r#"[5,"x"]"#, input("argument 1: cannot infer Nat 'n'")),
        ],
    ),
    (
        "once-result",
        "main(a, xs) : Vec Int n × Seq (Vec Int _) → Vec Int n ← xs[0]\n",
        &[
            ("[[1,2],[[3,4]]]", None),
            (
                "[[1,2],[[3]]]",
                result("shape [1] does not match expected [2]"),
            ),
            ("[3,[]]", input("argument 1: cannot infer Nat 'n'")),
            ("[0,0]", input("argument 1: cannot infer Nat 'n'")),
        ],
    ),
    (
        // One name is shared, and one is used once.
        "once-and-shared",
        "main(a, p, b) : Vec Int n × ⟨v: Vec Int m ∥ w: Vec Int n⟩ × Vec Int k → Int ← sum(a) + sum(p.v) + length(b)\n",
        &[
            (r#"[[1],{"v":[1,2],"w":[3]},[]]"#, None),
            (
                r#"[[1],{"v":[1,2],"w":[3],"x":0},[]]"#,
                input("argument 2: expected ⟨v: Vec Int 2 ∥ w: Vec Int 1⟩"),
            ),
            (
                r#"[[1],{"v":5,"w":[3]},6]"#,
                input("argument 2: cannot infer Nat 'm'"),
            ),
            (
                r#"[["x"],{"v":[],"w":[3]},6]"#,
                input("argument 3: cannot infer Nat 'k'"),
            ),
            (
                r#"[[1],{"v":5,"w":[3,4]},6]"#,
                input("Nat 'n' from argument 1"),
            ),
        ],
    ),
    (
        // A single vector also takes plain numbers.
        "once-alone",
        "type Total ← Total(Int) | Empty\nmain(a) : Vec Int n → Total ← Total(sum(a))\n",
        &[
            ("[[1,2]]", None),
            ("1 2", None),
            ("5", None),
            ("", None),
            ("[]", input("expected 1 scalar arguments, got 0")),
            (
                "[5]",
                input("argument 1: expected a JSON array for a dense axis; "),
            ),
            ("[[1],[2]]", input("expected 1 scalar arguments, got 2")),
            (r#"[["x"]]"#, input("argument 1: expected Int")),
            (
                "x",
                input("expected numbers or a JSON argument array, got 'x'"),
            ),
        ],
    ),
];

const STEPS: &[Case] = &[
    (
        // A program can compare lengths itself, and then returns its own error.
        "own-names",
        "main(a, b, s) : Vec Int n × Vec Int m × String → Result Int String ← if length(a) = length(b) then Ok(sum(a) + sum(b)) else Err(\"lengths differ\")\n",
        &[
            (r#"[[1,2],[3,4],"s"]"#, None),
            (r#"[[1],[3,4],"s"]"#, result("lengths differ")),
        ],
    ),
    (
        "map-insert",
        "main(m, a) : Map String (Vec Int 2) × Vec Int _ → Map String (Vec Int 2) ← mapInsert(\"k\", a, m)\n",
        &[
            ("[[],[1,2]]", None),
            (r#"[[["j",[1,2]]],[1]]"#, Some(("mapInsert", "shape [1]"))),
        ],
    ),
    (
        "map-insert-in-loop",
        "main(xs, m) : Seq (Vec Int _) × Map Int (Vec Int 2) → Map Int (Vec Int 2) ← fold((t, x) ↦ mapInsert(length(t), x, t), m, xs)\n",
        &[
            ("[[[1,2],[3,4]],[]]", None),
            ("[[[1,2],[3,4],[5]],[]]", Some(("mapInsert", "shape [1]"))),
        ],
    ),
    (
        "ascription",
        "two(a) : Vec Int _ → Vec Int 2 ← a
main(xs) : Seq (Vec Int _) → Seq Int ← map(x ↦ sum(two(x)), xs)\n",
        &[
            ("[[[1,2],[3,4]]]", None),
            ("[[[1,2],[3]]]", Some(("type ascription", "shape [1]"))),
        ],
    ),
];

/// Extents inside a value. Each input with two wrong lengths needs the first
/// one that the interpreter meets.
const INSIDE: &[Case] = &[
    (
        "ascription-record",
        "two(p) : ⟨a: Vec Int _ ∥ s: String ∥ b: Option (Vec Int _)⟩ → ⟨a: Vec Int 2 ∥ s: String ∥ b: Option (Vec Int 0)⟩ ← p
main(p) : ⟨a: Vec Int _ ∥ s: String ∥ b: Option (Vec Int _)⟩ → String ← two(p).s\n",
        &[
            (r#"[{"a":[1,2],"s":"longer than any inline text","b":{"some":[]}}]"#, None),
            (r#"[{"a":[1,2],"s":"x","b":null}]"#, None),
            (
                r#"[{"a":[],"s":"longer than any inline text","b":{"some":[1]}}]"#,
                Some(("type ascription", "shape [0] does not match expected [2]")),
            ),
            (
                r#"[{"a":[1,2],"s":"x","b":{"some":[1]}}]"#,
                Some(("type ascription", "shape [1] does not match expected [0]")),
            ),
        ],
    ),
    (
        "ascription-items",
        "two(p) : Seq (String, Vec Int _) → Seq (String, Vec Int 2) ← p
main(p) : Seq (String, Vec Int _) → Int ← length(two(p))\n",
        &[
            ("[[]]", None),
            (r#"[[["longer than any inline text",[1,2]],["",[3,4]]]]"#, None),
            (
                r#"[[["longer than any inline text",[1,2]],["",[3]],["",[]]]]"#,
                Some(("type ascription", "shape [1]")),
            ),
        ],
    ),
    (
        // The result does not need the lane that is compared.
        "array-to-seq",
        "two(p, s) : (Vec Int 2, Vec Int _) × String → (Seq Int, Vec Int 3) ← p
main(p) : (Vec Int 2, Vec Int _) → Seq Int ← two(p, \"\").0\n",
        &[
            ("[[[1,2],[1,2,3]]]", None),
            ("[[[1,2],[1]]]", Some(("array to Seq", "shape [1]"))),
        ],
    ),
    (
        // A plain constructor gives its arguments their types first.
        "payload",
        "type Box ← Box(Option (Vec Int 2), String)
main(xs, s) : Seq (Vec Int _) × String → String ←
  match Box(Some(xs[0]), s)
    Box(_, t) → t\n",
        &[
            (r#"[[[1,2]],"longer than any inline text"]"#, None),
            (
                r#"[[[1]],"longer than any inline text"]"#,
                Some(("type ascription", "shape [1] does not match expected [2]")),
            ),
        ],
    ),
    (
        "constructor",
        "pub opaque type Box[a, b] ← BoxValue(Type a, String, Type b)
put(xs, s) : Seq (Vec Int _) × String → Box[Option (Vec Int 2), Vec Int 1] ← BoxValue(Some(xs[0]), s, xs[1])
main(xs, s) : Seq (Vec Int _) × String → String ←
  match put(xs, s)
    BoxValue(_, t, _) → t\n",
        &[
            (r#"[[[1,2],[1]],"longer than any inline text"]"#, None),
            (
                r#"[[[1],[]],"longer than any inline text"]"#,
                Some(("constructor", "shape [1] does not match expected [2]")),
            ),
            (
                r#"[[[1,2],[]],"x"]"#,
                Some(("constructor", "shape [0] does not match expected [1]")),
            ),
        ],
    ),
    (
        // The vector comes first, so its own comparison has to stay in order.
        "constructor-order",
        "pub opaque type Box[a, b] ← BoxValue(Type a, Type b)
put(xs, ys) : Seq (Vec Int _) × Seq (Vec Int _) → Box[Vec Int 1, Seq (Vec Int 2)] ← BoxValue(xs[0], ys)
main(xs, ys) : Seq (Vec Int _) × Seq (Vec Int _) → Int ←
  match put(xs, ys)
    BoxValue(a, b) → length(a) + length(b)\n",
        &[
            ("[[[1]],[[1,2]]]", None),
            (
                "[[[]],[[1]]]",
                Some(("constructor", "shape [0] does not match expected [1]")),
            ),
            (
                "[[[1]],[[1,2],[1]]]",
                Some(("constructor", "shape [1] does not match expected [2]")),
            ),
        ],
    ),
    (
        // The order of the updates, not of the fields. One field is not read.
        "update",
        "main(r, xs) : ⟨a: Vec Int 2 ∥ b: Vec Int 1 ∥ s: String⟩ × Seq (Vec Int _) → String ← ⟨r ∥ b: xs[0] ∥ a: xs[1]⟩.s\n",
        &[
            (r#"[{"a":[1,2],"b":[1],"s":"longer than any inline text"},[[1],[3,4]]]"#, None),
            (
                r#"[{"a":[1,2],"b":[1],"s":"longer than any inline text"},[[],[3]]]"#,
                Some(("record update", "field b: shape [0] does not match expected [1]")),
            ),
            (
                r#"[{"a":[1,2],"b":[1],"s":"x"},[[1],[3]]]"#,
                Some(("record update", "field a: shape [1] does not match expected [2]")),
            ),
        ],
    ),
    (
        "update-in-loop",
        "main(r, xs) : ⟨a: Vec Int 2 ∥ s: String⟩ × Seq (Vec Int _) → ⟨a: Vec Int 2 ∥ s: String⟩ ← fold((r, x) ↦ ⟨r ∥ a: x ∥ s: f\"{r.s}, more text\"⟩, r, xs)\n",
        &[
            (r#"[{"a":[1,2],"s":"x"},[[3,4],[5,6]]]"#, None),
            (
                r#"[{"a":[1,2],"s":"x"},[[3,4],[5],[6,7]]]"#,
                Some(("record update", "field a: shape [1]")),
            ),
        ],
    ),
    (
        // The last state has the right length, so only the loop can tell.
        "fold",
        "main(xs, z) : Seq (Vec Int _) × Vec Int 2 → Vec Int 2 ← fold((s, x) ↦ x, z, xs)\n",
        &[
            ("[[],[0,0]]", None),
            ("[[[1,2],[3,4]],[0,0]]", None),
            ("[[[1],[3,4]],[0,0]]", Some(("fold", "shape [1]"))),
        ],
    ),
    (
        "fold-empty",
        "main(xs, z) : Seq (Vec Int _) × Vec Int 0 → Int ← length(fold((s, x) ↦ (Some(x), f\"{s.1}, more text\"), (Some(z), \"\"), xs).1)\n",
        &[
            ("[[[],[]],[]]", None),
            ("[[[],[1]],[]]", Some(("fold", "expected [0]"))),
        ],
    ),
    (
        "fold-items",
        "main(xs, z) : Seq (Seq (Vec Int _)) × Seq (Vec Int 2) → Int ← length(fold((s, x) ↦ x, z, xs))\n",
        &[
            ("[[[[1,2]],[[1,2],[3,4]]],[]]", None),
            ("[[[[1,2],[3]],[]],[]]", Some(("fold", "shape [1]"))),
        ],
    ),
    (
        "iterate",
        "main(xs, z) : Seq (Vec Int _) × Vec Int 2 → Vec Int 2 ← iterate(s ↦ xs[sum(s)], length(xs), z)\n",
        &[
            ("[[[1,0],[1,0]],[0,0]]", None),
            ("[[[1,0],[0]],[0,0]]", Some(("iterate", "shape [1]"))),
        ],
    ),
    (
        "fold-while",
        "main(xs, z) : Seq (Vec Int _) × Vec Int 2 → Vec Int 2 ← foldWhile((s, x) ↦ if sum(x) = 9 then Stop(x) else Continue(x), z, xs)\n",
        &[
            ("[[[1,2],[9,0],[1]],[0,0]]", None),
            ("[[[1,2],[9],[1,2]],[0,0]]", Some(("foldWhile", "shape [1]"))),
            ("[[[1,2],[],[9,0]],[0,0]]", Some(("foldWhile", "shape [0]"))),
        ],
    ),
    (
        "loop-fuel",
        "main(xs, z) : Seq (Vec Int _) × (Int, Vec Int 2) → Result (Int, Vec Int 2) (Int, Vec Int 2) ← loopFuel(s ↦ if sum(xs[s.0]) = 9 then Stop((s.0, xs[s.0])) else Continue((s.0 + 1, xs[s.0])), 2, z)\n",
        &[
            ("[[[1,2],[9,0]],[0,[0,0]]]", None),
            (
                "[[[1,2],[3,4]],[0,[0,0]]]",
                result("entry returned Err"),
            ),
            ("[[[1,2],[9]],[0,[0,0]]]", Some(("loopFuel", "shape [1]"))),
            ("[[[1],[9,0]],[0,[0,0]]]", Some(("loopFuel", "shape [1]"))),
        ],
    ),
    (
        // Stop holds an array of another length, stored like the state. It has
        // nothing to compare with, but a Continue has.
        "stop-other-extent",
        "step(xs, s) : Seq (Vec Int _) × (Int, Vec Int 2) → Transition (Int, Vec Int _) (Int, Vec Int 3) ← if s.0 = 2 then Stop((s.0, [1, 2, 3])) else Continue((s.0 + 1, xs[s.0]))\nmain(xs, z) : Seq (Vec Int _) × Vec Int 2 → Result (Int, Vec Int 3) (Int, Vec Int 2) ← loopFuel(s ↦ step(xs, s), 5, (0, z))\n",
        &[
            ("[[[1,2],[9,0]],[0,0]]", None),
            ("[[[1,2],[9]],[0,0]]", Some(("loopFuel", "shape [1]"))),
            ("[[[1,2,3],[9,0]],[0,0]]", Some(("loopFuel", "shape [3]"))),
        ],
    ),
    (
        // Continue proves its length and Stop does not.
        "stop-loose",
        "main(xs, z) : Seq (Vec Int _) × Vec Int 2 → Vec Int 2 ← foldWhile((s, x) ↦ if sum(x) = 9 then Stop(x) else Continue([s[1], sum(x)]), z, xs)\n",
        &[
            ("[[[1,2,3],[9,0],[1]],[0,0]]", None),
            ("[[[1,2,3],[9],[1,2]],[0,0]]", Some(("foldWhile", "shape [1]"))),
            ("[[[],[1]],[0,0]]", None),
        ],
    ),
    (
        // The other way round.
        "continue-loose",
        "main(xs, z) : Seq (Vec Int _) × Vec Int 2 → Vec Int 2 ← foldWhile((s, x) ↦ if sum(x) = 9 then Stop([s[1], 7]) else Continue(x), z, xs)\n",
        &[
            ("[[[1,2],[9,0,0],[1]],[0,0]]", None),
            ("[[[1],[9]],[0,0]]", Some(("foldWhile", "shape [1]"))),
        ],
    ),
    (
        "try-fold",
        "main(xs, z) : Seq (Vec Int _) × Vec Int 2 → Result (Vec Int 2, String) String ← tryFold((s, x) ↦ if length(x) = 9 then Err(\"longer than any inline text\") else Ok((x, f\"{s.1}, more text\")), (z, \"\"), xs)\n",
        &[
            ("[[],[0,0]]", None),
            ("[[[1,2],[3,4]],[0,0]]", None),
            ("[[[1],[3,4]],[0,0]]", Some(("tryFold", "shape [1]"))),
            // Whichever comes first ends the loop.
            (
                "[[[1,2],[1,2,3,4,5,6,7,8,9],[1]],[0,0]]",
                result("entry returned Err"),
            ),
            (
                "[[[1,2],[1],[1,2,3,4,5,6,7,8,9]],[0,0]]",
                Some(("tryFold", "shape [1]")),
            ),
        ],
    ),
    (
        // The check comes after a failure of the body and before the next one.
        "try-fold-order",
        "main(xs, z) : Seq (Vec Int _) × Vec Int 2 → Result (Vec Int 2) String ← tryFold((s, x) ↦ if x[0] = 9 then Err(\"nine\") else Ok(x), z, xs)\n",
        &[
            ("[[[1,2]],[0,0]]", None),
            ("[[[1],[]],[0,0]]", Some(("tryFold", "shape [1]"))),
            ("[[[],[1]],[0,0]]", Some(("index", "index 0 is out of bounds"))),
        ],
    ),
    (
        // The body returns a type without the text, so its lanes differ.
        "fold-narrow",
        "main(xs, t, z) : Seq (Vec Int _) × Option String × Vec Int 2 → (Option String, Vec Int 2) ← fold((s, x) ↦ (None(), x), (t, z), xs)\n",
        &[
            (r#"[[],{"some":"longer than any inline text"},[0,0]]"#, None),
            (r#"[[[1,2]],{"some":"longer than any inline text"},[0,0]]"#, None),
            (
                r#"[[[1],[1,2]],{"some":"longer than any inline text"},[0,0]]"#,
                Some(("fold", "shape [1]")),
            ),
        ],
    ),
    (
        // Nothing but the comparison reads the first map after the second
        // insertion, which must not take it over.
        "compared-later",
        "main(xs, r) : Seq (Vec Int _) × ⟨m: Map String (Vec Int 2) ∥ s: String⟩ → (Int, String) ←
  a ← mapInsert(\"a\", xs[0], mapFromEntries([(\"longer than any inline key\", xs[1])]))
  b ← mapInsert(\"b\", xs[1], a)
  (length(b), ⟨r ∥ m: a⟩.s)\n",
        &[
            (r#"[[[1,2],[3,4]],{"m":[],"s":"longer than any inline text"}]"#, None),
            (
                r#"[[[1],[3,4]],{"m":[],"s":"longer than any inline text"}]"#,
                Some(("record update", "field m: shape [1]")),
            ),
        ],
    ),
    (
        "compared-later-as-seq",
        "keep(p, s) : (Map String (Vec Int 2), Seq Int) × String → String ← s
main(xs, m, v) : Seq (Vec Int _) × Map String (Vec Int _) × Vec Int 2 → (Int, String) ←
  a ← mapInsert(\"a\", xs[0], m)
  b ← mapInsert(\"b\", xs[1], a)
  (length(b), keep((a, v), \"longer than any inline text\"))\n",
        &[
            ("[[[1,2],[3,4]],[],[0,0]]", None),
            ("[[[1],[3,4]],[],[0,0]]", Some(("array to Seq", "shape [1]"))),
        ],
    ),
    (
        "loop-in-loop",
        "main(xs, z) : Seq (Vec Int _) × Vec Int 2 → Int ← fold((n, x) ↦ n + sum(fold((s, y) ↦ y, z, xs)), 0, xs)\n",
        &[
            ("[[[1,2],[3,4]],[0,0]]", None),
            ("[[[1],[3,4]],[0,0]]", Some(("fold", "shape [1]"))),
        ],
    ),
];

/// A task runs in a function of its own, and its values cross between tasks.
const TASKS: &[Case] = &[
    (
        "task-try-fold",
        "use std.task as task
work(xs, z, unit) ← tryFold((s, x) ↦ if length(x) = 9 then Err(\"nine\") else Ok(x), z, xs)
run(xs, z, unit) ←
  h ← task.spawn(work(xs, z), [])
  task.join(h)
main(xs, z) : Seq (Vec Int _) × Vec Int 2 → Option (Result (Vec Int 2) String) ← task.scope(run(xs, z))\n",
        &[
            ("[[[1,2]],[0,0]]", None),
            (
                "[[[1],[1,2]],[0,0]]",
                Some((
                    "tryFold",
                    "shape [1] does not match expected [2] [task root/0]",
                )),
            ),
        ],
    ),
    (
        // The body of the second task fails, on its own stack.
        "task-body",
        "use std.task as task
two(a) : Vec Int _ → Vec Int 2 ← a
work(xs, k, unit) ← (f\"task {k} holds a text\", sum(two(xs[k])))
run(xs, unit) ←
  a ← task.spawn(work(xs, 0), [])
  b ← task.spawn(work(xs, 1), [])
  x ← task.join(a)
  y ← task.join(b)
  (x, y)
main(xs) : Seq (Vec Int _) → (Option (String, Int), Option (String, Int)) ← task.scope(run(xs))\n",
        &[
            ("[[[1,2],[3,4]]]", None),
            (
                "[[[1,2],[3]]]",
                Some((
                    "type ascription",
                    "shape [1] does not match expected [2] [task root/1]",
                )),
            ),
            ("[[[],[3]]]", Some(("type ascription", "[task root/0]"))),
        ],
    ),
    (
        // Counted as a comparison of a step, which an ascription is not.
        "task-insert",
        "use std.task as task
work(m, xs, unit) ← mapInsert(\"k\", xs[0], m)
run(m, xs, unit) ←
  h ← task.spawn(work(m, xs), [])
  task.join(h)
main(m, xs) : Map String (Vec Int 2) × Seq (Vec Int _) → Option (Map String (Vec Int 2)) ← task.scope(run(m, xs))\n",
        &[
            (r#"[[["j",[5,6]]],[[1,2]]]"#, None),
            (
                r#"[[["j",[5,6]]],[[1]]]"#,
                Some((
                    "mapInsert",
                    "shape [1] does not match expected [2] [task root/0]",
                )),
            ),
        ],
    ),
    (
        "task-join",
        "use std.task as task
work(xs, unit) ← xs[0]
run(xs, unit) ←
  h ← task.spawn(work(xs), [])
  task.join(h)
main(xs) : Seq (Vec Int _) → Option (Vec Int 2) ← task.scope(run(xs))\n",
        &[
            ("[[[1,2]]]", None),
            (
                "[[[1]]]",
                result("result: shape [1] does not match expected [2]"),
            ),
            ("[[[]]]", result("shape [0]")),
        ],
    ),
    (
        "task-scope",
        "use std.task as task
inner(xs, unit) ← xs[0]
two(xs) : Seq (Vec Int _) → Vec Int 2 ← task.scope(inner(xs))
main(xs) : Seq (Vec Int _) → Int ← sum(two(xs))\n",
        &[
            ("[[[1,2]]]", None),
            ("[[[1]]]", Some(("type ascription", "shape [1]"))),
        ],
    ),
    (
        // The type of this channel fixes nothing, so only the result does.
        "task-channel",
        "use std.task as task
run(xs, unit) ←
  c ← task.channel(1, xs[0])
  _ ← discard(task.send(c.sender, xs[1]))
  task.receive(c.receiver)
main(xs) : Seq (Vec Int _) → Option (Vec Int 2) ← task.scope(run(xs))\n",
        &[
            ("[[[1],[1,2]]]", None),
            ("[[[1,2],[1]]]", result("shape [1]")),
        ],
    ),
];

fn verify(cases: &[Case]) {
    let packaged = Packaged::new();
    each(cases, |(name, source, inputs)| {
        check(&packaged, name, source, inputs, None);
    });
}

/// With `printed`, build for effects and require that output first.
fn check(packaged: &Packaged, name: &str, source: &str, inputs: &[Input], printed: Option<&str>) {
    let mut program = packaged.program(name, source);
    program.effects = printed.is_some();
    let cases: Vec<_> = inputs.iter().map(|&(input, _)| ("", input)).collect();
    for ((input, expected), run) in inputs.iter().zip(packaged.compare(&program, &cases)) {
        let context = format!("{name} {input}: {run:?}");
        assert_eq!(run.status.success(), expected.is_none(), "{context}");
        if let Some((operation, message)) = expected {
            let failure = diagnostic(&run);
            assert_eq!(failure["operation"], *operation, "{context}");
            let reported = failure["message"].as_str().unwrap();
            assert!(reported.contains(message), "{context}");
        }
        if let Some(printed) = printed {
            assert!(text(&run.stdout).starts_with(printed), "{context}");
        }
    }
}

#[test]
fn results_keep_their_declared_extents() {
    verify(RESULTS);
}

#[test]
fn inputs_that_share_a_name_have_one_length() {
    verify(NAMES);
}

#[test]
fn a_name_used_once_fails_like_the_interpreter() {
    verify(NAMES_USED_ONCE);
}

/// The lengths are compared before the program starts, so it prints nothing.
#[test]
fn a_shared_name_is_compared_before_effects() {
    let packaged = Packaged::new();
    let source = "use std.io (printOrFail)
main(a, b, s) : Vec Int n × Vec Int n × String → Int ←
  printOrFail(s)
  sum(a) + sum(b)\n";
    let good: &[Input] = &[(r#"[[1],[2],"one"]"#, None)];
    check(&packaged, "names-effects", source, good, Some("one"));
    let bad: &[Input] = &[
        (r#"[[1],[2,3],"one"]"#, input("Nat 'n'")),
        (r#"[[1],["x"],"one"]"#, input("argument 2: ")),
        (r#"[[1],[2,3],1]"#, input("Nat 'n'")),
    ];
    let mut program = packaged.program("names-effects-refused", source);
    program.effects = true;
    let cases: Vec<_> = bad.iter().map(|&(input, _)| ("", input)).collect();
    for ((given, expected), run) in bad.iter().zip(packaged.compare(&program, &cases)) {
        let (operation, message) = expected.unwrap();
        assert!(run.stdout.is_empty(), "{given}: {run:?}");
        let failure = diagnostic(&run);
        assert_eq!(failure["operation"], operation, "{given}");
        assert!(failure["message"].as_str().unwrap().contains(message));
    }
}

#[test]
fn steps_keep_their_declared_extents() {
    verify(STEPS);
}

#[test]
fn steps_keep_the_extents_inside_their_values() {
    verify(INSIDE);
}

/// Everything printed before the end stays printed.
#[test]
fn effects_come_before_the_result_is_checked() {
    let packaged = Packaged::new();
    let source = "use std.io (printOrFail as print)
main(p) : ⟨a: Vec Int _ ∥ s: String⟩ → ⟨a: Vec Int 2 ∥ s: String⟩ ←
  _ ← print(\"one\")
  _ ← print(\"two\")
  p\n";
    let inputs: &[Input] = &[
        (r#"[{"a":[1,2],"s":"x"}]"#, None),
        (
            r#"[{"a":[1],"s":"longer than any inline text"}]"#,
            result("shape [1]"),
        ),
    ];
    check(&packaged, "effects", source, inputs, Some("one\ntwo"));
}

#[test]
fn tasks_keep_their_declared_extents() {
    let packaged = Packaged::new();
    each(TASKS, |(name, source, inputs)| {
        check(&packaged, name, source, inputs, Some(""));
    });
}

/// The type of a channel fixes what its sample fixes. `send` compares each
/// message with it before the message is offered, so `receive` returns only what
/// its type says (bn-153bj). Programs built with Rust do the same.
#[test]
fn a_message_fits_the_type_of_its_channel() {
    let packaged = Packaged::new();
    let program = |ty: &str, sample: &str, message: &str, result: &str| {
        format!(
            "use std.task as task
put(s, xs, unit) ← discard(task.send(s, {message}))
run(k, xs, unit) ←
  c ← task.channel(2, {sample})
  _ ← task.spawn(put(c.sender, xs), [])
  {result}
main(k, xs) : Seq (Vec Int 2) × Seq (Vec Int _) → {ty} ← task.scope(run(k, xs))\n"
        )
    };
    let receive = "task.receive(c.receiver)";
    let send = "task.send(c.sender, xs[0])";
    let cases = [
        (
            "sent",
            program("Option (Vec Int 2)", "[7, 8]", "xs[0]", receive),
        ),
        (
            "sent-items",
            program("Option (Seq (Vec Int 2))", "k", "xs", receive),
        ),
        (
            "sent-nested",
            program(
                "Option (String, Option (Vec Int 2))",
                "(\"\", Some([7, 8]))",
                "(\"m\", Some(xs[0]))",
                receive,
            ),
        ),
        (
            "sent-record",
            program(
                "Option (⟨a: Int ∥ v: Vec Int 2⟩)",
                "⟨a: 1 ∥ v: [7, 8]⟩",
                "⟨a: 5 ∥ v: xs[0]⟩",
                receive,
            ),
        ),
        (
            // Nobody receives, so this waits for ever unless it fails first.
            "full",
            program(
                "Int",
                "[7, 8]",
                "[1, 2]",
                &format!("_ ← task.yield()\n  _ ← task.send(c.sender, [3, 4])\n  _ ← {send}\n  1"),
            ),
        ),
        (
            // A closed channel gives a message back under its own type.
            "closed",
            program(
                "Option (Vec Int 2)",
                "[7, 8]",
                "[1, 2]",
                &format!(
                    "_ ← task.closeReceive(c.receiver)\n  match {send}\n    Ok(_) → None()\n    Err(v) → Some(v)"
                ),
            ),
        ),
    ];
    let inputs = [
        ("[[[5,6]],[[1,2]]]", None),
        ("[[[5,6]],[[1]]]", Some("[1]")),
        ("[[[5,6]],[[]]]", Some("[0]")),
        ("[[[5,6]],[[1,2,3],[1,2]]]", Some("[3]")),
    ];
    each(&cases, |(name, source)| {
        let mut program = packaged.program(name, source);
        program.effects = true;
        let runs = packaged.compare(&program, &inputs.map(|(input, _)| ("", input)));
        for (run, (input, wrong)) in runs.iter().zip(inputs) {
            let Some(wrong) = wrong else {
                // The full channel then waits for ever.
                assert_eq!(run.status.success(), *name != "full", "{name}: {run:?}");
                continue;
            };
            let record = diagnostic(run);
            let message = record["message"].as_str().unwrap();
            let expected = format!("shape {wrong} does not match expected [2]");
            assert!(message.starts_with(&expected), "{name} {input}: {record}");
            assert_eq!(record["class"], "precondition", "{name} {input}");
            assert_eq!(record["operation"], "send", "{name} {input}");
        }
    });
}

/// Items of a list need not have one length, so a length that only some of them
/// prove is none of its type (bn-207x4). Rows of an array still need one.
#[test]
fn a_list_of_unlike_vectors_claims_no_length() {
    const CASES: &[Case] = &[
        (
            "literal-last",
            "main(v, s) : Vec Int _ × String → Seq (Seq Int) ← fold((t, i) ↦ [..t, v, [i]], [], [7, 8])\n",
            &[
                ("[[5,6],\"s\"]", None),
                ("[[5],\"s\"]", None),
                ("[[],\"s\"]", None),
            ],
        ),
        (
            "literal-first",
            "main(v, s) : Vec Int _ × String → Seq (Seq Int) ← fold((t, i) ↦ [..t, [i], v], [], [7, 8])\n",
            &[("[[5,6],\"s\"]", None)],
        ),
        (
            "matrices",
            "main(m, s) : Matrix Int _ _ × String → Seq (Matrix Int _ _) ← fold((t, i) ↦ [..t, m, [[i]]], [], [7])\n",
            &[("[[[5,6]],\"s\"]", None), ("[[[5],[6]],\"s\"]", None)],
        ),
        (
            // All of them prove this one.
            "alike",
            "main(v, s) : Vec Int 2 × String → Seq (Vec Int 2) ← fold((t, i) ↦ [..t, v, [i, i]], [], [7, 8])\n",
            &[("[[5,6],\"s\"]", None)],
        ),
        (
            // The result says 2, so it is compared there.
            "declared",
            "main(v, w, s) : Vec Int _ × Vec Int 2 × String → Seq (Vec Int 2) ← fold((t, i) ↦ [..t, v, w], [], [7, 8])\n",
            &[
                ("[[5,6],[1,2],\"s\"]", None),
                (
                    "[[5,6,7],[1,2],\"s\"]",
                    Some(("fold", "shape [3] does not match expected [2]")),
                ),
            ],
        ),
        (
            "rows",
            "main(v, s) : Vec Int _ × String → (Int, String) ← (length([v, [7]]), s)\n",
            &[
                ("[[5],\"s\"]", None),
                (
                    "[[5,6],\"s\"]",
                    Some(("literal", "element 2 has shape [1]; expected [2]")),
                ),
            ],
        ),
    ];
    verify(CASES);
}

/// Where values meet, a length that only one of them proves is forgotten, and
/// compared where a later type fixes it (bn-143g0). Before, the type kept it, so
/// the interpreter and stock builds passed the wrong length on.
#[test]
fn joined_values_keep_only_lengths_that_all_prove() {
    const ONE: &str = "[[[1]],[0,0],[7]]";
    const TWO: &str = "[[[1,2]],[0,0],[7]]";
    const NONE: &str = "[[],[0,0],[7]]";
    const SHAPE: &str = "shape [1] does not match expected [2]";
    const IF: &str = "if length(xs) = 0 then Some((q, z)) else Some((z, xs[0]))";
    const FIRST: &str = "two(p) : Option (Seq Int, Vec Int 2) → Int ← match p\n    Some(q) → length(q.1)\n    None → 0\n";
    let main = |ty: &str, body: &str| {
        format!("main(xs, z, q) : Seq (Vec Int _) × Vec Int 2 × Seq Int → {ty} ← {body}\n")
    };
    let pair = "Option (Seq Int, Vec Int 2)";
    let ascribed = Some(("type ascription", SHAPE));
    let mut cases = vec![
        // The result compares it.
        ("if", main(pair, IF), result(SHAPE)),
        // Either side may be the one that proves it.
        (
            "if-first",
            main(
                pair,
                "if length(xs) = 1 then Some((z, xs[0])) else Some((q, z))",
            ),
            result(SHAPE),
        ),
        (
            "match",
            main(
                pair,
                "\n  match length(xs)\n    0 → Some((q, z))\n    _ → Some((z, xs[0]))",
            ),
            result(SHAPE),
        ),
        // A parameter does.
        (
            "argument",
            FIRST.to_owned() + &main("Int", &format!("two({IF})")),
            ascribed,
        ),
        (
            "argument-sum",
            FIRST.replace("length", "sum") + &main("Int", &format!("two({IF})")),
            ascribed,
        ),
        (
            "argument-nested",
            FIRST.to_owned()
                + &main(
                    "Int",
                    "\n  r ← if length(xs) = 0 then Some((q, z)) else (if length(xs) = 1 then Some((z, xs[0])) else None())\n  two(r)",
                ),
            ascribed,
        ),
        // So does a constructor.
        (
            "constructor",
            "type Box ← Box(Option (Seq Int, Vec Int 2))\n".to_owned()
                + &main(
                    "Int",
                    &format!(
                        "\n  match Box({IF})\n    Box(Some(p)) → length(p.1)\n    Box(None) → 0"
                    ),
                ),
            ascribed,
        ),
    ];
    // An item that is appended, where nothing or a later type fixes the length.
    for (name, ty, body, failure) in [
        (
            "append-item",
            "Int",
            "length(append([Some((q, z))], [p]))",
            None,
        ),
        (
            "append-first",
            "Int",
            "length(append([p], [Some((q, z))]))",
            None,
        ),
        (
            "append-result",
            "Seq (Option (Seq Int, Vec Int 2))",
            "append([Some((q, z))], [p])",
            Some(("literal", SHAPE)),
        ),
        (
            "append-grown",
            "Int",
            "length(fold((all, _) ↦ append(all, [p]), [Some((q, z))], q))",
            Some(("fold", SHAPE)),
        ),
        (
            "append-entries",
            "Int",
            "length(c.mapFromEntries(append([(1, Some((q, z)))], [(2, p)])))",
            None,
        ),
    ] {
        let body = main(ty, &format!("\n  p ← {IF}\n  {body}"));
        let uses = "use std.seq (append)\nuse std.collections as c\n";
        cases.push((name, format!("{uses}{body}"), failure));
    }
    let packaged = Packaged::new();
    each(&cases, |(name, source, failure)| {
        let inputs: &[Input] = &[(ONE, *failure), (TWO, None), (NONE, None)];
        check(&packaged, name, source, inputs, None);
    });
}

/// A tuple takes only the `Seq` from the map value or fallback beside it.
#[test]
fn a_fallback_proves_its_own_lengths() {
    let shape = "shape [1] does not match expected [2]";
    let fallback = "getOr(p, ([1], xs[0]))";
    let main = "main(xs, p) : Seq (Vec Int _) × Option (Seq Int, Vec Int 2) → ";
    let cases = [
        (
            "insert",
            "main(xs, p) : Seq (Vec Int _) × Map Int (Seq Int, Vec Int 2) → Int ← length(mapInsert(1, ([1], xs[0]), p))\n".into(),
            "[]",
            Some(("mapInsert", shape)),
        ),
        (
            "fallback",
            format!("{main}(Seq Int, Vec Int 2) ← {fallback}\n"),
            "null",
            result(shape),
        ),
        (
            "fallback-argument",
            format!("two(p) : (Seq Int, Vec Int 2) → Int ← length(p.1)\n{main}Int ← two({fallback})\n"),
            "null",
            Some(("type ascription", shape)),
        ),
    ];
    let packaged = Packaged::new();
    each(&cases, |(name, source, empty, failure)| {
        for (item, failure) in [("[1]", *failure), ("[1,2]", None)] {
            let input = format!("[[{item}],{empty}]");
            let label = format!("{name}-{}", item.len());
            let program = packaged.program(&label, source);
            let runs = packaged.compare(&program, &[("", &input)]);
            let found = (!runs[0].status.success()).then(|| diagnostic(&runs[0]));
            let found = found.as_ref().map(|failure| {
                let message = failure["message"].as_str().unwrap();
                (failure["operation"].as_str().unwrap(), message)
            });
            assert_eq!(found.map(|(op, _)| op), failure.map(|(op, _)| op), "{name}");
            assert!(found.is_none_or(|(_, message)| message.ends_with(shape)));
        }
    });
}

/// The failure of a joined argument is that of the same argument on its own.
#[test]
fn a_joined_argument_fails_like_a_direct_one() {
    let dir = tempfile::tempdir().unwrap();
    let run = |argument: &str| {
        let source = dir.path().join("main.tes");
        let text = format!(
            "two(p) : Option (Seq Int, Vec Int 2) → Int ← match p\n    Some(q) → length(q.1)\n    None → 0\nmain(xs, z, q) : Seq (Vec Int _) × Vec Int 2 × Seq Int → Int ← two({argument})\n"
        );
        std::fs::write(&source, text).unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_tessera"));
        command.args(["run", "--json"]).arg(source).arg("-");
        let mut failure = diagnostic(&call(&mut command, "[[[1]],[0,0],[7]]"));
        for span in ["declaration", "call"] {
            // Its end follows the argument.
            failure[span].as_object_mut().map(|span| span.remove("end"));
        }
        failure
    };
    let direct = run("Some((q, xs[0]))");
    assert_eq!(direct["operation"], "type ascription", "{direct}");
    assert_eq!(
        run("if length(xs) = 0 then Some((z, z)) else Some((q, xs[0]))"),
        direct
    );
}

/// Appending keeps no length that only one of the parts has.
#[test]
fn appended_vectors_keep_their_own_lengths() {
    const APPEND: &str = "use std.seq (append)\nany(v) : Vec Int _ → Vec Int _ ← v\nmain(xs, z) : Seq (Vec Int _) × Vec Int 2 → ";
    let two = "Seq (Vec Int 2) ← ";
    let packaged = Packaged::new();
    let wrong = result("shape [1] does not match expected [2]");
    let mut cases = vec![];
    for (name, body) in [
        ("append-last", "append([z], xs)"),
        ("append-first", "append(xs, [z])"),
    ] {
        cases.push((name, format!("{APPEND}{two}{body}\n"), wrong));
    }
    for (name, body) in [
        (
            "append-grown",
            "fold((all, x) ↦ append(all, [x]), [any(z)], xs)",
        ),
        ("append-loose", "append([any(z)], xs)"),
    ] {
        let count = format!("{APPEND}Seq Int ←\n  all ← {body}\n  map(v ↦ length(v), all)\n");
        cases.push((name, count, None));
    }
    each(&cases, |(name, source, wrong)| {
        let inputs: &[Input] = &[
            ("[[],[0,0]]", None),
            ("[[[1,2],[3,4],[5,6]],[0,0]]", None),
            ("[[[1]],[0,0]]", *wrong),
            ("[[[1,2],[3,4],[5]],[0,0]]", *wrong),
        ];
        check(&packaged, name, source, inputs, None);
    });
}

/// What the refusal advises.
/// A list literal compares its items in order, after all of them are made.
#[test]
fn a_list_literal_compares_its_items() {
    type Said = Option<(&'static str, &'static str)>;
    const TWO: Said = Some(("literal", "shape [3] does not match expected [2]"));
    const ONE: Said = Some(("literal", "shape [1] does not match expected [2]"));
    verify(&[
        (
            "vectors",
            "main(x: Vec Int _, y: Vec Int _) → Seq (Vec Int 2) ← [x, [quotient(6, length(y)), 2], y]\n",
            &[
                ("[[1,2],[3,4]]", None),
                ("[[1],[3,4,5]]", ONE),
                ("[[1,2],[3,4,5]]", TWO),
                ("[[1],[]]", Some(("quotient", "division by zero"))),
            ],
        ),
        (
            "map-entries",
            "main(x: Vec Int _, y: Vec Int _) → Map String (Vec Int 2) ← mapFromEntries([(\"k\", x), (\"l\", y)])\n",
            &[
                ("[[1,2],[3,4]]", None),
                ("[[1,2],[3]]", ONE),
                ("[[1,2,3],[3]]", TWO),
            ],
        ),
        (
            "nested",
            "main(x: Vec Int _, y: Vec Int _) → Seq (Option (Seq (Vec Int 2))) ← [Some([x]), None(), Some([[1, 2], y])]\n",
            &[
                ("[[1,2],[3,4]]", None),
                ("[[1,2],[3]]", ONE),
                ("[[1,2,3],[3]]", TWO),
            ],
        ),
        (
            "matrices",
            "main(x: Matrix Int _ _) → Seq (Matrix Int 2 2) ← [[[1, 2], [3, 4]], x]\n",
            &[
                ("[[[1,2],[3,4]]]", None),
                (
                    "[[[1,2]]]",
                    Some(("literal", "shape [1, 2] does not match expected [2, 2]")),
                ),
            ],
        ),
    ]);
}

#[test]
fn a_loose_length_is_compared_later() {
    const ANY: &str = "any(v) : Vec Int _ → Vec Int _ ← v\n";
    let packaged = Packaged::new();
    let cases = [
        (
            "loose-state",
            format!(
                "{ANY}main(xs, z) : Seq (Vec Int _) × Vec Int 2 → Result (Vec Int 2) String ← tryFold((s, x) ↦ if length(x) = 9 then Err(\"nine\") else Ok(x), any(z), xs)\n"
            ),
        ),
        (
            "loose-branch",
            format!(
                "{ANY}main(xs, z) : Seq (Vec Int _) × Vec Int 2 → Option (Seq Int, Vec Int 2) ← if length(xs) = 0 then Some(([1], any(z))) else Some((z, xs[length(xs) - 1]))\n"
            ),
        ),
    ];
    each(&cases, |(name, source)| {
        let inputs: &[Input] = &[
            ("[[],[0,0]]", None),
            ("[[[1,2]],[0,0]]", None),
            ("[[[1,2],[1]],[0,0]]", result("shape [1]")),
        ];
        check(&packaged, name, source, inputs, None);
    });
}

/// Every other place for a shared name is refused: by the interpreter too
/// inside an `Option` or `Seq`, and by native builds for a matrix.
#[test]
fn names_elsewhere_are_refused() {
    let packaged = Packaged::new();
    let main = |ty: &str| format!("main(a, b, s) : Vec Int n × {ty} × String → Int ← length(a)\n");
    let nested = [
        ("option", "Option (Vec Int n)", "null"),
        (
            "option-field",
            "⟨o: Option (Vec Int n)⟩",
            r#"{"o":{"some":[1,2]}}"#,
        ),
        ("option-record", "Option ⟨v: Vec Int n⟩", "null"),
        ("items", "Seq (Vec Int n)", "[]"),
    ];
    each(&nested, |&(name, ty, value)| {
        let program = packaged.program(name, &main(ty));
        let mut run = Command::new(env!("CARGO_BIN_EXE_tessera"));
        run.args(["run", "--json"]).arg(&program.source).arg("-");
        let run = call(&mut run, &format!(r#"[[1],{value},"s"]"#));
        let why = "argument 2: entry requires concrete element types";
        assert_eq!(diagnostic(&run)["message"], why, "{name}");
        for backend in packaged::rust_backend::asked()
            .into_iter()
            .chain(packaged::distribution::llvm_helper::backends())
        {
            let (built, binary) = packaged.build(&program, backend);
            assert!(
                !built.status.success() && !binary.exists(),
                "{name}: {built:?}"
            );
            let message = diagnostic(&built)["message"].as_str().unwrap().to_owned();
            assert!(message.contains(why), "{name} {backend}: {message}");
        }
    });
}

/// A type with a length in each vector.
#[derive(Clone)]
enum Tree {
    Int,
    Text,
    Vector(usize),
    /// At least one row, because no other tells an unknown width.
    Matrix(usize, usize),
    Option(Box<Tree>),
    Result(Box<Tree>, Box<Tree>),
    Tuple(Vec<Tree>),
    Record(Vec<Tree>),
    Items(Box<Tree>),
    Map(Box<Tree>),
}

struct Draw(u64);

impl Draw {
    fn below(&mut self, limit: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut word = self.0;
        word = (word ^ word >> 30).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        word = (word ^ word >> 27).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((word ^ word >> 31) % limit as u64) as usize
    }

    /// Items hold no other collection than vectors, because a build refuses
    /// to give nested rows another type.
    fn tree(&mut self, depth: usize, item: bool) -> Tree {
        if depth == 0 {
            return match self.below(6) {
                0 => Tree::Int,
                1 => Tree::Text,
                2 | 3 => Tree::Matrix(1 + self.below(3), self.below(4)),
                _ => Tree::Vector(self.below(4)),
            };
        }
        let inner = |draw: &mut Self| Box::new(draw.tree(depth - 1, item));
        match self.below(if item { 7 } else { 11 }) {
            0 => Tree::Vector(self.below(4)),
            1 => Tree::Matrix(1 + self.below(3), self.below(4)),
            2 | 3 => Tree::Option(inner(self)),
            4 => Tree::Result(inner(self), inner(self)),
            5 => Tree::Tuple(vec![*inner(self), *inner(self)]),
            6 => Tree::Record(vec![*inner(self), *inner(self)]),
            7 | 8 => Tree::Items(Box::new(self.tree(depth - 1, true))),
            _ => Tree::Map(Box::new(self.tree(depth - 1, true))),
        }
    }

    /// The type. A `loose` one fixes nothing, and another one fixes most
    /// extents.
    fn ty(&mut self, tree: &Tree, loose: bool) -> String {
        let mut extent = |length: &usize| {
            let any = loose || self.below(5) == 0;
            if any { "_".into() } else { length.to_string() }
        };
        match tree {
            Tree::Vector(length) => return format!("Vec Int {}", extent(length)),
            Tree::Matrix(rows, columns) => {
                return format!("Matrix Int {} {}", extent(rows), extent(columns));
            }
            _ => {}
        }
        let mut inner = |tree: &Tree| self.ty(tree, loose);
        match tree {
            Tree::Int => "Int".into(),
            Tree::Text => "String".into(),
            Tree::Vector(_) | Tree::Matrix(..) => unreachable!(),
            Tree::Option(some) => format!("Option ({})", inner(some)),
            Tree::Result(ok, error) => format!("Result ({}) ({})", inner(ok), inner(error)),
            Tree::Tuple(items) => format!("({}, {})", inner(&items[0]), inner(&items[1])),
            Tree::Record(items) => format!("⟨a: {} ∥ b: {}⟩", inner(&items[0]), inner(&items[1])),
            Tree::Items(item) => format!("Seq ({})", inner(item)),
            Tree::Map(value) => format!("Map String ({})", inner(value)),
        }
    }

    /// A value in which one of `wrong` arrays has another shape.
    fn value(&mut self, tree: &Tree, wrong: usize) -> String {
        match tree {
            Tree::Int => (self.below(9)).to_string(),
            Tree::Text => {
                ["\"\"", "\"b\"", "\"longer than any inline text\""][self.below(3)].into()
            }
            &Tree::Vector(length) => {
                let length = if self.below(wrong) == 0 {
                    self.below(5)
                } else {
                    length
                };
                let items: Vec<_> = (0..length).map(|item| item.to_string()).collect();
                format!("[{}]", items.join(","))
            }
            &Tree::Matrix(rows, columns) => {
                let (rows, columns) = if self.below(wrong) == 0 {
                    (1 + self.below(3), self.below(4))
                } else {
                    (rows, columns)
                };
                let row = |row: usize| {
                    let items: Vec<_> = (0..columns).map(|item| (item * row).to_string()).collect();
                    format!("[{}]", items.join(","))
                };
                let rows: Vec<_> = (0..rows).map(row).collect();
                format!("[{}]", rows.join(","))
            }
            Tree::Option(_) if self.below(4) == 0 => "null".into(),
            Tree::Option(some) => format!("{{\"some\":{}}}", self.value(some, wrong)),
            Tree::Result(ok, _) if self.below(2) == 0 => {
                format!("{{\"ok\":{}}}", self.value(ok, wrong))
            }
            Tree::Result(_, error) => format!("{{\"err\":{}}}", self.value(error, wrong)),
            Tree::Tuple(items) => {
                let [a, b] = [0, 1].map(|at| self.value(&items[at], wrong));
                format!("[{a},{b}]")
            }
            Tree::Record(items) => {
                let [a, b] = [0, 1].map(|at| self.value(&items[at], wrong));
                format!("{{\"a\":{a},\"b\":{b}}}")
            }
            Tree::Items(item) => {
                let items: Vec<_> = (0..self.below(5))
                    .map(|_| self.value(item, wrong))
                    .collect();
                format!("[{}]", items.join(","))
            }
            Tree::Map(value) => {
                let keys = ["c", "a", "longer than any inline key", "b"];
                let items: Vec<_> = keys[..self.below(5)]
                    .iter()
                    .map(|key| format!("[\"{key}\",{}]", self.value(value, wrong)))
                    .collect();
                format!("[{}]", items.join(","))
            }
        }
    }
}

/// Compare generated programs on 24 inputs each. `source` takes a program's
/// number and the type of its value, without lengths and with them.
/// `input` makes the arguments from a function that draws a value with one of
/// so many vectors wrong.
///
/// `TESSERA_EXTENT_SEED` replays another draw, and `TESSERA_EXTENT_PROGRAMS`
/// draws more programs.
fn generated(
    label: &str,
    source: impl Fn(u64, &str, &str) -> String + Sync,
    input: impl Fn(&mut dyn FnMut(usize) -> String, usize) -> String + Sync,
) {
    let number =
        |name, default: u64| std::env::var(name).map_or(default, |number| number.parse().unwrap());
    let seed = number("TESSERA_EXTENT_SEED", 1);
    let programs: Vec<_> = (0..number("TESSERA_EXTENT_PROGRAMS", 24)).collect();
    let packaged = Packaged::new();
    let outcomes = std::sync::Mutex::new([0, 0]);
    each(&programs, |&index| {
        let mut draw = Draw(seed ^ index << 32);
        let tree = Tree::Record(vec![draw.tree(3, false), draw.tree(3, false)]);
        let (loose, fixed) = (draw.ty(&tree, true), draw.ty(&tree, false));
        let source = source(index, &loose, &fixed);
        let inputs: Vec<_> = (0..24)
            .map(|at| input(&mut |wrong| draw.value(&tree, wrong), [1000, 12, 4][at % 3]))
            .collect();
        let inputs: Vec<_> = inputs.iter().map(|input| ("", input.as_str())).collect();
        let name = format!("{label}-{index}");
        let mut program = packaged.program(&name, &source);
        program.stock = false;
        eprintln!("{name}: {source}");
        for run in packaged.compare(&program, &inputs) {
            if !run.status.success() {
                let failure = diagnostic(&run);
                let message = failure["message"].as_str().unwrap();
                assert!(message.contains("does not match expected"), "{failure}");
            }
            outcomes.lock().unwrap()[usize::from(run.status.success())] += 1;
        }
    });
    let [failed, passed] = outcomes.into_inner().unwrap();
    eprintln!("seed {seed}: {passed} successes, {failed} failures");
    assert!(
        failed >= programs.len() * 4 && passed >= programs.len() * 4,
        "{passed} and {failed}"
    );
}

#[test]
fn generated_results_keep_their_declared_extents() {
    generated(
        "result",
        |index, loose, fixed| match index % 3 {
            0 => format!("main(p) : {loose} → {fixed} ← p\n"),
            1 => format!("main(p) : {loose} → {fixed} ← ⟨a: p.a ∥ b: p.b⟩\n"),
            _ => {
                format!("same(p) : {loose} → {loose} ← p\nmain(p) : {loose} → {fixed} ← same(p)\n")
            }
        },
        |value, wrong| format!("[{}]", value(wrong)),
    );
}

/// The result does not say what the value was, so only the step can fail.
#[test]
fn generated_steps_keep_their_declared_extents() {
    generated(
        "step",
        |index, loose, fixed| {
            let body = match index % 8 {
                0 => {
                    return format!(
                        "two(p, s) : {fixed} × String → String ← s\nmain(xs, z) : Seq ({loose}) × ({fixed}) → Seq String ← map(x ↦ two(x, \"done\"), xs)\n"
                    );
                }
                1 => {
                    return format!(
                        "pub opaque type Box[a] ← BoxValue(Type a, Int)\nput(p) : {loose} → Box[{fixed}] ← BoxValue(p, 7)\nget(p) : {loose} → Int ←\n  match put(p)\n    BoxValue(_, n) → n\nmain(xs, z) : Seq ({loose}) × ({fixed}) → Seq Int ← map(x ↦ get(x), xs)\n"
                    );
                }
                2 => {
                    return format!(
                        "put(p, r) : ({loose}) × ⟨p: {fixed} ∥ n: Int⟩ → Int ← ⟨r ∥ n: 5 ∥ p: p⟩.n\nmain(xs, z) : Seq ({loose}) × ({fixed}) → Seq Int ← map(x ↦ put(x, ⟨p: z ∥ n: 1⟩), xs)\n"
                    );
                }
                3 => "fold((s, x) ↦ (s.0 + 1, x), (0, z), xs).0",
                4 => "iterate(s ↦ (s.0 + 1, xs[s.0]), length(xs), (0, z)).0",
                5 => {
                    "foldWhile((s, x) ↦ if s.0 = 2 then Stop((s.0 + 1, x)) else Continue((s.0 + 1, x)), (0, z), xs).0"
                }
                6 => {
                    "\n  match loopFuel(s ↦ if s.0 + 1 = length(xs) then Stop((s.0 + 1, xs[s.0])) else Continue((s.0 + 1, xs[s.0])), length(xs), (0, z))\n    Ok(s) → s.0\n    Err(s) → 0 - s.0"
                }
                _ => {
                    "\n  match tryFold((s, x) ↦ if s.0 = 3 then Err(\"longer than any inline text\") else Ok((s.0 + 1, x)), (0, z), xs)\n    Ok(s) → s.0\n    Err(e) → length(e)"
                }
            };
            format!("main(xs, z) : Seq ({loose}) × ({fixed}) → Int ← {body}\n")
        },
        |value, wrong| {
            let items: Vec<_> = (0..4).map(|_| value(wrong * 4)).collect();
            format!("[[{}],{}]", items.join(","), value(usize::MAX))
        },
    );
}
