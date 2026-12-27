//! Rank-one arrays of Bool, F64, F32, Rune and String in packaged native
//! programs (bn-lsy2). Each has the storage of the `Seq` of its element.
#![cfg(all(
    feature = "native-cranelift",
    target_os = "linux",
    target_env = "gnu",
    target_arch = "x86_64"
))]

#[path = "support/packaged.rs"]
mod packaged;

use packaged::{Packaged, diagnostic, each};

/// An element type, two good elements, and bad ones.
type Element = (&'static str, [&'static str; 2], &'static [&'static str]);

const ELEMENTS: &[Element] = &[
    ("Bool", ["true", "false"], &["1", "null"]),
    ("F64", ["1.5", "-0.0"], &["\"x\"", "true"]),
    ("F32", ["0.1", "16777217"], &["1e39", "[]"]),
    ("Rune", ["\"é\"", "\"b\""], &["\"ab\"", "\"\""]),
    (
        "String",
        ["\"longer than any inline text\"", "\"\""],
        &["1", "null"],
    ),
    ("Int", ["7", "-9"], &["1.5", "\"x\""]),
];

/// Where an argument holds the array, as a type and as JSON.
const PLACES: &[(&str, &str, &str)] = &[
    ("plain", "V", "V"),
    (
        "field",
        "⟨a: Int ∥ v: V ∥ s: String⟩",
        r#"{"a":1,"v":V,"s":"s"}"#,
    ),
    ("tuple", "(V, (String, V))", r#"[V,["s",V]]"#),
    ("option", "Option (V)", r#"{"some":V}"#),
    ("items", "Seq (V)", "[V,V]"),
    ("values", "Map String (V)", r#"[["k",V]]"#),
];

/// The array in each place with a fixed, a named and an unknown extent, before
/// an array of another type and an Int. Several arguments of an input
/// may be bad, so the failure has to be the one that the interpreter finds
/// first.
fn arguments(element: usize) {
    let (name, good, bad) = ELEMENTS[element];
    // Two arrays of numbers would make this an array program.
    let (other, others, _) = ELEMENTS[(element + 2) % ELEMENTS.len()];
    let mut cases = Vec::new();
    for (place, ty, json) in PLACES {
        for extent in ["2", "n", "_"] {
            // An entry names extents only in its own products.
            if extent == "n" && matches!(*place, "option" | "items" | "values") {
                continue;
            }
            let ty = ty.replace('V', &format!("Vec {name} {extent}"));
            // The second array shares the name.
            let second = if extent == "n" { "n" } else { "1" };
            let second = format!("Vec {other} {second}");
            let source = format!(
                "main(p, q, k) : {ty} × {second} × Int → (Int, {ty}, {second}) ← (k + length(q), p, q)\n"
            );
            let [a, b] = good;
            let values = [
                format!("[{a},{b}]"),
                format!("[{a}]"),
                "[]".into(),
                format!("[{a},{}]", bad[0]),
                format!("[{}]", bad[1]),
                "null".into(),
                r#"{"some":[]}"#.into(),
            ];
            let firsts = values.iter().map(|value| json.replace('V', value));
            let [one, two] = [
                format!("[{}]", others[0]),
                format!("[{},{}]", others[0], others[1]),
            ];
            let mut inputs = Vec::new();
            for first in firsts.chain(["7".into(), "{}".into()]) {
                for (second, last) in [(&one, "3"), (&two, "3"), (&two, "\"x\""), (&one, "null")] {
                    inputs.push(format!("[{first},{second},{last}]"));
                }
            }
            for second in ["[{}]", "5", "[]"] {
                inputs.push(format!(
                    "[{},{second},\"x\"]",
                    json.replace('V', &values[0])
                ));
            }
            cases.push((
                format!("{place}-{extent}").replace('_', "any"),
                source,
                inputs,
            ));
        }
    }
    let packaged = Packaged::new();
    each(&cases, |(label, source, inputs)| {
        let program = packaged.program(label, source);
        let inputs: Vec<_> = inputs.iter().map(|input| ("", input.as_str())).collect();
        let runs = packaged.compare(&program, &inputs);
        let failed = runs.iter().filter(|run| !run.status.success()).count();
        assert!(failed > 0 && failed < runs.len(), "{name} {label}");
    });
}

#[test]
fn bool_arguments_match() {
    arguments(0);
}

#[test]
fn real_arguments_match() {
    arguments(1);
}

#[test]
fn f32_arguments_match() {
    arguments(2);
}

#[test]
fn rune_arguments_match() {
    arguments(3);
}

#[test]
fn string_arguments_match() {
    arguments(4);
}

/// Programs, their inputs, and part of the message of each failure.
type Case = (
    &'static str,
    &'static str,
    &'static [(&'static str, Option<&'static str>)],
);

const PROGRAMS: &[Case] = &[
    (
        // Work on the elements, and results of other types from them.
        "work",
        "main(b, r, f, t) : Vec Bool n × Vec F64 n × Vec F32 _ × Vec String 2 → ⟨on: Int ∥ sum: F64 ∥ all: String ∥ n: Int ∥ same: Bool⟩ ←
  ⟨on: fold((k, x) ↦ if x then k + 1 else k, 0, b) ∥ sum: fold((a, x) ↦ a + x, 0.0, r) ∥
   all: fold((a, x) ↦ f\"{a}{x}\", \"\", t) ∥ n: length(f) ∥ same: t = [\"a\", \"b\"]⟩\n",
        &[
            (r#"[[true,false,true],[1,2.5,-3],[],["a","b"]]"#, None),
            (r#"[[],[],[1e-45],["","é"]]"#, None),
            (r#"[[true],[],[],["a","b"]]"#, Some("Nat 'n' from argument 1 axis 0 is 1, but argument 2 axis 0 has 0")),
            (r#"[[true],[1],[],["a"]]"#, Some("argument 4: array extent 1 does not match expected 2")),
        ],
    ),
    (
        // The compiled code compares the result with the length of an input.
        "result",
        "main(a, xs) : Vec String n × Seq (Vec String _) → Vec String n ← xs[length(xs) - 1]\n",
        &[
            (r#"[["a"],[["b","c"],["long enough to be stored apart"]]]"#, None),
            (r#"[["a"],[["b"],["b","c"]]]"#, Some("shape [2] does not match expected [1]")),
            (r#"[5,[]]"#, Some("argument 1: cannot infer Nat 'n'")),
        ],
    ),
    (
        "result-bools",
        "main(a, xs) : Vec Bool n × Seq (Vec Bool _) → (Vec Bool n, String) ← (xs[0], \"s\")\n",
        &[
            ("[[true],[[false]]]", None),
            ("[[true],[[false,true]]]", Some("shape [2] does not match expected [1]")),
        ],
    ),
    (
        // A single vector of numbers also takes plain ones, and no other does.
        "alone",
        "type Count ← Count(Int)\nmain(a) : Vec F64 n → Count ← Count(length(a))\n",
        &[
            ("[[1,2.5]]", None),
            ("1 2.5", None),
            ("", None),
            ("[1]", Some("so write one vector as [[1,2,3]]")),
            ("x", Some("expected numbers or a JSON argument array, got 'x'")),
        ],
    ),
    (
        "alone-f32",
        "type Count ← Count(Int)\nmain(a) : Vec F32 2 → Count ← Count(length(a))\n",
        &[
            ("1 2.5", None),
            ("1", Some("argument 1: array extent 1 does not match expected 2")),
            ("1 1e39", Some("argument 1: expected F32")),
        ],
    ),
    (
        "alone-bool",
        "type Count ← Count(Int)\nmain(a) : Vec Bool _ → Count ← Count(length(a))\n",
        &[("[[true]]", None), ("1 0", Some("expected a JSON argument array: "))],
    ),
    (
        // The type in a message names the extents.
        "types",
        "main(r) : ⟨b: Vec Bool n ∥ r: Vec F64 n ∥ f: Vec F32 m ∥ t: Vec String 1 ∥ c: Vec Rune _⟩ → Int ← length(r.b) + length(r.f)\n",
        &[
            (r#"[{"b":[true],"r":[1],"f":[1,2],"t":["a"],"c":["c"]}]"#, None),
            (
                r#"[{"b":[true],"r":[1],"f":[1,2],"t":["a"]}]"#,
                Some("argument 1: expected ⟨b: Vec Bool 1 ∥ r: Vec F64 1 ∥ f: Vec F32 2 ∥ t: Vec String 1 ∥ c: Vec Rune _⟩"),
            ),
        ],
    ),
    (
        // A `Vec` and a `Seq` of one element share a layout, whichever is
        // first. Before, the second result of each pair could not be printed.
        "vec-then-seq",
        "main(k, s) : Int × String → (Vec String 2, Seq String, Vec Rune 1, Seq Rune) ← ([s, \"b\"], [s], ['a'], ['b', 'c'])\n",
        &[(r#"[1,"longer than any inline text"]"#, None)],
    ),
    (
        "seq-then-vec",
        "main(k, s) : Int × String → (Seq String, Vec String 2, Seq Rune, Vec Rune 1) ← ([s], [s, \"b\"], ['b', 'c'], ['a'])\n",
        &[(r#"[1,"longer than any inline text"]"#, None)],
    ),
    (
        "nested-results",
        "main(k, r) : Int × F64 → (Seq (Vec Bool 2), Option (Vec Bool 1), Seq (Vec F64 1), Seq (Vec String 1)) ← ([[k > 0, true], [k > 5, k > 1]], Some([k > 0]), [[r]], [[f\"{k}\"]])\n",
        &[("1 2.5", None)],
    ),
];

/// A `Vec` and a `Seq` of one element, or two extents, in one value. All of
/// them have the layout of the `Seq`; a disagreement was bn-2t7v8.
const MIXED: &[Case] = &[
    (
        "vec-first",
        "main(k, s) : Int × String → (Vec String 2, Seq String) ← ([s, \"b\"], [s])\n",
        &[(r#"[1,"s"]"#, None)],
    ),
    (
        "nested-bools",
        "main(k, s) : Int × String → Seq (Vec Bool 2) ← [[k > 0, true]]\n",
        &[(r#"[1,"s"]"#, None)],
    ),
    (
        "match-texts",
        "two(s) : String → Vec String 2 ← [s, \"b\"]
main(o, s, xs) : Option Int × String × Seq String → (Vec String 2, Seq String, Bool) ←
  r ← match o
    Some(k) → two(s)
    None → xs
  (two(s), r, r = xs)\n",
        &[
            (r#"[{"some":1},"s",["longer than any inline text"]]"#, None),
            (r#"[null,"s",["longer than any inline text"]]"#, None),
            (r#"[{"some":1},"s",["s","b"]]"#, None),
        ],
    ),
    (
        "match-bools",
        "two(k) : Int → Vec Bool 2 ← [k > 0, true]
main(o, xs) : Option Int × Seq Bool → (Seq Bool, Vec Bool 2) ←
  r ← match o
    Some(k) → two(k)
    None → xs
  (r, two(1))\n",
        &[(r#"[{"some":0},[true]]"#, None), ("[null,[]]", None)],
    ),
    (
        "loop-texts",
        "use std.seq (append)
two(s) : String → Vec String 2 ← [s, \"b\"]
main(s, xs) : String × Seq String → (Vec String 2, Seq String) ← fold((t, x) ↦ (two(x), append(t.1, t.0)), (two(s), xs), xs)\n",
        &[
            (r#"["s",["p","longer than any inline text"]]"#, None),
            (r#"["s",[]]"#, None),
        ],
    ),
    (
        "loop-bools",
        "use std.seq (append)
two(k) : Int → Vec Bool 2 ← [k > 2, true]
main(k, xs) : Int × Seq Bool → (Vec Bool 2, Seq Bool) ← fold((t, x) ↦ (two(length(t.1)), append(t.1, t.0)), (two(k), xs), xs)\n",
        &[("[1,[true,false]]", None), ("[9,[]]", None)],
    ),
    (
        "map-values",
        "use std.collections as c
main(k, s, xs, bs) : Int × String × Seq String × Seq Bool → (Map String (Vec String 2), Map String (Seq String), Map Int (Vec Bool 1), Map Int (Seq Bool)) ←
  (c.mapFromEntries([(s, [s, \"b\"])]), c.mapFromEntries([(\"b\", xs)]), c.mapInsert(k, [k > 0], c.mapFromEntries([(1, [false])])), c.mapFromEntries([(1, bs)]))\n",
        &[
            (r#"[1,"s",["p","q"],[true,false]]"#, None),
            (r#"[-1,"",[],[]]"#, None),
        ],
    ),
    (
        "join-extents",
        "main(a, b, c, d, k) : Seq (Vec Bool 1) × Seq (Vec Bool 2) × Seq (Vec String 1) × Seq (Vec String 2) × Int → (Seq (Vec Bool _), Seq (Vec String _)) ←
  x ← if k > 0 then a else b
  y ← if k > 0 then c else d
  (x, y)\n",
        &[
            (r#"[[[true]],[[true,false],[false,true]],[["a"]],[["b","c"]],0]"#, None),
            (r#"[[[true]],[[true,false],[false,true]],[["a"]],[["b","c"]],1]"#, None),
        ],
    ),
    (
        "join-map-extents",
        "main(a, b, k) : Map Int (Vec F64 1) × Map Int (Vec F64 2) × Int → (Map Int (Vec F64 _), Int) ←
  x ← if k > 0 then a else b
  (x, k)\n",
        &[("[[[1,[1]]],[[2,[1,2.5]]],0]", None), ("[[[1,[1]]],[[2,[1,2.5]]],1]", None)],
    ),
];

#[test]
fn programs_match() {
    verify(PROGRAMS);
}

#[test]
fn a_vec_and_a_seq_share_a_layout() {
    verify(MIXED);
}

fn verify(programs: &[Case]) {
    let packaged = Packaged::new();
    each(programs, |(name, source, cases)| {
        let program = packaged.program(name, source);
        let inputs: Vec<_> = cases.iter().map(|&(input, _)| ("", input)).collect();
        for ((input, expected), run) in cases.iter().zip(packaged.compare(&program, &inputs)) {
            assert_eq!(
                run.status.success(),
                expected.is_none(),
                "{name} {input}: {run:?}"
            );
            if let Some(expected) = expected {
                let message = diagnostic(&run)["message"].as_str().unwrap().to_owned();
                assert!(message.contains(expected), "{name} {input}: {message}");
            }
        }
    });
}

/// The arrays are compared before the program prints anything.
#[test]
fn effects_start_after_the_arrays_are_checked() {
    let packaged = Packaged::new();
    let mut program = packaged.program(
        "effects",
        "use std.io (printOrFail)
main(b, t) : Vec Bool n × ⟨t: Vec String n⟩ → Int ←
  printOrFail(t.t[0])
  length(b)\n",
    );
    program.effects = true;
    let inputs = [
        r#"[[true],{"t":["one"]}]"#,
        r#"[[true],{"t":["one","two"]}]"#,
        r#"[[true],{"t":[1]}]"#,
    ];
    let runs = packaged.compare(&program, &inputs.map(|input| ("", input)));
    assert!(runs[0].stdout.starts_with(b"one"));
    assert!(runs[1..].iter().all(|run| run.stdout.is_empty()));
}

/// Items with bounds are checked as a scalar argument of their type is, without
/// an element number, after the lengths that come before them (bn-2uma1).
#[test]
fn bounded_elements_match() {
    // An element type, its bounds, and one past each.
    let elements = [
        ("U8", ["0", "255"], ["-1", "256"]),
        ("Int[0..255]", ["0", "255"], ["-1", "256"]),
        ("Int[-3..9]", ["-3", "9"], ["-4", "10"]),
        (
            "Int[-9223372036854775807..9223372036854775806]",
            ["-9223372036854775807", "9223372036854775806"],
            ["-9223372036854775808", "9223372036854775807"],
        ),
    ];
    let packaged = Packaged::new();
    each(&elements, |&(element, [low, high], [below, above])| {
        let name = |place: &str| format!("{place}-{}", element.replace(['[', ']', '.'], ""));
        let compare = |place: &str, source: &str, inputs: &[String]| {
            let name = name(place);
            let program = packaged.program(&name, &source.replace("ITEM", element));
            let cases: Vec<_> = inputs.iter().map(|input| ("", input.as_str())).collect();
            packaged.compare(&program, &cases)
        };
        let runs = compare(
            "vector",
            "main(a, b, s) : Vec ITEM n × Vec Int n × String → (Vec ITEM n, Vec ITEM _, Int, String) ← (a, a → sort, sum(b), s)\n",
            &[
                format!("[[{low},{high},0],[1,2,3],\"s\"]"),
                "[[],[],\"s\"]".into(),
                format!("[[0,{below}],[1,2],\"s\"]"),
                format!("[[{above},0],[1,2],\"s\"]"),
                format!("[[{above}],[1,2],\"s\"]"),
                format!("[[{above}],[\"x\"],\"s\"]"),
                format!("[[0],[\"x\"],{above}]"),
                format!("[[0,1.5,{above}],[1,2,3],\"s\"]"),
                "[[9223372036854775808],[1],\"s\"]".into(),
                "[[null],[1],\"s\"]".into(),
                "[5,[1],\"s\"]".into(),
            ],
        );
        assert!(runs[0].status.success() && runs[1].status.success());
        let message = diagnostic(&runs[2])["message"].to_string();
        let expected = format!("argument 1: expected {element}");
        assert!(message.contains(&expected), "{message}");
        // The shape and the cells are read together, axis by axis.
        let runs = compare(
            "matrix",
            "main(m, s) : Matrix ITEM r 2 × String → (Matrix ITEM r 2, Int, String) ← (m, length(m), s)\n",
            &[
                format!("[[[{low},{high}],[0,0]],\"s\"]"),
                "[[],\"s\"]".into(),
                format!("[[[0,0],[0,{above}]],\"s\"]"),
                format!("[[[0,{below}],[0]],\"s\"]"),
                format!("[[[0],[{above}]],\"s\"]"),
                format!("[[[0,0],[{above},0,0]],\"s\"]"),
                "[[[0,0],5],\"s\"]".into(),
            ],
        );
        assert!(runs[0].status.success() && runs[1].status.success());
        assert!(runs[2..].iter().all(|run| !run.status.success()));
        // A field, an item of a sequence, and an option that may be absent.
        let runs = compare(
            "nested",
            "main(r, q, o) : ⟨a: Vec ITEM _ ∥ s: String⟩ × Seq (Array ITEM [_,1,1]) × Option (Vec ITEM 1) → (Vec ITEM _, Seq (Array ITEM [_,1,1]), Option (Vec ITEM 1)) ← (r.a, q, o)\n",
            &[
                format!(r#"[{{"a":[{low}],"s":""}},[[[[{high}]]],[]],{{"some":[0]}}]"#),
                r#"[{"a":[],"s":""},[],null]"#.into(),
                format!(r#"[{{"a":[{above}],"s":""}},[[[[{above}]]]],null]"#),
                format!(r#"[{{"a":[0],"s":""}},[[[[0]]],[[[{below}]]]],{{"some":[{above}]}}]"#),
                format!(r#"[{{"a":[0],"s":""}},[],{{"some":[{above}]}}]"#),
            ],
        );
        assert!(runs[0].status.success() && runs[1].status.success());
        assert!(runs[2..].iter().all(|run| !run.status.success()));
    });
    // Numbers without a list, and lengths from --dims.
    let source = "main(a, k) : Vec U8 n × Int → (Vec U8 n, Int) ← (a, k)\n";
    let program = packaged.program("plain", source);
    let cases = [
        ("n=2", "1 255 7"),
        ("", "1 255 7"),
        ("n=2", "1 256 7"),
        ("n=2", "1 -1 256"),
        ("n=2", "1 256"),
        ("n=3", "[[1,256],7]"),
    ];
    packaged.compare(&program, &cases);
}

/// Arithmetic on U8 stops at the same place with the same message (bn-3jfeo).
#[test]
fn u8_arithmetic_matches() {
    let packaged = Packaged::new();
    let cases: &[(&str, &str, &[&str])] = &[
        (
            "scalars",
            "main(a, b, s) : U8 × U8 × String → (U8, U8, U8, U8, String) ← (a + b, a - b, a × b, quotient(a, b), s)",
            &[
                "[20,12,\"\"]",
                "[200,56,\"\"]",
                "[3,4,\"\"]",
                "[16,16,\"\"]",
                "[7,0,\"\"]",
                "[256,1,\"\"]",
                "[-1,1,\"\"]",
            ],
        ),
        (
            "totals",
            "main(xs, s) : Seq U8 × String → (U8, U8, Int, String) ← (sum(xs), fold((a, x) ↦ a + x, 1, xs), sum(map(toInt, xs)), s)",
            &[
                "[[],\"\"]",
                "[[100,100,54],\"\"]",
                "[[100,100,55],\"\"]",
                "[[100,100,56],\"\"]",
                "[[1,256],\"\"]",
            ],
        ),
        (
            "products",
            "main(xs, s) : Seq U8 × String → (U8, String) ← (product(xs), s)",
            &["[[15,17],\"\"]", "[[2,128],\"\"]", "[[2,128,0],\"\"]"],
        ),
        (
            "elements",
            "main(xs, ys, s) : Vec U8 n × Vec U8 n × String → (Vec U8 n, Vec U8 n, String) ← (xs + ys, xs - 1, s)",
            &[
                "[[1,2],[254,253],\"\"]",
                "[[1,2],[254,254],\"\"]",
                "[[1,0],[1,1],\"\"]",
            ],
        ),
        (
            "bytes",
            "use std.bytes as bytes\nmain(b, n, s) : Bytes × Int × String → (Seq U8, U8, String) ← (map(x ↦ x - 48, bytes.toSeq(b)), toU8(n) + b[0], s)",
            &[
                "[[48,57],1,\"\"]",
                "[[48,47],1,\"\"]",
                "[[48],256,\"\"]",
                "[[200],100,\"\"]",
            ],
        ),
    ];
    each(cases, |&(name, source, inputs)| {
        let source = format!("{source}\n");
        let program = packaged.program(name, &source);
        let inputs: Vec<_> = inputs.iter().map(|&input| ("", input)).collect();
        packaged.compare(&program, &inputs);
    });
}

/// A program with effects has another launcher, which must refuse a bad item
/// before the first effect too.
#[test]
fn bounded_elements_match_before_effects() {
    let packaged = Packaged::new();
    let source = "use std.io (printOrFail as print)
main(a, m, s) : Vec U8 n × Matrix Int[-3..9] _ 2 × String → (Vec U8 n, Int, String) ←
  _ ← print(\"before\")
  (a, length(m), s)
";
    let mut program = packaged.program("effects", source);
    program.effects = true;
    let cases = [
        ("", "[[0,255],[[-3,9]],\"s\"]"),
        ("", "[[0,256],[[-3,9]],\"s\"]"),
        ("", "[[0],[[0,0],[-4,0]],\"s\"]"),
    ];
    let runs = packaged.compare(&program, &cases);
    let printed = runs.iter().map(|run| run.stdout.starts_with(b"before\n"));
    assert_eq!(
        printed.collect::<Vec<_>>(),
        [true, false, false],
        "{runs:?}"
    );
}

/// An array program compares each input with its bounds where it admits it:
/// after every word and the shapes, in the order of the inputs, and before the
/// guards that follow (bn-3au77).
#[test]
fn ranked_inputs_with_bounds_match() {
    const WIDE: &str = "Int[-9223372036854775807..9223372036854775806]";
    let packaged = Packaged::new();
    let sums = "main(a, b, c) : Matrix Int[0..255] m n × Matrix Int n n × Array Int[-3..9] [n,1] → ⟨rows: Vec Int m ∥ all: Int⟩ ←\n  ⟨rows: a → sumAxis 1 ∥ all: sum b + sum c⟩\n";
    let sums = sums.replace("Array Int[-3..9] [n,1]", "Matrix Int[-3..9] n 1");
    let guard = "main(a, b) : Matrix Int[0..255] m n × Matrix Int[-1..1] p q → Matrix Int m q ← a @ (b → reshape [n,q])\n";
    let wide = format!("main(a) : Matrix {WIDE} m n → Vec Int m ← a → sumAxis 1\n");
    let programs: [(&str, &str, &[(&str, &str)]); 3] = [
        (
            "sums",
            &sums,
            &[
                ("m=2,n=1", "0 255 -7 -3"),
                ("m=1,n=1", "7 300 9"),
                ("m=0,n=0", ""),
                ("m=2,n=1", "0 256 -7 -3"),
                ("m=2,n=1", "-1 0 -7 10"),
                ("m=2,n=1", "0 0 -7 -4"),
                ("m=2,n=1", "0 0 -7 10"),
                // The count comes before the bounds, and overflow after them.
                ("m=2,n=1", "0 256 -7"),
                ("m=1,n=1", "0 9223372036854775807 9"),
                ("m=1,n=1", "0 9223372036854775807 10"),
                ("", "0 256 -7 -3"),
                ("k=1", "0 256 -7 -3"),
            ],
        ),
        (
            "guard",
            guard,
            &[
                ("m=1,n=1,p=1,q=1", "9 1"),
                ("m=1,n=1,p=2,q=2", "9 1 1 0 1"),
                ("m=1,n=1,p=2,q=2", "300 1 1 0 1"),
                ("m=1,n=1,p=2,q=2", "9 1 1 0 2"),
                ("m=1,n=1,p=2,q=2", "300 1 1 0 2"),
            ],
        ),
        (
            "wide",
            &wide,
            &[
                ("m=1,n=1", "9223372036854775806"),
                ("m=1,n=1", "-9223372036854775807"),
                ("m=1,n=1", "9223372036854775807"),
                ("m=1,n=1", "-9223372036854775808"),
                ("m=1,n=2", "9223372036854775806 9"),
            ],
        ),
    ];
    each(&programs, |&(name, source, cases)| {
        let runs = packaged.compare(&packaged.program(name, source), cases);
        assert!(runs[0].status.success(), "{name}: {:?}", runs[0]);
        let refused = runs.iter().filter(|run| !run.status.success());
        let bounds = refused.filter(|run| {
            let failure = diagnostic(run);
            failure["message"]
                .as_str()
                .unwrap()
                .contains("input outside [")
                && failure["class"] == "precondition"
                && failure["operation"] == "input"
        });
        assert!(bounds.count() >= 2, "{name}");
    });
    // Stock Rust has other words for a word that is no Int.
    let mut program = packaged.program("words", &sums);
    program.stock = false;
    let cases = [
        ("m=2,n=1", "0 256 x -3"),
        ("m=2,n=1", "0 x -7 10"),
        ("m=2,n=1", "0 9223372036854775808 -7 10"),
    ];
    packaged.compare(&program, &cases);
    // Fused steps start after the inputs too.
    let source = "main(a, b) : Vec Int[0..255] n × Vec Int[0..255] n → Int ← sum ((a × b) + a)\n";
    let mut program = packaged.program("fused", source);
    program.fusion = true;
    let cases = [
        ("n=2", "1 2 3 4"),
        ("n=2", "1 256 3 4"),
        ("n=2", "1 2 3 256"),
    ];
    packaged.compare(&program, &cases);
}

/// Also out of bounds, and with a negative index.
#[test]
fn bool_items_are_indexed() {
    let packaged = Packaged::new();
    let main =
        |body: &str| format!("main(a, b, k) : Seq Bool × Vec Bool _ × Int → Bool ← {body}\n");
    let inputs = [
        "[[true,false],[false,true],0]",
        "[[true,false],[false,true],1]",
        "[[true,false],[false,true],2]",
        "[[true,false],[false,true],-1]",
        "[[],[],0]",
    ];
    for (name, body) in [("seq", "a[k]"), ("vec", "b[k]")] {
        let program = packaged.program(name, &main(body));
        packaged.compare(&program, &inputs.map(|input| ("", input)));
    }
}

/// An array may have 16,777,216 items (bn-ptqn1). They are counted after they
/// are read and before the next argument. An input of this size takes seconds,
/// so only the two ways to read an array have a test: Int, and any other element.
fn check_limit(element: &str, item: &str, interpreted: Option<usize>) {
    const LIMIT: usize = 16_777_216;
    let packaged = Packaged::new();
    let source =
        format!("main(r, s) : (Int, Vec {element} _) × String → Int ← length(r.1) + length(s)\n");
    let program = packaged.program(element, &source);
    let builds: Vec<_> = packaged::backends()
        .into_iter()
        .filter(|_| interpreted.is_none())
        .map(|backend| {
            let (built, binary) = packaged.build(&program, backend);
            assert!(built.status.success(), "{element} {backend}: {built:?}");
            binary
        })
        .collect();
    let bad = format!("argument 1: member 2: expected {element}\n");
    let above = "argument 1: member 2: array exceeds element limit\n";
    let cases = [
        (LIMIT, item, "\"\"", "⟨result: 16777216⟩\n"),
        (LIMIT + 1, item, "4", above),
        (LIMIT + 1, "null", "4", &bad),
    ];
    for (at, (count, last, text, expected)) in cases.into_iter().enumerate() {
        if interpreted.is_some_and(|only| only != at) {
            continue;
        }
        let start = format!("{item},").repeat(count - 1);
        let input = format!("[[1,[{start}{last}]],{text}]");
        let runs = builds.iter().map(|binary| packaged::limited(binary));
        let reference = interpreted.map(|_| {
            let mut command = packaged::limited(env!("CARGO_BIN_EXE_tessera").as_ref());
            command.arg("run").arg(&program.source).arg("-");
            command
        });
        for mut command in runs.chain(reference) {
            let run = packaged::call(&mut command, &input);
            let printed = [&run.stdout[..], &run.stderr].concat();
            assert_eq!(
                packaged::text(&printed),
                expected,
                "{element} {count} {command:?}"
            );
            assert_eq!(run.status.success(), count == LIMIT, "{element} {count}");
        }
    }
}

#[test]
fn above_the_element_limit_in_the_interpreter() {
    check_limit("Bool", "true", Some(1));
}

#[test]
fn the_element_limit_of_int() {
    check_limit("Int", "1", None);
}

#[test]
fn the_element_limit_of_bool() {
    check_limit("Bool", "true", None);
}

/// `sum(x) ÷ length(x)` of a matrix divides by its rows (bn-318up).
#[test]
fn statistics_take_vectors_and_refuse_matrices_on_every_backend() {
    let packaged = Packaged::new();
    let stock = packaged::rust_backend::asked();
    let backends = || stock.into_iter().chain(packaged::backends());
    for (name, shape) in [
        ("alone", "x) : Matrix F64 m n"),
        ("fixed", "x) : Matrix Int 2 3"),
        ("mixed", "x, s) : Matrix F64 m n × String"),
    ] {
        for function in ["mean", "variance"] {
            let source =
                format!("use std.stats ({function})\n\nmain({shape} → F64 ← {function}(x)\n");
            let program = packaged.program(name, &source);
            for backend in backends() {
                let (built, _) = packaged.build(&program, backend);
                assert!(!built.status.success(), "{function} {name} {backend}");
                let error = String::from_utf8_lossy(&built.stderr);
                assert!(
                    error.contains("std.stats needs a Vec or Seq of numbers, got "),
                    "{function} {name} {backend}: {error}"
                );
            }
        }
    }
    for (name, input, result, statistics) in [
        ("vec-int", "Vec Int n", "F64", "⟨result: 2.5⟩"),
        ("vec-real", "Vec F64 n", "F64", "⟨result: 2.5⟩"),
        ("vec-f32", "Vec F32 n", "F32", "⟨result: 2.5⟩"),
        ("seq-int", "Seq Int", "F64", "⟨result: 2.5⟩"),
        ("seq-real", "Seq F64", "F64", "⟨result: 2.5⟩"),
    ] {
        let source = format!("use std.stats (mean)\n\nmain(x) : {input} → {result} ← mean(x)\n");
        let program = packaged.program(name, &source);
        let outcomes = packaged.compare(&program, &[("", "[[1, 2, 3, 4]]"), ("", "[[]]")]);
        assert_eq!(
            String::from_utf8_lossy(&outcomes[0].stdout).trim(),
            statistics,
            "{name}"
        );
        assert!(!outcomes[1].status.success(), "{name}");
    }
}

/// The length of the vector becomes an F32 (bn-yz7qo).
#[test]
fn f32_statistics_agree_on_every_backend() {
    let packaged = Packaged::new();
    for (name, entry, expected) in [
        (
            "mean",
            "main(x, s) : Vec F32 n × String → F32 ← mean(x)",
            "2.3333333",
        ),
        (
            "variance",
            "main(x, s) : Seq F32 × String → F32 ← variance(x)",
            "1.5555557",
        ),
        (
            "items",
            "main(x, s) : Seq F32 × String → F32 ← sum(x ÷ length(x)) + toF32(length(s))",
            "9.333334",
        ),
    ] {
        let source = format!("use std.stats (mean, variance)\n\n{entry}\n");
        let program = packaged.program(name, &source);
        let outcomes = packaged.compare(
            &program,
            &[("", "[[1, 2, 4], \"seventh\"]"), ("", "[[], \"seventh\"]")],
        );
        assert_eq!(
            String::from_utf8_lossy(&outcomes[0].stdout).trim(),
            format!("⟨result: {expected}⟩"),
            "{name}"
        );
        assert_eq!(outcomes[1].status.success(), name == "items", "{name}");
    }
}

/// `filter` on arrays and sequences of Int and Bool, which share one storage
/// (bn-3hwf7).
#[test]
fn filters_match() {
    const ITEMS: [&str; 5] = [
        "[[],[],\"é\"]",
        "[[3,2,1],[true,false,true],\"é\"]",
        "[[3,2,1],[false,false,false],\"é\"]",
        "[[3,2,1],[true,true],\"é\"]",
        "[[-9223372036854775808,0],[true,true,false],\"é\"]",
    ];
    // The map divides by zero at the last item, before the lengths are compared.
    const DIVIDED: [&str; 3] = [
        "[[1,2,3],[true,false,true],\"\"]",
        "[[1,2,0],[true,false,true],\"\"]",
        "[[1,2,0],[true],\"\"]",
    ];
    const BOOLS: [&str; 3] = [
        "[[true,false,false],[true,false,true],\"\"]",
        "[[true,false,false],[false,true],\"\"]",
        "[[],[],\"\"]",
    ];
    const BYTES: [&str; 3] = [
        "[[0,255,7],[true,true,false],\"\"]",
        "[[0,255,7],[true],\"\"]",
        "[[],[],\"\"]",
    ];
    // The kept count against a number, a name of another argument, and nothing.
    const KEPT: [&str; 4] = [
        "[[3,2,1],[7,8],[true,false,true]]",
        "[[3,2,1],[7,8],[true,true,true]]",
        "[[3,2,1],[7],[false,true,false]]",
        "[[3,2,1],[7,8],[true]]",
    ];
    let cases = [
        ("ints", "main(v, m, s) : Vec Int _ × Seq Bool × String → (Vec Int _, String) ← (filter(m, v), s)", &ITEMS[..]),
        ("mask-array", "main(v, m, s) : Vec Int _ × Vec Bool _ × String → (Vec Int _, String) ← (filter(m, v), s)", &ITEMS),
        ("ints-only", "main(v, m, s) : Vec Int _ × Seq Bool × String → Vec Int _ ← filter(m, v)", &ITEMS),
        ("divided", "main(v, m, s) : Vec Int _ × Seq Bool × String → (Vec Int _, Vec Int _, String) ← (filter(map(x ↦ 6 / x > 2, v), v), filter(m, v), s)", &DIVIDED),
        ("bools", "main(v, m, s) : Vec Bool _ × Seq Bool × String → (Vec Bool _, String) ← (filter(m, v), s)", &BOOLS),
        ("bool-items", "main(v, m, s) : Seq Bool × Seq Bool × String → (Seq Bool, String) ← (filter(m, v), s)", &BOOLS),
        ("number", "main(v, k, m) : Vec Int 3 × Seq Int × Seq Bool → (Vec Int 2, Seq Int) ← (filter(m, v), k)", &KEPT),
        ("name", "main(v, k, m) : Vec Int n × Vec Int k × Seq Bool → (Vec Int k, String) ← (filter(m, v), \"\")", &KEPT),
        (
            "bytes",
            "main(b, m, s) : Vec U8 _ × Seq Bool × String → (Vec U8 _, String) ← (filter(m, b), s)",
            &BYTES,
        ),
        (
            "stacked",
            "main(b, m, s) : Seq U8 × Seq Bool × String → (Vec U8 _, String) ← (filter(m, stack(b)), s)",
            &BYTES,
        ),
        (
            "wider",
            "keep(v, m) : Vec Int[0..255] _ × Seq Bool → Vec Int[0..999] _ ← filter(m, v)
main(b, m, s) : Seq Int[0..255] × Seq Bool × String → (Vec Int[0..999] _, Vec Int _, String) ←
  (keep(stack(b), m), filter(m, stack(b)), s)",
            &BYTES,
        ),
        // The result is read, compared, shared and filtered again.
        ("used", "main(v, k, m) : Vec Int _ × Seq Int × Seq Bool → (Vec Int _, Int, Bool, Vec Int _, String) ←
  kept ← filter(m, v)
  again ← filter(map(x ↦ x > 1, kept), kept)
  (kept, sum(kept) + length(again), kept = again, again, \"\")", &KEPT),
        // One owner per turn, from an arm that borrows or an arm that owns.
        ("loop", "pick(v, m, x) : Vec Int _ × Seq Bool × Int → Vec Int _ ← if x > 2 then v else filter(m, v)
main(v, k, m) : Vec Int _ × Seq Int × Seq Bool → (Int, Seq (Vec Int _), String) ←
  (fold((s, x) ↦ s + sum(pick(v, m, x)), 0, v), map(x ↦ pick(v, m, x), v), \"\")", &KEPT),
    ];
    let packaged = Packaged::new();
    each(&cases, |&(name, source, inputs)| {
        let program = packaged.program(name, source);
        let inputs: Vec<_> = inputs.iter().map(|&input| ("", input)).collect();
        let runs = packaged.compare(&program, &inputs);
        let failed = runs.iter().filter(|run| !run.status.success()).count();
        assert!(failed > 0 && failed < runs.len(), "{name}: {runs:?}");
    });
}
