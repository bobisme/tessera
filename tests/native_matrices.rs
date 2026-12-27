//! Arrays of rank two and more in packaged native programs (bn-lsy2). A
//! matrix is its cells in row-major order and a word for each extent.
#![cfg(all(
    feature = "native-cranelift",
    target_os = "linux",
    target_env = "gnu",
    target_arch = "x86_64"
))]

#[path = "support/packaged.rs"]
mod packaged;

use packaged::{Packaged, diagnostic, each, text};

/// An element type, two good elements, and two bad ones.
type Element = (&'static str, [&'static str; 2], [&'static str; 2]);

const ELEMENTS: &[Element] = &[
    ("Bool", ["true", "false"], ["1", "null"]),
    ("F64", ["1.5", "-0.0"], ["\"x\"", "true"]),
    ("F32", ["0.1", "16777217"], ["1e39", "[]"]),
    ("Rune", ["\"é\"", "\"b\""], ["\"ab\"", "\"\""]),
    ("Int", ["7", "-9"], ["1.5", "\"x\""]),
];

/// Where an argument holds the array, as a type and as JSON, and the extents.
const PLACES: &[(&str, &str, &str, &str)] = &[
    ("fixed", "#", "#", "2 1"),
    ("named", "#", "#", "n k"),
    ("any", "#", "#", "_ _"),
    ("half", "#", "#", "_ 2"),
    (
        "field",
        "⟨a: Int ∥ m: # ∥ s: String⟩",
        r##"{"a":1,"m":#,"s":"s"}"##,
        "n k",
    ),
    ("tuple", "(#, (String, #))", r##"[#,["s",#]]"##, "k n"),
    ("option", "Option (#)", r##"{"some":#}"##, "2 _"),
    ("items", "Seq (#)", "[#,#]", "_ 1"),
    ("values", "Map String (#)", r##"[["k",#]]"##, "_ _"),
];

/// The array in each place, before a vector that shares a name with it, and an
/// Int. Several parts of an input may be bad: a cell, a row of another length
/// or an extent, before or after each other. The failure has to be the one that
/// the interpreter finds first.
fn arguments(element: usize) {
    let (name, [a, b], [bad, worse]) = ELEMENTS[element];
    let mut cases = Vec::new();
    for (place, ty, json, extents) in PLACES {
        let ty = ty.replace('#', &format!("Matrix {name} {extents}"));
        let second = if extents.contains('n') { "n" } else { "_" };
        let source = format!(
            "main(p, q, k) : {ty} × Vec String {second} × Int → (Int, {ty}) ← (k + length(q), p)\n"
        );
        let values = [
            format!("[[{a}],[{b}]]"),
            format!("[[{a},{b}]]"),
            format!("[[{a},{b}],[{b},{b}],[{b},{a}]]"),
            "[]".into(),
            "[[]]".into(),
            "[[],[]]".into(),
            format!("[[{a},{b}],[{a}]]"),
            format!("[[{a}],[{a},{b}],[{bad}]]"),
            format!("[[{a},{bad}],[{a}]]"),
            format!("[[{a}],[{worse}],7]"),
            format!("[[{a}],7]"),
            format!("[{a},[{bad}]]"),
            format!("[[[{a}]]]"),
            "null".into(),
        ];
        let mut inputs = Vec::new();
        for value in &values {
            let first = json.replace('#', value);
            for (second, last) in [("[\"x\"]", "3"), ("[\"x\",\"y\"]", "null")] {
                inputs.push(format!("[{first},{second},{last}]"));
            }
        }
        let first = json.replace('#', &values[0]);
        inputs.push(format!("[{first},[\"x\",\"y\"],3]"));
        inputs.push(format!("[{first},[1],\"x\"]"));
        cases.push((place.to_string(), source, inputs));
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
fn f64_arguments_match() {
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
fn int_arguments_match() {
    arguments(4);
}

/// Programs, their inputs, and part of the message of each failure.
type Case = (
    &'static str,
    &'static str,
    &'static [(&'static str, Option<&'static str>)],
);

fn verify(programs: &[Case]) {
    let packaged = Packaged::new();
    each(programs, |(name, source, cases)| {
        let program = packaged.program(name, source);
        let inputs: Vec<_> = cases.iter().map(|&(input, _)| ("", input)).collect();
        for ((input, expected), run) in cases.iter().zip(packaged.compare(&program, &inputs)) {
            let context = format!("{name} {input}: {run:?}");
            assert_eq!(run.status.success(), expected.is_none(), "{context}");
            if let Some(expected) = expected {
                let message = diagnostic(&run)["message"].as_str().unwrap().to_owned();
                assert!(message.contains(expected), "{context}");
            }
        }
    });
}

#[test]
fn arguments_of_a_higher_rank_match() {
    verify(&[
        (
            "rank-three",
            "main(t, s) : Array Int [n,k,_] × String → (Int, Array Int [n,k,_]) ← (length(t), t)\n",
            &[
                ("[[[[1,2]],[[3,4]]],\"s\"]", None),
                ("[[[[]]],\"s\"]", None),
                (
                    "[[[[1],[1,2]],[[\"x\"]]],\"s\"]",
                    Some("element 2 has shape [2]; expected [1]"),
                ),
                (
                    "[[[[1]],[[1,2]]],\"s\"]",
                    Some("element 2 has shape [1, 2]; expected [1, 1]"),
                ),
                (
                    "[[[[1]],[]],\"s\"]",
                    Some("array extent 0 does not match expected 1"),
                ),
                ("[[[[1]],[[\"x\"]]],\"s\"]", Some("expected Int")),
            ],
        ),
        (
            "rank-eight",
            "main(t, s) : Array Bool [_,_,_,_,_,_,_,2] × String → Array Bool [_,_,_,_,_,_,_,2] ← t\n",
            &[
                ("[[[[[[[[[true,false]]]]]]]],\"s\"]", None),
                (
                    "[[[[[[[[[true]]]]]]]],\"s\"]",
                    Some("does not match expected 2"),
                ),
            ],
        ),
        // The product of the extents is zero, or counts each of them as one at
        // least. No large input is necessary to pass the limit (bn-ptqn1).
        (
            "limit",
            "main(m, s) : Matrix Int 0 9223372036854775807 × String → Int ← length(m)\n",
            &[("[[],\"s\"]", Some("array exceeds element limit"))],
        ),
        (
            "limit-below",
            "main(m, s) : Matrix Bool 0 16777216 × String → Matrix Bool 0 16777216 ← m\n",
            &[("[[],\"s\"]", None)],
        ),
        (
            "limit-above",
            "main(m, s) : Matrix Bool 0 16777217 × String → Int ← length(m)\n",
            &[("[[],3]", Some("array exceeds element limit"))],
        ),
        (
            "limit-overflow",
            "main(m, s) : Array Int [0,9223372036854775807,9223372036854775807] × String → Int ← length(m)\n",
            &[("[[],\"s\"]", Some("array exceeds element limit"))],
        ),
        // The third extent cannot be multiplied, so nothing is compared.
        (
            "limit-of-the-count",
            "main(m, s) : Array Int [0,3,9223372036854775807] × String → Int ← length(m)\n",
            &[("[[],\"s\"]", Some("array element count overflow"))],
        ),
    ]);
}

#[test]
fn literals_match() {
    verify(&[
        (
            "rows",
            "main(a, b, s) : Vec Int _ × Vec Int _ × String → (Matrix Int 2 _, String) ← ([a, b], s)\n",
            &[
                ("[[1,2],[3,4],\"s\"]", None),
                ("[[],[],\"s\"]", None),
                (
                    "[[1,2],[3],\"s\"]",
                    Some("element 2 has shape [1]; expected [2]"),
                ),
            ],
        ),
        (
            "declared",
            "main(a, b, s) : Vec Int _ × Vec Int _ × String → (Matrix Int 2 3, String) ← ([a, b], s)\n",
            &[
                ("[[1,2,3],[3,4,5],\"s\"]", None),
                ("[[1,2],[3],\"s\"]", Some("element 2 has shape [1]")),
                (
                    "[[1,2],[3,4],\"s\"]",
                    Some("shape [2, 2] does not match expected [2, 3]"),
                ),
            ],
        ),
        (
            "planes",
            "main(a, b, s) : Matrix Rune _ _ × Matrix Rune _ _ × String → Array Rune [_,_,_] ← [a, b, [['z']]]\n",
            &[
                ("[[[\"a\"]],[[\"b\"]],\"s\"]", None),
                (
                    "[[[\"a\"]],[[\"b\"],[\"c\"]],\"s\"]",
                    Some("element 2 has shape [2, 1]; expected [1, 1]"),
                ),
                (
                    "[[[\"a\",\"b\"]],[[\"b\",\"c\"]],\"s\"]",
                    Some("element 3 has shape [1, 1]; expected [1, 2]"),
                ),
            ],
        ),
        // A cell fails before the shapes are compared.
        (
            "order",
            "main(a, k, s) : Vec Int _ × Int × String → Matrix Int _ _ ← [a, [[1][k], 2]]\n",
            &[
                ("[[3],1,\"s\"]", Some("index")),
                (
                    "[[3],0,\"s\"]",
                    Some("element 2 has shape [2]; expected [1]"),
                ),
            ],
        ),
        (
            "elements",
            "main(x, r, s) : F64 × Rune × String → (Matrix F64 1 2, Matrix Rune 2 1, Matrix Bool 1 2, Matrix Int 0 3, Matrix Int 2 0, Matrix U8 1 1) ←
  ([[x, 1.5]], [[r], ['b']], [[x > 0.0, true]], [], [[], []], [[7]])\n",
            &[("[2,\"a\",\"s\"]", None), ("[-0.0,\"é\",\"\"]", None)],
        ),
        // An empty matrix of a declared width counts that width.
        (
            "limit",
            "main(k, s) : Int × String → (Matrix Int 0 9223372036854775807, String) ← ([], s)\n",
            &[("[1,\"s\"]", Some("array exceeds element limit"))],
        ),
        (
            "limit-of-the-count",
            "main(k, s) : Int × String → (Array Int [0,3,9223372036854775807], String) ← ([], s)\n",
            &[("[1,\"s\"]", Some("array element count overflow"))],
        ),
        (
            "limit-of-items",
            "main(m, s) : Matrix Int 0 _ × String → (Array Int [_,_,_], String) ← ([m, m], s)\n",
            &[(
                "[[],\"s\"]",
                Some("empty collection needs a known element shape"),
            )],
        ),
        (
            "limit-of-planes",
            "made(s) : String → Matrix Int 0 8388609 ← []
wide(s) : String → Matrix Int _ _ ← made(s)
main(k, s) : Int × String → (Int, String) ← (length([wide(s), wide(s)]), s)\n",
            &[("[1,\"s\"]", Some("array exceeds element limit"))],
        ),
        (
            "below-the-limit",
            "made(s) : String → Matrix Int 0 8388608 ← []
wide(s) : String → Matrix Int _ _ ← made(s)
main(k, s) : Int × String → (Array Int [_,_,_], String) ← ([wide(s), wide(s)], s)\n",
            &[("[1,\"s\"]", None)],
        ),
    ]);
}

#[test]
fn reads_match() {
    verify(&[
        (
            "index",
            "main(m, i, j, s) : Matrix Int _ _ × Int × Int × String → (Vec Int _, Int, Int) ← (m[i], m[i][j], length(m))\n",
            &[
                ("[[[1,2],[3,4]],1,0,\"s\"]", None),
                ("[[[1,2],[3,4]],2,9,\"s\"]", Some("2")),
                ("[[[1,2],[3,4]],1,2,\"s\"]", Some("2")),
                ("[[[1,2],[3,4]],-1,0,\"s\"]", Some("-1")),
                ("[[[],[]],1,0,\"s\"]", Some("0")),
            ],
        ),
        (
            "row-elements",
            "main(m, b, t, i, s) : Matrix F64 _ 2 × Matrix Bool _ _ × Matrix Rune _ _ × Int × String → (Vec F64 2, F64, Vec Bool _, Vec Rune _, Rune) ←
  (m[i], m[i][1], b[i], t[i], t[i][0])\n",
            &[
                (
                    "[[[1,2.5],[3,-0.0]],[[true],[false]],[[\"a\"],[\"é\"]],1,\"s\"]",
                    None,
                ),
                (
                    "[[[1,2.5]],[],[],0,\"s\"]",
                    Some("empty collection needs a known element shape"),
                ),
                ("[[[1,2.5]],[[true]],[[]],0,\"s\"]", Some("0")),
            ],
        ),
        (
            "plane",
            "main(t, i, s) : Array Rune [_,_,_] × Int × String → (Matrix Rune _ _, Bool, Vec Rune _) ← (t[i], t[i] = t[0], t[i][0])\n",
            &[
                ("[[[[\"a\",\"b\"]],[[\"c\",\"d\"]]],1,\"s\"]", None),
                ("[[[[\"a\",\"b\"]],[[\"c\",\"d\"]]],0,\"s\"]", None),
                ("[[[[],[]],[[],[]]],1,\"s\"]", None),
                ("[[[[\"a\"]]],1,\"s\"]", Some("1")),
            ],
        ),
        (
            "equal",
            "main(a, b, s) : Matrix F64 _ _ × Matrix F64 _ _ × String → (Bool, Bool, Bool) ← (a = b, a ≠ b, a = [[0.0]])\n",
            &[
                ("[[[1,2]],[[1,2]],\"s\"]", None),
                ("[[[1,2]],[[1],[2]],\"s\"]", None),
                ("[[[],[]],[[]],\"s\"]", None),
                ("[[[-0.0]],[[0]],\"s\"]", None),
            ],
        ),
        // Neither has a cell, but the widths differ.
        (
            "equal-empty",
            "any(m) : Matrix Bool _ _ → Matrix Bool _ _ ← m
main(a, b, s) : Matrix Bool _ 3 × Matrix Bool _ 4 × String → (Bool, Bool) ← (any(a) = any(b), any(a) = any(a))\n",
            &[("[[],[],\"s\"]", None)],
        ),
        (
            "closure",
            "main(m, xs, s) : Matrix Int _ _ × Seq Int × String → (Seq Int, String) ← (map(i ↦ m[i][0], xs), s)\n",
            &[
                ("[[[1,2],[3,4]],[1,0],\"s\"]", None),
                ("[[[1,2],[3,4]],[1,2],\"s\"]", Some("2")),
            ],
        ),
    ]);
}

/// The inputs hold good and bad items in every order, so that a failure is the
/// first one that the interpreter finds.
fn stacks(elements: &[Element]) {
    let packaged = Packaged::new();
    let mut cases = Vec::new();
    for (name, [a, b], [bad, _]) in elements {
        let rows = [
            "[]".to_owned(),
            "[[]]".into(),
            "[[],[]]".into(),
            format!("[[{a},{b}]]"),
            format!("[[{a},{b}],[{b},{b}],[{b},{a}]]"),
            format!("[[{a}],[{a},{b}],[]]"),
            format!("[[{a},{b}],[{b},{a}],[{b}]]"),
            format!("[[],[{a}]]"),
            format!("[[{a}],[{a},{b}],[{bad}]]"),
        ];
        let inputs: Vec<_> = rows.iter().map(|rows| format!("[{rows},\"s\"]")).collect();
        // An array of Ints with bounds is no argument yet.
        let items: &[_] = if name.contains("Int[") || *name == "U8" {
            &["Seq"]
        } else {
            &["Seq", "Vec"]
        };
        for item in items {
            let ty = match *item {
                "Vec" => format!("Seq (Vec {name} _)"),
                _ => format!("Seq (Seq {name})"),
            };
            for extents in ["_ _", "_ 2"] {
                let source = format!(
                    "main(xs, s) : {ty} × String → (Matrix {name} {extents}, {ty}, String) ← (stack(xs), xs, s)\n"
                );
                cases.push((format!("{name}-{item}-{extents}"), source, inputs.clone()));
            }
        }
        let planes = [
            "[]".to_owned(),
            "[[]]".into(),
            "[[[]]]".into(),
            format!("[[[{a}],[{b}]],[[{b}],[{b}]]]"),
            format!("[[[{a}],[{b}]],[[{b}],[{b},{a}]]]"),
            format!("[[[{a}],[{b}]],[[{b}]],[[{b}],[{b},{a}]]]"),
            format!("[[[{a}],[{b}]],[]]"),
        ];
        let source = format!(
            "main(xs, s) : Seq (Seq (Seq {name})) × String → (Array {name} [_,_,1], Vec {name} _) ← (stack(xs), stack(xs[0][0]))\n"
        );
        let inputs = planes.iter().map(|planes| format!("[{planes},\"s\"]"));
        cases.push((format!("{name}-planes"), source, inputs.collect()));
    }
    each(&cases, |(label, source, inputs)| {
        let program = packaged.program(label, source);
        let inputs: Vec<_> = inputs.iter().map(|input| ("", input.as_str())).collect();
        let runs = packaged.compare(&program, &inputs);
        let failed = runs.iter().filter(|run| !run.status.success()).count();
        assert!(failed > 0 && failed < runs.len(), "{label}");
    });
}

#[test]
fn stacks_of_numbers_match() {
    stacks(&ELEMENTS[1..3]);
    stacks(&ELEMENTS[4..]);
}

/// A `Seq` keeps an Int with bounds in a row, an array in a word.
#[test]
fn stacks_of_small_elements_match() {
    stacks(&[ELEMENTS[0], ELEMENTS[3]]);
    stacks(&[
        ("Int[0..9]", ["7", "0"], ["10", "\"x\""]),
        ("U8", ["255", "0"], ["256", "null"]),
    ]);
}

/// A level is measured item by item, then compared with its declared extents,
/// then with the limit, before the next item of the level around it.
#[test]
fn stacks_are_checked_in_order() {
    const UNKNOWN: Option<&str> = Some("empty collection needs a known element shape");
    verify(&[
        (
            "stack",
            "main(xs, s) : Seq (Seq Int) × String → (Matrix Int _ _, String) ← (stack(xs), s)\n",
            &[
                ("[[[1,2],[3,4]],\"s\"]", None),
                ("[[[],[]],\"s\"]", None),
                ("[[],\"s\"]", UNKNOWN),
                (
                    "[[[1],[2,3],[4,5,6]],\"s\"]",
                    Some("element 2 has shape [2]; expected [1]"),
                ),
                (
                    "[[[1,2],[3,4],[5]],\"s\"]",
                    Some("element 3 has shape [1]; expected [2]"),
                ),
            ],
        ),
        // Each `Seq` is compared with the annotation before the next one.
        (
            "stack-declared",
            "main(xs, s) : Seq (Seq Int) × String → (Matrix Int 2 2, String) ← (stack(xs), s)\n",
            &[
                ("[[[1,2],[3,4]],\"s\"]", None),
                (
                    "[[[1,2]],\"s\"]",
                    Some("result.0: shape [1, 2] does not match expected [2, 2]"),
                ),
                (
                    "[[[1,2],[3]],\"s\"]",
                    Some("shape [1] does not match expected [2]"),
                ),
                (
                    "[[],\"s\"]",
                    Some("result.0: shape [0, 2] does not match expected [2, 2]"),
                ),
            ],
        ),
        // A vector has its shape already, so the first item decides.
        (
            "stack-vectors",
            "main(xs, s) : Seq (Vec Int _) × String → (Matrix Int _ 2, String) ← (stack(xs), s)\n",
            &[
                ("[[[1,2]],\"s\"]", None),
                ("[[],\"s\"]", None),
                (
                    "[[[1]],\"s\"]",
                    Some("shape [1, 1] does not match expected [_, 2]"),
                ),
                (
                    "[[[1],[1,2]],\"s\"]",
                    Some("element 2 has shape [2]; expected [1]"),
                ),
            ],
        ),
        (
            "stack-planes",
            "main(xs, s) : Seq (Seq (Seq Int)) × String → (Array Int [_,_,_], String) ← (stack(xs), s)\n",
            &[
                ("[[[[1],[2]],[[3],[4]]],\"s\"]", None),
                ("[[[]],\"s\"]", UNKNOWN),
                ("[[[[1]],[]],\"s\"]", UNKNOWN),
                (
                    "[[[[1]],[[1],[2,3]]],\"s\"]",
                    Some("element 2 has shape [2]; expected [1]"),
                ),
                (
                    "[[[[1]],[[1],[2]],[[1],[2,3]]],\"s\"]",
                    Some("element 2 has shape [2, 1]; expected [1, 1]"),
                ),
            ],
        ),
        (
            "stack-planes-declared",
            "main(xs, s) : Seq (Seq (Seq Int)) × String → (Array Int [_,2,1], String) ← (stack(xs), s)\n",
            &[
                ("[[[[1],[2]]],\"s\"]", None),
                ("[[],\"s\"]", None),
                (
                    "[[[]],\"s\"]",
                    Some("shape [0, 1] does not match expected [2, 1]"),
                ),
                (
                    "[[[[1],[2]],[[1]]],\"s\"]",
                    Some("shape [1, 1] does not match expected [2, 1]"),
                ),
            ],
        ),
        // The missing extent comes before the declared one.
        (
            "stack-planes-half-declared",
            "main(xs, s) : Seq (Seq (Seq Int)) × String → (Array Int [_,2,_], String) ← (stack(xs), s)\n",
            &[
                ("[[[[1],[2]]],\"s\"]", None),
                ("[[[]],\"s\"]", UNKNOWN),
                (
                    "[[[[1]]],\"s\"]",
                    Some("shape [1, 1] does not match expected [2, _]"),
                ),
            ],
        ),
        (
            "stack-matrices",
            "main(xs, s) : Seq (Matrix F64 _ _) × String → (Array F64 [_,_,_], String) ← (stack(xs), s)\n",
            &[
                ("[[[[1,2]],[[3,4]]],\"s\"]", None),
                ("[[],\"s\"]", UNKNOWN),
                (
                    "[[[[1]],[[1],[2]]],\"s\"]",
                    Some("element 2 has shape [2, 1]; expected [1, 1]"),
                ),
            ],
        ),
        (
            "stack-eight",
            "main(xs, s) : Seq (Seq (Seq (Seq (Seq (Seq (Array Bool [_,_])))))) × String → (Array Bool [_,_,_,_,_,_,_,_], String) ← (stack(xs), s)\n",
            &[
                ("[[[[[[[[[true,false]]]]]]]],\"s\"]", None),
                (
                    "[[[[[[[[[true]],[[true,false]]]]]]]],\"s\"]",
                    Some("element 2 has shape [1, 2]; expected [1, 1]"),
                ),
                (
                    "[[[[[[[[[true]]]]]]],[[[[[[[true,false]]]]]]]],\"s\"]",
                    Some(
                        "element 2 has shape [1, 1, 1, 1, 1, 1, 2]; expected [1, 1, 1, 1, 1, 1, 1]",
                    ),
                ),
            ],
        ),
        // The items of an empty array count as one at least.
        (
            "stack-limit",
            "main(xs, s) : Seq (Seq (Vec Int 9000000)) × String → (Array Int [_,_,_], String) ← (stack(xs), s)\n",
            &[
                ("[[[]],\"s\"]", None),
                ("[[[],[]],\"s\"]", Some("array exceeds element limit")),
                ("[[],\"s\"]", UNKNOWN),
            ],
        ),
        (
            "stack-limit-declared",
            "main(xs, s) : Seq (Seq (Vec Int 90000000)) × String → (Array Int [_,1,_], String) ← (stack(xs), s)\n",
            &[
                ("[[],\"s\"]", Some("array exceeds element limit")),
                (
                    "[[[]],\"s\"]",
                    Some("shape [0, 90000000] does not match expected [1, 90000000]"),
                ),
            ],
        ),
        (
            "stack-limit-of-the-count",
            "main(k, s) : Int × String → (Array Int [_,3,9223372036854775807], String) ← (stack([]), s)\n",
            &[("[1,\"s\"]", Some("array element count overflow"))],
        ),
    ]);
}

#[test]
fn stacks_in_programs_match() {
    verify(&[
        (
            "stack-equal",
            "main(a, b, s) : Seq (Seq Int) × Seq (Seq Int) × String → (Bool, Bool) ← (stack(a) = stack(b), stack(a) ≠ stack(b))\n",
            &[
                ("[[[1,2]],[[1,2]],\"s\"]", None),
                ("[[[1,2]],[[1],[2]],\"s\"]", None),
                ("[[[1],[1,2]],[],\"s\"]", Some("element 2 has shape [2]")),
                ("[[[1]],[],\"s\"]", Some("empty collection")),
            ],
        ),
        // Any body builds the items. Its failure comes before the shapes.
        (
            "stack-map",
            "main(xs, k, s) : Seq Int × Int × String → (Matrix Int _ _, String) ← (xs → map(x ↦ if x > k then [xs[x]] else [x, k]) → stack, s)\n",
            &[
                ("[[1,2],5,\"s\"]", None),
                ("[[1,0],0,\"s\"]", Some("element 2 has shape [2]; expected [1]")),
                ("[[0,1,9],0,\"s\"]", Some("index 9 is out of bounds")),
                ("[[],5,\"s\"]", Some("empty collection")),
            ],
        ),
        (
            "stack-map-inside",
            "main(xs, s) : Seq (Seq (Seq Int)) × String → (Seq (Matrix Int _ _), Array Int [_,_,_], String) ← (map(x ↦ stack(x), xs), stack(map(x ↦ stack(x), xs)), s)\n",
            &[
                ("[[[[1],[2]],[[3],[4]]],\"s\"]", None),
                (
                    "[[[[1],[2]],[[3,4],[5]]],\"s\"]",
                    Some("element 2 has shape [1]; expected [2]"),
                ),
                (
                    "[[[[1],[2]],[[3,4]]],\"s\"]",
                    Some("element 2 has shape [1, 2]; expected [2, 1]"),
                ),
            ],
        ),
        (
            "stack-state",
            "use std.seq (range)
main(xs, k, s) : Seq (Seq Int) × Seq Int × String → (Matrix Int _ _, String) ← (fold((m, i) ↦ stack(map(j ↦ map(q ↦ q + i, m[j]), range(0, length(m)))), stack(xs), k), s)\n",
            &[
                ("[[[1],[2]],[0,1],\"s\"]", None),
                ("[[[1],[9223372036854775807]],[0,1],\"s\"]", Some("overflow")),
                ("[[[1,2],[2]],[],\"s\"]", Some("element 2 has shape [1]")),
            ],
        ),
        (
            "stack-in-a-loop",
            "main(xs, k, s) : Seq (Seq Int) × Seq Int × String → (Int, String) ← (fold((t, i) ↦ t + stack(xs)[i][0], 0, k), s)\n",
            &[
                ("[[[1],[2]],[0,1,0],\"s\"]", None),
                ("[[[1],[2,3]],[],\"s\"]", None),
                ("[[[1],[2,3]],[0],\"s\"]", Some("element 2 has shape [2]")),
                ("[[[1],[2]],[0,2],\"s\"]", Some("index 2 is out of bounds")),
            ],
        ),
        (
            "stack-in-an-arm",
            "main(xs, s) : Option (Seq (Seq Int)) × String → (Matrix Int _ _, String) ←
  m ← match xs
    Some(x) → stack(x)
    None → [[0]]
  (m, s)\n",
            &[
                ("[{\"some\":[[1],[2]]},\"s\"]", None),
                ("[null,\"s\"]", None),
                ("[{\"some\":[[1],[2,3]]},\"s\"]", Some("element 2 has shape [2]")),
            ],
        ),
        // Nothing reads the array, but its items are compared.
        (
            "stack-unused",
            "main(xs, s) : Seq (Seq Int) × String → String ←
  m ← stack(xs)
  s\n",
            &[
                ("[[[1,2]],\"s\"]", None),
                ("[[[1,2],[3]],\"s\"]", Some("element 2 has shape [1]")),
            ],
        ),
        // The table replaces the sequence that the vector is.
        (
            "stack-outlives",
            "next(t, i) : (Vec Int _, Map Int (Seq Int)) × Int → (Vec Int _, Map Int (Seq Int)) ←
  v ← stack(mapGet(i, t.1))
  (v, mapInsert(i, map(x ↦ x + 1, v), t.1))
main(m, k, s) : Map Int (Seq Int) × Seq Int × String → (Vec Int _, Map Int (Seq Int)) ← fold(next, (stack(k), m), k)\n",
            &[
                ("[[[1,[5,6]],[2,[7]]],[1,2,1],\"s\"]", None),
                ("[[],[],\"s\"]", None),
            ],
        ),
        // A vector shares the sequence with the other names of it.
        (
            "stack-shared",
            "use std.seq (concat)
main(xs, b, s) : Seq Int × Seq U8 × String → (Vec Int _, Vec U8 _, Vec Int _, Seq Int, Seq U8) ←
  (stack(xs), stack(b), stack(map(x ↦ x + 1, xs)), concat([xs, [3]]), b)\n",
            &[("[[1,2],[7],\"s\"]", None), ("[[],[],\"s\"]", None)],
        ),
    ]);
}

#[test]
fn collections_of_matrices_match() {
    verify(&[
        (
            "sequence",
            "use std.seq (append)
main(q, m, s) : Seq (Matrix Int _ _) × Matrix Int _ _ × String → (Seq (Matrix Int _ _), Seq Int, Seq (Matrix Int _ _), Bool, Matrix Int _ _) ←
  r ← filter(t ↦ length(t) > 1, q)
  (append(q, [m, m]), map(t ↦ length(t), q), r, q = r, q[0])\n",
            &[
                ("[[[[1]],[[2],[3]]],[[]],\"s\"]", None),
                ("[[[[1]]],[[1]],\"s\"]", None),
                ("[[],[[1,2]],\"s\"]", Some("0")),
            ],
        ),
        (
            "map",
            "use std.collections as c
main(q, m, s) : Map Int (Matrix Rune _ _) × Matrix Rune _ _ × String → (Map Int (Matrix Rune _ _), Bool) ←
  r ← c.mapInsert(1, m, q)
  (r, r = q)\n",
            &[
                ("[[],[[\"a\"]],\"s\"]", None),
                ("[[[1,[[\"a\"]]]],[[\"a\"]],\"s\"]", None),
                ("[[[1,[[\"a\",\"b\"]]]],[[\"a\"],[\"b\"]],\"s\"]", None),
            ],
        ),
        (
            "made",
            "main(xs, s) : Seq Int × String → (Seq (Matrix Int 1 2), String) ← (map(x ↦ [[x, length(s)]], xs), s)\n",
            &[("[[1,2],\"s\"]", None), ("[[],\"s\"]", None)],
        ),
        (
            "variant",
            "type T ← A(Matrix Int _ 2) | B
main(m, k, s) : Matrix Int _ _ × Int × String → (T, String) ← (if k > 0 then A(m) else B, s)\n",
            &[
                ("[[[1,2]],1,\"s\"]", None),
                ("[[[1]],0,\"s\"]", None),
                (
                    "[[[1]],1,\"s\"]",
                    Some("shape [1, 1] does not match expected [_, 2]"),
                ),
            ],
        ),
        (
            "record",
            "type Row ← ⟨matrix: Matrix F32 _ _ ∥ price: Int ∥ label: String⟩
bump(r) : Row → Row ← ⟨r ∥ price: r.price + 1⟩
main(a, b) : Row × Row → (Row, Bool) ← (bump(a), a = b)\n",
            &[
                (
                    r#"[{"matrix":[[1,2]],"price":7,"label":"a"},{"matrix":[[1],[2]],"price":7,"label":"a"}]"#,
                    None,
                ),
                (
                    r#"[{"matrix":[[1,2]],"price":7,"label":"a"},{"matrix":[[1,2]],"price":7,"label":"a"}]"#,
                    None,
                ),
            ],
        ),
    ]);
}

#[test]
fn joins_and_loops_match() {
    verify(&[
        (
            "if",
            "main(a, b, k, s) : Matrix Int 1 2 × Matrix Int 2 1 × Int × String → (Matrix Int _ _, Int) ←
  m ← if k > 0 then a else b
  (m, length(m[0]))\n",
            &[
                ("[[[1,2]],[[1],[2]],1,\"s\"]", None),
                ("[[[1,2]],[[1],[2]],0,\"s\"]", None),
            ],
        ),
        (
            "match",
            "main(o, b, s) : Option (Matrix Rune _ _) × Matrix Rune _ _ × String → (Matrix Rune _ _, String) ←
  m ← match o
    Some(m) → m
    None → b
  (m, s)\n",
            &[
                ("[{\"some\":[[\"a\",\"b\"]]},[[\"c\"]],\"s\"]", None),
                ("[null,[[\"c\"],[\"d\"]],\"s\"]", None),
            ],
        ),
        (
            "result",
            "main(m, s) : Matrix Int _ _ × String → Result (Matrix Int _ _) (Matrix Int _ _) ← if length(m) > 1 then Ok(m) else Err(m)\n",
            &[
                ("[[[1],[2]],\"s\"]", None),
                ("[[[1,2]],\"s\"]", Some("entry returned Err([[1, 2]])")),
            ],
        ),
        (
            "fold",
            "main(m, xs, s) : Matrix Int _ _ × Seq Int × String → (Matrix Int _ _, String) ← (fold((t, x) ↦ [[x, length(t)], t[0]], m, xs), s)\n",
            &[
                ("[[[1,2]],[5,6],\"s\"]", None),
                ("[[[1,2]],[],\"s\"]", None),
                (
                    "[[[1]],[5],\"s\"]",
                    Some("element 2 has shape [1]; expected [2]"),
                ),
            ],
        ),
        (
            "iterate-declared",
            "main(m, w, k, s) : Matrix Int 1 2 × Matrix Int _ _ × Int × String → (Matrix Int 1 2, String) ← (iterate(t ↦ w, k, m), s)\n",
            &[
                ("[[[1,2]],[[3,4]],3,\"s\"]", None),
                ("[[[1,2]],[[1]],0,\"s\"]", None),
                (
                    "[[[1,2]],[[1]],3,\"s\"]",
                    Some("shape [1, 1] does not match expected [1, 2]"),
                ),
            ],
        ),
        (
            "try",
            "main(m, xs, s) : Matrix Int _ _ × Seq Int × String → (Result (Matrix Int _ _) String, String) ←
  (tryFold((t, x) ↦ if x > 0 then Ok([[x], [length(t)]]) else Err(s), m, xs), s)\n",
            &[
                ("[[[1,2]],[1,2],\"s\"]", None),
                ("[[[1,2]],[1,0],\"s\"]", None),
                ("[[[1,2]],[],\"s\"]", None),
            ],
        ),
    ]);
}

#[test]
fn declared_extents_are_compared() {
    verify(&[
        (
            "result",
            "main(m, w, s) : Matrix Int n k × Matrix Int _ _ × String → (Matrix Int n k, String) ← (w, s)\n",
            &[
                ("[[[1,2]],[[3,4]],\"s\"]", None),
                (
                    "[[[1,2]],[[1],[2]],\"s\"]",
                    Some("result.0: shape [2, 1] does not match expected [1, 2]"),
                ),
            ],
        ),
        // Names of a vector and of a matrix, a number and an unknown extent.
        (
            "mixed",
            "main(v, m, w, s) : Vec Int n × Matrix Int k _ × Array Int [_,_,_,_] × String → ⟨a: Array Int [n,k,1,_] ∥ s: String⟩ ← ⟨a: w ∥ s: s⟩\n",
            &[
                ("[[1],[[1],[2]],[[[[1]],[[2]]]],\"s\"]", None),
                (
                    "[[1],[[1]],[[[[1]],[[2]]]],\"s\"]",
                    Some("shape [1, 2, 1, 1] does not match expected [1, 1, 1, _]"),
                ),
                (
                    "[[1,2],[[1],[2]],[[[[1],[2]]]],\"s\"]",
                    Some("shape [1, 1, 2, 1] does not match expected [2, 2, 1, _]"),
                ),
            ],
        ),
        // The longest record: eight extents and eight names.
        (
            "eight-names",
            "main(p, w, s) : Array Int [a,b,c,d,e,f,g,h] × Array Int [_,_,_,_,_,_,_,_] × String → (Array Int [a,b,c,d,e,f,g,h], String) ← (w, s)\n",
            &[
                ("[[[[[[[[[1,2]]]]]]]],[[[[[[[[3,4]]]]]]]],\"s\"]", None),
                (
                    "[[[[[[[[[1,2]]]]]]]],[[[[[[[[3]]]]]]],[[[[[[[4]]]]]]]],\"s\"]",
                    Some("result.0: shape [2, 1, 1, 1, 1, 1, 1, 1] does not match expected [1, 1, 1, 1, 1, 1, 1, 2]"),
                ),
            ],
        ),
        (
            "update",
            "main(r, m) : ⟨a: Matrix Int 1 2 ∥ s: String⟩ × Matrix Int _ _ → ⟨a: Matrix Int 1 2 ∥ s: String⟩ ← ⟨r ∥ a: m⟩\n",
            &[
                ("[{\"a\":[[1,2]],\"s\":\"s\"},[[3,4]]]", None),
                (
                    "[{\"a\":[[1,2]],\"s\":\"s\"},[[3]]]",
                    Some("field a: shape [1, 1] does not match expected [1, 2]"),
                ),
            ],
        ),
        (
            "helpers",
            "option(m) : Option (Matrix Bool 1 _) → Option (Matrix Bool 1 _) ← m
items(m) : Seq (Matrix Bool _ 1) → Seq (Matrix Bool _ 1) ← m
main(m, q, s) : Option (Matrix Bool _ _) × Seq (Matrix Bool _ _) × String → (Option (Matrix Bool 1 _), Seq (Matrix Bool _ 1), String) ← (option(m), items(q), s)\n",
            &[
                ("[{\"some\":[[true]]},[[[true],[false]]],\"s\"]", None),
                ("[null,[],\"s\"]", None),
                (
                    "[{\"some\":[[true],[true]]},[[[true,true]]],\"s\"]",
                    Some("shape [2, 1] does not match expected [1, _]"),
                ),
                (
                    "[null,[[[true]],[[true,true]]],\"s\"]",
                    Some("shape [1, 2] does not match expected [_, 1]"),
                ),
            ],
        ),
    ]);
}

/// The lanes of a case that is not selected hold no matrix. Printing, equality
/// and the comparison of declared extents must not read them, and a row that
/// keeps them must equal another without a matrix.
#[test]
fn matrices_of_unselected_cases_are_not_read() {
    let packaged = Packaged::new();
    let source = "\
type T ← A(Matrix Rune _ _) | B(Int, Matrix Int _ _) | C(String)

pick(m, k) : Matrix Rune _ _ × Int → Option (Matrix Rune _ _) ← if k > 5 then Some(m) else None

two(m, w, k) : Matrix Rune _ _ × Matrix Int _ _ × Int → T ←
  if k = 0 then A(m) else if k = 1 then B(k, w) else C(\"c\")

fixed(m) : Option (Matrix Rune 1 2) → Option (Matrix Rune 1 2) ← m

main(m, w, k) : Matrix Rune _ _ × Matrix Int _ _ × Int → (T, Option (Matrix Rune 1 2), Seq (Option (Matrix Rune _ _)), Seq T, Bool, Bool, Bool, Bool) ←
  o ← pick(m, k)
  t ← two(m, w, k)
  (t, fixed(o), [o, None], [t, C(\"c\")], o = None, [o] = [None], t = C(\"c\"), [t] = [C(\"c\")])
";
    let program = packaged.program("unselected", source);
    let inputs = [
        r#"[[["a","é"]],[[1],[2]],0]"#,
        r#"[[["a","é"]],[[1],[2]],1]"#,
        r#"[[["a","é"]],[[1],[2]],2]"#,
        r#"[[["a","é"]],[[1],[2]],7]"#,
        r#"[[["a"]],[[1],[2]],2]"#,
        r#"[[["a"]],[[1],[2]],7]"#,
    ];
    let runs = packaged.compare(&program, &inputs.map(|input| ("", input)));
    let ends = |at: usize, expected: &str| {
        let printed = text(&runs[at].stdout);
        assert!(printed.ends_with(expected), "{printed}");
    };
    ends(0, "true, true, false, false)⟩\n");
    ends(2, "true, true, true, true)⟩\n");
    ends(3, "false, false, true, true)⟩\n");
    assert!(runs[4].status.success() && !runs[5].status.success());
}

/// A step replaces the matrix of its state and then fails, or stops early. The
/// heap check of these runs would find a second release.
#[test]
fn a_replaced_state_is_released_once() {
    let cells = [("rows", "Bool", "x > 0"), ("words", "Int", "x")];
    let packaged = Packaged::new();
    each(&cells, |(name, element, cell)| {
        let source = format!(
            "\
step(t, x, xs, s) : (Matrix {element} _ _, Int) × Int × Seq Int × String → (Matrix {element} _ _, Int) ←
  new ← ([[{cell}], t.0[0]], t.1 + length(t.0))
  (new.0, new.1 + xs[x])

main(m, xs, s) : Matrix {element} _ _ × Seq Int × String → ((Matrix {element} _ _, Int), Result (Matrix {element} _ _) String, String) ←
  all ← fold((t, x) ↦ step(t, x, xs, s), (m, 0), xs)
  early ← tryFold((t, x) ↦ if x > 1 then Err(s) else Ok([[{cell}], t[0]]), m, xs)
  (all, early, s)
"
        );
        let cell = if *element == "Int" { "4" } else { "true" };
        let input = |xs: &str| format!("[[[{cell}]],{xs},\"s\"]");
        let inputs = ["[]", "[0,1,0]", "[2,0,1]", "[0,1,2,9]", "[9]"].map(input);
        let wide = format!("[[[{cell},{cell}]],[0,1],\"s\"]");
        let cases: Vec<_> = inputs.iter().chain([&wide]).map(|i| ("", &i[..])).collect();
        let runs = packaged.compare(&packaged.program(name, &source), &cases);
        let passed: Vec<_> = runs.iter().map(|run| run.status.success()).collect();
        assert_eq!(passed, [true, true, true, false, false, false], "{name}");
    });
}

/// Each round replaces a matrix of 8 KiB, copies a row and drops both, so a
/// leak would exceed the address space of the run.
#[test]
fn replaced_matrices_are_released() {
    let packaged = Packaged::new();
    let source = "\
main(v, n, s) : Vec Int _ × Int × String → (Int, Int) ←
  end ← iterate(t ↦ ([t.0[1], t.0[0]], t.1 + t.0[1][0]), n, ([v, v], 0))
  (end.1, length(s))
";
    let mut program = packaged.program("rounds", source);
    program.stock = false;
    let row = vec!["1"; 512].join(",");
    // The interpreter agrees on a short run.
    packaged.compare(&program, &[("", &format!("[[{row}],50,\"s\"]"))]);
    for backend in packaged::backends() {
        let binary = packaged.build(&program, backend).1;
        let _ = std::fs::remove_file(&binary);
        let (built, binary) = packaged.build(&program, backend);
        assert!(built.status.success(), "{built:?}");
        let input = format!("[[{row}],1000000,\"s\"]");
        let run = packaged::call(&mut packaged::limited(&binary), &input);
        assert_eq!(text(&run.stdout), "⟨result: (1000000, 1)⟩\n", "{run:?}");
    }
}

/// The same for the two ways that `stack` stores its cells.
#[test]
fn replaced_stacks_are_released() {
    let packaged = Packaged::new();
    for (name, cell) in [("words", "Int"), ("numbers", "F64")] {
        let source = format!(
            "main(xs, k, n, s) : Seq (Seq {cell}) × Seq Int × Int × String → (Int, Int) ←
  end ← iterate(t ↦ (stack(map(i ↦ t.0[i], k)), t.1 + length(stack(xs))), n, (stack(xs), 0))
  (end.1, length(s))\n"
        );
        let mut program = packaged.program(name, &source);
        program.stock = false;
        let row = vec!["1"; 512].join(",");
        packaged.compare(
            &program,
            &[("", &format!("[[[{row}],[{row}]],[1,0],50,\"s\"]"))],
        );
        for backend in packaged::backends() {
            let binary = packaged.build(&program, backend).1;
            let _ = std::fs::remove_file(&binary);
            let (built, binary) = packaged.build(&program, backend);
            assert!(built.status.success(), "{built:?}");
            let input = format!("[[[{row}],[{row}]],[1,0],100000,\"s\"]");
            let run = packaged::call(&mut packaged::limited(&binary), &input);
            assert_eq!(text(&run.stdout), "⟨result: (200000, 1)⟩\n", "{run:?}");
        }
    }
}

/// The matrices are compared before the program prints anything, and a result
/// after it.
#[test]
fn effects_start_after_the_arguments_are_checked() {
    let packaged = Packaged::new();
    let mut program = packaged.program(
        "effects",
        "use std.io (printOrFail)
main(m, t) : Matrix Int n _ × ⟨t: Vec String n⟩ → Matrix Int 1 2 ←
  printOrFail(t.t[0])
  m\n",
    );
    program.effects = true;
    let inputs = [
        r#"[[[1,2]],{"t":["one"]}]"#,
        r#"[[[1]],{"t":["one"]}]"#,
        r#"[[[1,2]],{"t":["one","two"]}]"#,
        r#"[[[1,2],[3]],{"t":["one"]}]"#,
    ];
    let runs = packaged.compare(&program, &inputs.map(|input| ("", input)));
    assert!(runs[..2].iter().all(|run| run.stdout.starts_with(b"one")));
    assert!(runs[2..].iter().all(|run| run.stdout.is_empty()));
    assert!(runs[0].status.success() && !runs[1].status.success());
}

/// A task writes its failure on its own stack, which reserves the longer record
/// too. Results and messages move matrices between tasks.
#[test]
fn tasks_match() {
    let packaged = Packaged::new();
    let source = "use std.task as task
two(m) : Matrix Int _ _ → Matrix Int 1 2 ← m
work(q, k, unit) ← (f\"task {k} holds a text\", two(q[k]))
put(s, q, unit) ← discard(task.send(s, q[0]))
run(q, unit) ←
  c ← task.channel(1, q[1])
  a ← task.spawn(work(q, 0), [])
  b ← task.spawn(work(q, 1), [])
  d ← task.spawn(put(c.sender, q), [])
  x ← task.join(a)
  y ← task.join(b)
  _ ← task.join(d)
  (x, y, task.receive(c.receiver), [q[0], q[1]])
main(q) : Seq (Matrix Int _ _) → (Option (String, Matrix Int _ _), Option (String, Matrix Int 1 2), Option (Matrix Int _ _), Array Int [_,_,_]) ← task.scope(run(q))
";
    let mut program = packaged.program("tasks", source);
    program.effects = true;
    let inputs = [
        "[[[[1,2]],[[3,4]]]]",
        "[[[[1,2]],[[3]]]]",
        "[[[[1],[2]],[[3,4]]]]",
    ];
    let runs = packaged.compare(&program, &inputs.map(|input| ("", input)));
    assert!(runs[0].status.success(), "{:?}", runs[0]);
    for (run, expected) in runs[1..].iter().zip([
        "shape [1, 1] does not match expected [1, 2] [task root/1]",
        "shape [2, 1] does not match expected [1, 2] [task root/0]",
    ]) {
        assert_eq!(diagnostic(run)["message"], expected);
    }

    // `send` compares a message with the shape of its channel (bn-153bj).
    let source = "use std.task as task
put(s, m, unit) ← discard(task.send(s, m))
run(m, unit) ←
  c ← task.channel(2, [[7, 8]])
  _ ← task.spawn(put(c.sender, m), [])
  task.receive(c.receiver)
main(m, s) : Matrix Int _ _ × String → (Option (Matrix Int _ _), String) ← (task.scope(run(m)), s)
";
    let mut program = packaged.program("channel", source);
    program.effects = true;
    let inputs = ["[[[5,6]],\"s\"]", "[[[5],[6]],\"s\"]"];
    let runs = packaged.compare(&program, &inputs.map(|input| ("", input)));
    assert!(runs[0].status.success(), "{:?}", runs[0]);
    assert_eq!(
        diagnostic(&runs[1])["message"],
        "shape [2, 1] does not match expected [1, 2] [task root/0]"
    );
}

/// A list of vectors is stored as a list of lists is, so it can be one
/// wherever `run` accepts it (bn-28cny).
#[test]
fn a_list_of_vectors_is_a_list_of_lists() {
    let cases: &[(&str, &str, &[&str])] = &[
        (
            "argument",
            "f(x) : Seq (Seq Int) → Seq (Seq Int) ← [..x, [9]]\nmain(v, s) : Seq (Vec Int _) × String → (Seq (Seq Int), Seq (Vec Int _), String) ← (f(v), v, s)\n",
            &["[[[1,2],[3,4,5]],\"s\"]", "[[],\"s\"]", "[[[]],\"s\"]"],
        ),
        (
            "cells",
            "f(x) : Seq (Seq F64) → Seq (Seq F64) ← x\ng(x) : Seq (Seq Bool) → Seq (Seq Bool) ← x\nh(x) : Seq (Seq F32) → F32 ← x[0][1]\nmain(a, b, c, s) : Seq (Vec F64 _) × Seq (Vec Bool _) × Seq (Vec F32 _) × String → (Seq (Seq F64), Seq (Seq Bool), F32, String) ← (f(a), g(b), h(c), s)\n",
            &[
                "[[[1.5,-0.0]],[[true],[]],[[1,2.5]],\"s\"]",
                "[[],[],[[1]],\"s\"]",
            ],
        ),
        (
            "built",
            "main(m, v, s) : Matrix Int _ _ × Vec Int _ × String → (Seq (Seq Int), Seq (Seq Int)) ← (fold((t, r) ↦ [..t, r], [], m), fold((t, i) ↦ [..t, v], [], [7, 8]))\n",
            &["[[[1,2],[3,4]],[5],\"s\"]"],
        ),
        (
            "meeting",
            "main(a, b, s) : Seq (Vec Int _) × Seq (Seq Int) × String → (Bool, Seq (Seq Int), Seq (Seq Int)) ← (a = b, if s = \"a\" then a else b, [..a, ..b])\n",
            &["[[[1,2]],[[1,2]],\"a\"]", "[[[1,2]],[[1],[2]],\"b\"]"],
        ),
        (
            "deeper",
            "f(x) : Seq (Seq (Seq Int)) → (Int, Seq (Seq (Seq Int))) ← (sum(x[0][0]), x)\ng(x) : Seq (Option (Seq Int)) → Seq (Option (Seq Int)) ← x\nh(x) : Seq (String, Seq Int) → Seq (String, Seq Int) ← x\nmain(a, b, c) : Seq (Seq (Vec Int _)) × Seq (Option (Vec Int _)) × Seq (String, Vec Int _) → ((Int, Seq (Seq (Seq Int))), Seq (Option (Seq Int)), Seq (String, Seq Int)) ← (f(a), g(b), h(c))\n",
            &[
                "[[[[1,2],[]]],[null,{\"some\":[1]}],[[\"a text that is not stored inline\",[1,2]]]]",
            ],
        ),
        (
            "declared",
            "f(x) : Seq (Vec Int 2) → Int ← length(x)\nmain(v, s) : Seq (Vec Int _) × String → (Int, String) ← (f(v), s)\n",
            &["[[[1,2],[3,4]],\"s\"]", "[[[1,2],[3]],\"s\"]"],
        ),
        (
            // Lists of numbers with bounds, which have another storage.
            "bounds",
            "main(x, y) : Seq (Seq U8) × Seq (Seq Int[0..9]) → (Seq (Seq U8), Int, Seq (Seq Int[0..9])) ← ([..x, x[0]], toInt(x[0][1]), y)\n",
            &["[[[1,255]],[[0,9],[]]]"],
        ),
    ];
    let packaged = Packaged::new();
    each(cases, |(name, source, inputs)| {
        let program = packaged.program(name, source);
        let inputs: Vec<_> = inputs.iter().map(|&input| ("", input)).collect();
        packaged.compare(&program, &inputs);
    });
    // Words are no rows.
    for (name, ty) in [("u8", "U8"), ("range", "Int[0..9]")] {
        let source = format!(
            "f(x) : Seq (Seq {ty}) → Seq (Seq {ty}) ← x\nmain(v, s) : Seq (Vec {ty} _) × String → (Seq (Seq {ty}), String) ← (f(v), s)\n"
        );
        let program = packaged.program(name, &source);
        let refusal = (
            "native SSA",
            "a collection would need every element converted to a wider element type",
        );
        packaged.refuses(&program, ("", "[[[1,9]],\"s\"]"), refusal);
    }
}

/// A function that takes a `Seq` gets a list with a copy of each row, or of
/// each array of a lower rank (bn-3qtj5).
#[test]
fn a_function_can_take_a_matrix_as_a_seq() {
    let cases: &[(&str, &str, &[&str])] = &[
        (
            "sums",
            "sums(x) : Seq (Seq Int) → Seq Int ← map(r ↦ sum(r), x)\nmain(m, s) : Matrix Int _ _ × String → (Seq Int, String) ← (sums(m), s)\n",
            &["[[[1,2],[3,4]],\"s\"]", "[[[1,9223372036854775807]],\"s\"]"],
        ),
        (
            "cells",
            "a(x) : Seq (Seq F64) → Seq (Seq F64) ← x\nb(x) : Seq (Seq F32) → Seq (Seq F32) ← x\nc(x) : Seq (Seq Bool) → Seq (Seq Bool) ← x\nmain(p, q, r, s) : Matrix F64 _ _ × Matrix F32 _ _ × Matrix Bool _ _ × String → (Seq (Seq F64), Seq (Seq F32), Seq (Seq Bool), String) ← (a(p), b(q), c(r), s)\n",
            &["[[[1.5,-0.0],[2,4]],[[0.1],[0.2]],[[true,false]],\"s\"]"],
        ),
        (
            // The length is compared only if there is a row.
            "declared",
            "count(x) : Seq (Vec Int 2) → Int ← length(x)\nmain(m, s) : Matrix Int _ _ × String → (Int, String) ← (count(m), s)\n",
            &["[[[1,2],[3,4]],\"s\"]", "[[[1,2,3]],\"s\"]", "[[[]],\"s\"]"],
        ),
        (
            "declared-empty",
            "count(x) : Seq (Vec Int _) → Int ← length(x)\nboth(x) : Seq (Vec Int 2) → Int ← length(x)\nloose(m) : Matrix Int _ _ → Int ← both(m)\nmain(m, s) : Matrix Int 0 3 × String → (Int, Int, String) ← (count(m), loose(m), s)\n",
            &["[[],\"s\"]"],
        ),
        (
            "planes",
            "firsts(x) : Seq (Matrix Int _ 2) → (Seq Int, Seq (Matrix Int _ 2)) ← (map(m ↦ m[0][1], x), x)\nmain(a, s) : Array Int [_, _, _] × String → ((Seq Int, Seq (Matrix Int _ 2)), String) ← (firsts(a), s)\n",
            &[
                "[[[[1,2],[3,4]],[[5,6],[7,8]]],\"s\"]",
                "[[[[1,2,3]]],\"s\"]",
            ],
        ),
        (
            // The list and the matrix live on, and the list grows.
            "owners",
            "more(x, r) : Seq (Seq Int) × Seq Int → Seq (Seq Int) ← [..x, r]\nmain(m, s) : Matrix Int _ _ × String → (Seq (Seq Int), Matrix Int _ _, String) ← (more(more(m, m[0]), []), m, s)\n",
            &["[[[1,2],[3,4]],\"s\"]", "[[[],[]],\"s\"]"],
        ),
        (
            // The way out that the refusal of an equality names.
            "equality",
            "same(a, b) : Seq (Seq Int) × Seq (Seq Int) → Bool ← a = b\nmain(m, x, s) : Matrix Int _ _ × Seq (Seq Int) × String → (Bool, String) ← (same(m, x), s)\n",
            &[
                "[[[1,2],[3,4]],[[1,2],[3,4]],\"s\"]",
                "[[[1,2]],[[1],[2]],\"s\"]",
            ],
        ),
        (
            "no-text",
            "g(rows: Seq (Seq Int)) → Int ← length(rows) * 10 + rows[1][0]\nmain(u: Int) → Int ← g([[1, 2], [u, 4]])\n",
            &["[3]"],
        ),
    ];
    let packaged = Packaged::new();
    each(cases, |(name, source, inputs)| {
        let program = packaged.program(name, source);
        let inputs: Vec<_> = inputs.iter().map(|&input| ("", input)).collect();
        packaged.compare(&program, &inputs);
    });
}

/// A loop over a matrix takes its rows, and one over an array of a higher rank
/// the arrays inside of it (bn-f1mlw). The language has these loops only.
#[test]
fn loops_go_over_the_rows() {
    let cases: &[(&str, &str, &[&str])] = &[
        (
            "fold-int",
            "main(m, s) : Matrix Int _ _ × String → (Int, String) ← (fold((t, r) ↦ t + quotient(12, r[1]), 0, m), s)\n",
            &[
                "[[[1,2],[3,4]],\"s\"]",
                "[[[1,2],[3,0],[5]],\"s\"]",
                "[[[1,2],[3,0],[5,6]],\"s\"]",
                "[[[1],[3]],\"s\"]",
            ],
        ),
        (
            "no-rows",
            "main(m, s) : Matrix Int 0 3 × String → (Int, Seq Int, String) ← (fold((t, r) ↦ t + 1, 0, m), scan((t, r) ↦ t + 1, 0, m), s)\n",
            &["[[],\"s\"]"],
        ),
        (
            "empty-rows",
            "main(m, s) : Matrix F64 _ 0 × String → (Int, String) ← (fold((t, r) ↦ t + 1 + length(r), 0, m), s)\n",
            &["[[[],[]],\"s\"]"],
        ),
        (
            "cells",
            "main(a, b, c, u, s) : Matrix F64 _ _ × Matrix F32 _ _ × Matrix Bool _ _ × Matrix U8 _ _ × String → (F64, F32, Int, Int, String) ← (fold((t, r) ↦ t + sum(r), 0.0, a), fold((t, r) ↦ t + r[0], 0, b), fold((t, r) ↦ if r[1] then t + 1 else t, 0, c), fold((t, r) ↦ t + toInt(r[0]), 0, u), s)\n",
            &["[[[1.5,-0.0],[2,4]],[[0.1],[0.2]],[[true,false],[false,true]],[[250],[3]],\"s\"]"],
        ),
        (
            // The state owns the row before, and texts made from it.
            "owners",
            "main(m, s) : Matrix Int _ _ × String → (Vec Int _, Seq String) ← fold((t, r) ↦ (r, [..t.1, f\"{s}: {t.0} then {r}\"]), (m[0], []), m)\n",
            &[
                "[[[1,2],[3,4],[5,6]],\"longer than any inline text\"]",
                "[[],\"s\"]",
            ],
        ),
        (
            "declared",
            "main(m, z, s) : Matrix Int _ _ × Vec Int 2 × String → (Vec Int 2, String) ← (fold((t, r) ↦ r, z, m), s)\n",
            &[
                "[[[1,2],[3,4]],[0,0],\"s\"]",
                "[[[1,2,3]],[0,0],\"s\"]",
                "[[],[0,0],\"s\"]",
            ],
        ),
        (
            "scans",
            "main(m, s) : Matrix Int _ _ × String → (Seq Int, Seq (Seq Int), Seq String) ← (scan((t, r) ↦ t + r[0], 0, m), scan((t, r) ↦ [..t, r[0]], [0], m), scan((t, r) ↦ f\"{t}{r[1]}\", s, m))\n",
            &[
                "[[[1,2],[3,4]],\"s\"]",
                "[[[9223372036854775807,2],[1,4]],\"s\"]",
            ],
        ),
        (
            "while",
            "main(m, s) : Matrix Int _ _ × String → (Int, String) ← foldWhile((t, r) ↦ if r[0] > 2 then Stop((t.0, f\"{r}\")) else Continue((t.0 + r[1], t.1)), (0, s), m)\n",
            &["[[[1,2],[3,4],[5,6]],\"s\"]", "[[[1,2]],\"s\"]"],
        ),
        (
            "planes",
            "main(m, s) : Array Int [_, _, _] × String → (Int, Matrix Int _ _, String) ← (fold((t, p) ↦ fold((u, r) ↦ u × 2 + r[1], t, p), 0, m), fold((t, p) ↦ p, m[0], m), s)\n",
            &["[[[[1,2],[3,4]],[[5,6],[7,8]]],\"s\"]"],
        ),
        (
            // Without text beside it, and with a matrix that is made here.
            "made",
            "main(n) : Int → Seq Int ← fold((t, r) ↦ [..t, r[0] - r[1]], [], [[n, 1], [n × n, 2], [3, n]])\n",
            &["[5]"],
        ),
    ];
    let packaged = Packaged::new();
    each(cases, |(name, source, inputs)| {
        let program = packaged.program(name, source);
        let inputs: Vec<_> = inputs.iter().map(|&input| ("", input)).collect();
        packaged.compare(&program, &inputs);
    });
}

/// Rows are read one after another, also if each of them prints.
#[test]
fn a_loop_over_rows_can_print() {
    let packaged = Packaged::new();
    let source = "use std.io (printOrFail)
main(m, s) : Matrix Int _ _ × String → Int ←
  for r in m
    printOrFail(f\"{s} {quotient(6, r[0])}\")
  length(m)
";
    let mut program = packaged.program("print", source);
    program.effects = true;
    let runs = packaged.compare(
        &program,
        &[("", "[[[1],[2]],\"s\"]"), ("", "[[[1],[0],[2]],\"s\"]")],
    );
    assert!(text(&runs[1].stdout).starts_with("s 6\n"), "{:?}", runs[1]);
    assert!(!runs[1].status.success());
}

/// Sources with their inputs, and how many of these fail.
fn computes(cases: &[(&str, &str, &[&str], usize)]) {
    let packaged = Packaged::new();
    each(cases, |&(name, source, inputs, failures)| {
        let program = packaged.program(name, source);
        let inputs: Vec<_> = inputs.iter().map(|&input| ("", input)).collect();
        let runs = packaged.compare(&program, &inputs);
        let failed = runs.iter().filter(|run| !run.status.success()).count();
        assert_eq!(failed, failures, "{name}: {runs:?}");
    });
}

/// An axis of extent one is stretched, on either side. A failure names the cell
/// of the result, and shapes that do not fit come before every cell.
#[test]
fn arithmetic_beside_text() {
    computes(&[
        (
            "number",
            "main(m, k, s) : Matrix F64 _ _ × F64 × String → (Matrix F64 _ _, Matrix F64 _ _, Matrix F64 _ _, Matrix F64 _ _, String) ← (m - k, k - m, m ÷ k, k ÷ m, s)\n",
            &[
                "[[[1,2],[3,4]],3,\"s\"]",
                "[[[-0.0,2]],-0.0,\"s\"]",
                "[[[1,2],[3,0]],3,\"s\"]",
                "[[[1e308,2]],1e-10,\"s\"]",
            ],
            3,
        ),
        (
            "row",
            "main(m, r, s) : Matrix Int _ _ × Vec Int _ × String → (Matrix Int _ _, Matrix Int _ _, String) ← (m - r, r - m, s)\n",
            &[
                "[[[1,2],[3,4]],[5,6],\"s\"]",
                "[[[1,2],[3,4]],[5],\"s\"]",
                "[[[1],[3]],[5,6,7],\"s\"]",
                "[[[1,2]],[1,2,3],\"s\"]",
                "[[[1,2],[3,-5]],[1,9223372036854775807],\"s\"]",
                "[[[],[]],[1],\"s\"]",
                "[[[],[]],[1,2],\"s\"]",
            ],
            3,
        ),
        (
            "column-and-planes",
            "main(m, c, a, s) : Matrix Int _ _ × Matrix Int _ 1 × Array Int [_, _, _] × String → (Matrix Int _ _, Array Int [_, _, _], String) ← (m × c + c, a - m × c, s)\n",
            &[
                "[[[1,2],[3,4]],[[5],[6]],[[[1,2],[3,4]]],\"s\"]",
                "[[[1,2]],[[5],[6],[7]],[[[1],[2],[3]],[[4],[5],[6]]],\"s\"]",
                "[[[1,2]],[[5],[6]],[[[1],[2],[3]]],\"s\"]",
                "[[[1,2],[3,4],[5,6]],[[5],[6]],[[[1]]],\"s\"]",
            ],
            2,
        ),
        (
            // Whole numbers divide exactly, and only a length turns into an F32.
            "quotients",
            "main(m, k, f, s) : Matrix Int _ _ × Int × Matrix F32 _ _ × String → (Matrix F64 _ _, Matrix F64 _ _, Matrix F32 _ _, String) ← (m ÷ k, k ÷ m, f ÷ length(f), s)\n",
            &[
                "[[[1,2],[9223372036854775807,-9007199254740993]],3,[[1,2],[3,4],[5,6]],\"s\"]",
                "[[[1,0]],3,[[1]],\"s\"]",
                "[[[1,2]],0,[[1]],\"s\"]",
            ],
            2,
        ),
        (
            "narrow",
            "main(m, n, s) : Matrix U8 _ _ × Matrix I64 _ _ × String → (Matrix U8 _ _, U8, Matrix I64 _ _, I64, String) ← (m + m, sum(m), n × n, sum(n), s)\n",
            &[
                "[[[1,2]],[[3,4]],\"s\"]",
                "[[[1,200]],[[3,4]],\"s\"]",
                "[[[100,100,100]],[[3,4]],\"s\"]",
                "[[[1]],[[3,9223372036854775807]],\"s\"]",
            ],
            3,
        ),
    ]);
}

/// Cells are added in their order, bit for bit, and a sum that leaves 64 bits
/// fails there, even if later cells would bring it back.
#[test]
fn sums_and_products_beside_text() {
    computes(&[
        (
            "int",
            "main(m, s) : Matrix Int _ _ × String → (Int, Int, String) ← (sum(m), product(m), s)\n",
            &[
                "[[[1,2],[3,4]],\"s\"]",
                "[[[],[]],\"s\"]",
                "[[[9223372036854775807,-1],[1,0]],\"s\"]",
                "[[[9223372036854775807,1],[-1,0]],\"s\"]",
                "[[[0,9223372036854775807],[-5,2]],\"s\"]",
                "[[[4611686018427387904,1],[2,0]],\"s\"]",
            ],
            2,
        ),
        (
            "f64",
            "main(m, s) : Matrix F64 _ _ × String → (F64, F64, String) ← (sum(m), product(m), s)\n",
            &[
                "[[[1e16,1.0],[-1e16,1.0]],\"s\"]",
                "[[[1.0,1e16],[1.0,-1e16]],\"s\"]",
                "[[[0.1,0.2],[0.3,0.4]],\"s\"]",
                "[[[-0.0,-0.0]],\"s\"]",
                "[[[1e308,1e308],[-1e308,0.0]],\"s\"]",
                "[[[1e-200,1e-200],[1e200,1e200]],\"s\"]",
            ],
            1,
        ),
        (
            "f32",
            "main(a, s) : Array F32 [_, _, _] × String → (F32, F32, String) ← (sum(a), product(a), s)\n",
            &[
                "[[[[16777216,1],[1,-16777216]]],\"s\"]",
                "[[[[0.1],[0.2]],[[0.3],[0.4]]],\"s\"]",
                "[[[[3e38],[3e38]]],\"s\"]",
            ],
            1,
        ),
    ]);
}

/// The first failure in the order of `run`, whatever is around it.
#[test]
fn matrix_failures_keep_their_order() {
    computes(&[
        (
            "steps",
            "main(m, n, k, s) : Matrix Int _ _ × Matrix Int _ _ × Int × String → (Matrix Int _ _, Int, Int, String) ←\n  a ← quotient(6, k)\n  b ← m + n\n  c ← quotient(6, k - 1)\n  (b × m + n[0], sum(b) + a, c, s)\n",
            &[
                "[[[1,2]],[[3,4]],2,\"s\"]",
                "[[[1,2]],[[3,4,5]],0,\"s\"]",
                "[[[1,2]],[[3,4,5]],1,\"s\"]",
                "[[[1,9223372036854775807]],[[3,4]],1,\"s\"]",
                "[[[1,9223372036854775807]],[[3,0]],1,\"s\"]",
                "[[[1,9223372036854775807]],[[3,0]],3,\"s\"]",
            ],
            5,
        ),
        (
            "one-expression",
            "main(m, n, s) : Matrix Int _ _ × Matrix Int _ _ × String → (Int, String) ← (sum(m × m) - sum(n + m[0]) × sum(m - n), s)\n",
            &[
                "[[[1,2]],[[3,4]],\"s\"]",
                "[[[9223372036854775807,2]],[[3,4,5]],\"s\"]",
                "[[[1,2]],[[3,4,5]],\"s\"]",
            ],
            2,
        ),
        (
            "branch",
            "main(m, n, k, s) : Matrix Int _ _ × Matrix Int _ _ × Int × String → (Int, String) ← (if k > 0 then sum(m + n) else sum(m), s)\n",
            &["[[[1,2]],[[3,4,5]],0,\"s\"]", "[[[1,2]],[[3,4,5]],1,\"s\"]"],
            1,
        ),
        (
            "clause",
            "f(m) : Matrix Int _ _ → Result Int String\n  spec\n    requires sum(m × m) > 4\n  ← Ok(length(m))\nmain(m, s) : Matrix Int _ _ × String → Result Int String ← f(m)\n",
            &[
                "[[[1,2]],\"s\"]",
                "[[[1,1]],\"s\"]",
                "[[[9223372036854775807,1]],\"s\"]",
            ],
            2,
        ),
    ]);
}

/// Matrices that loops, variants, tables and tasks hold.
#[test]
fn matrix_arithmetic_inside_other_values() {
    computes(&[
        (
            "held",
            "use std.collections as c\ntype T ← Leaf(Matrix F64 _ _) | Pair(Matrix F64 _ _, Matrix F64 _ _)\ntotal(t) : T → F64 ← match t\n  Leaf(m) → sum(m × 2.0)\n  Pair(a, b) → sum(a - b)\nmain(ms, s) : Seq (Matrix F64 _ _) × String → (Seq (Matrix F64 _ _), Map String (Matrix F64 _ _), F64, F64) ←\n  d ← map(m ↦ m + m[0], ms)\n  (d, c.mapFromEntries([(s, d[0] - 1.0)]), total(Leaf(ms[0])), total(Pair(ms[0], d[0])))\n",
            &["[[[[1,2],[3,4]],[[0.5]]],\"s\"]", "[[],\"s\"]"],
            1,
        ),
        (
            "state",
            "main(m, k, s) : Matrix Int _ _ × Int × String → (Matrix Int _ _, Matrix Int _ _, String) ← (fold((a, i) ↦ a × k + m, m, [1, 2, 3]), m, s)\n",
            &[
                "[[[1,2],[3,4]],2,\"s\"]",
                "[[[1,2],[3,4000000000]],4000000,\"s\"]",
            ],
            1,
        ),
        (
            "tasks",
            "use std.task as task\nwork(m, unit) ←\n  a ← task.spawn(unit ↦ sum(m × 2), [])\n  b ← task.spawn(unit ↦ sum(m + m), [])\n  (task.join(a), task.join(b))\nmain(m, s) : Matrix Int _ _ × String → ((Option Int, Option Int), String) ← (task.scope(work(m)), s)\n",
            &["[[[1,2]],\"s\"]", "[[[9223372036854775807,2]],\"s\"]"],
            1,
        ),
    ]);
    let packaged = Packaged::new();
    let source = "use std.io (printOrFail)
main(m, n, s) : Matrix Int _ _ × Matrix Int _ _ × String → Unit ←
  printOrFail(s)
  t ← m + n
  printOrFail(f\"{t}\")
  printOrFail(f\"{sum(t × t)}\")
";
    let mut program = packaged.program("prints", source);
    program.effects = true;
    let inputs = [
        "[[[1,2]],[[3,4]],\"s\"]",
        "[[[1,2]],[[3,4,5]],\"s\"]",
        "[[[1,2]],[[3,9223372036854775000]],\"s\"]",
    ];
    let runs = packaged.compare(&program, &inputs.map(|input| ("", input)));
    let printed = runs.iter().map(|run| text(&run.stdout).lines().count());
    assert_eq!(printed.collect::<Vec<_>>()[1..], [1, 2]);
}

/// The size limit holds before anything is allocated.
#[test]
fn a_stretched_result_can_be_too_large() {
    let packaged = Packaged::new();
    let source = "main(c, r, s) : Matrix Int _ 1 × Matrix Int 1 _ × String → (Int, String) ← (length(c + r), s)\n";
    let program = packaged.program("limit", source);
    let input = |n: usize| {
        let row = vec!["1"; n].join(",");
        format!("[[{}],[[{row}]],\"s\"]", vec!["[1]"; n].join(","))
    };
    let (large, small) = (input(9000), input(30));
    let runs = packaged.compare(&program, &[("", &large), ("", &small)]);
    let message = &diagnostic(&runs[0])["message"];
    assert!(
        message.as_str().unwrap().contains("element limit"),
        "{message}"
    );
    assert!(runs[1].status.success());
}

/// What later steps have to lower. The interpreter runs each program.
#[test]
fn the_rest_is_refused() {
    let packaged = Packaged::new();
    let input = "[[[1,2]],\"s\"]";
    let cases = [
        (
            "bytes",
            "count(x) : Seq (Seq U8) → Int ← length(x)\nmain(m, s) : Matrix U8 _ _ × String → Int ← count(m)\n",
            "array to Seq",
            "only a one-dimensional array can be read as a Seq here",
        ),
        (
            "planes-to-numbers",
            "count(x) : Seq (Seq (Seq Int)) → Int ← length(x)\nplanes(a) : Array Int [_, _, _] → Int ← count(a)\nmain(m, s) : Matrix Int _ _ × String → Int ← planes([m, m])\n",
            "array to Seq",
            "only a one-dimensional array can be read as a Seq here",
        ),
        (
            "branches",
            "main(m, s) : Matrix Int _ _ × String → Seq (Seq Int) ← if s = \"a\" then m else [[1]]\n",
            "if",
            "only a one-dimensional array can be read as a Seq here",
        ),
    ];
    for (name, source, operation, message) in cases {
        let program = packaged.program(name, source);
        packaged.refuses(&program, ("", input), (operation, message));
    }
    // Nor may an equality read a matrix as sequences (bn-3qtj5).
    for (name, left, right, value) in [
        ("equal", "Matrix Int _ _", "Seq (Seq Int)", "[[1,2]]"),
        (
            "equal-inside",
            "Option (Matrix Int _ _)",
            "Option (Seq (Vec Int 2))",
            r#"{"some":[[1,2]]}"#,
        ),
        (
            "equal-planes",
            "Array Int [_,_,_]",
            "Seq (Matrix Int _ _)",
            "[[[1,2]]]",
        ),
    ] {
        let source = format!("main(a, b, s) : {left} × {right} × String → Bool ← a = b\n");
        let input = format!("[{value},{value},\"s\"]");
        let message = "only a one-dimensional array can be read as a Seq here; a function that takes a Seq can get the rows of a matrix (bn-3qtj5)";
        let program = packaged.program(name, &source);
        packaged.refuses(&program, ("", &input), ("equality", message));
    }
    // The layout of an argument has this number for `_`, so any length passed.
    for ty in ["Vec Int", "Vec Bool", "Matrix Int _"] {
        let source =
            format!("main(o, s) : Option ({ty} 18446744073709551615) × String → String ← s\n");
        let program = packaged.program("widest", &source);
        let message = "this fixed extent cannot be compared at run time yet";
        packaged.refuses(&program, ("", "[null,\"s\"]"), ("launcher", message));
    }
}
