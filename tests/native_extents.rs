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

use packaged::{Packaged, diagnostic, each, text};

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

const STEPS: &[Case] = &[
    (
        // What the refusal of a shared name suggests (bn-f3xbs).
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

fn verify(cases: &[Case]) {
    let packaged = Packaged::new();
    each(cases, |(name, source, inputs)| {
        check(&packaged, name, source, inputs, false);
    });
}

fn check(packaged: &Packaged, name: &str, source: &str, inputs: &[Input], effects: bool) {
    let mut program = packaged.program(name, source);
    program.effects = effects;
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
        if effects {
            assert!(text(&run.stdout).starts_with("one\ntwo"), "{context}");
        }
    }
}

#[test]
fn results_keep_their_declared_extents() {
    verify(RESULTS);
}

#[test]
fn steps_keep_their_declared_extents() {
    verify(STEPS);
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
    check(&packaged, "effects", source, inputs, true);
}

/// Native builds cannot make these comparisons yet, so they are refused.
#[test]
fn extents_that_are_not_compared_are_refused() {
    const NESTED: &str = "a fixed extent inside a nested value needs a run-time check";
    const SHARED: &str = "the extent 'n' names more than one input axis, and native builds cannot compare them yet; give each axis its own name and compare the lengths in the body";
    let packaged = Packaged::new();
    let cases = [
        (
            // bn-f3xbs
            "shared-name",
            "main(a, b, s) : Vec Int n × Vec Int n × String → Int ← sum(a) + sum(b)\n",
            r#"[[1],[2],"s"]"#,
            ("entry", SHARED),
        ),
        (
            "shared-field-name",
            "main(p, s) : ⟨a: Vec Int n ∥ b: Vec Int n⟩ × String → Int ← sum(p.a)\n",
            r#"[{"a":[1],"b":[2]},"s"]"#,
            ("entry", SHARED),
        ),
        (
            "nested-ascription",
            "two(p) : ⟨a: Vec Int _ ∥ s: String⟩ → ⟨a: Vec Int 2 ∥ s: String⟩ ← p
main(p) : ⟨a: Vec Int _ ∥ s: String⟩ → Int ← sum(two(p).a)\n",
            r#"[{"a":[1,2],"s":"x"}]"#,
            ("type ascription", NESTED),
        ),
    ];
    each(&cases, |&(name, source, input, expected)| {
        packaged.refuses(&packaged.program(name, source), ("", input), expected);
    });
}

/// A type with a length in each vector.
#[derive(Clone)]
enum Tree {
    Int,
    Text,
    Vector(usize),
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
                _ => Tree::Vector(self.below(4)),
            };
        }
        let inner = |draw: &mut Self| Box::new(draw.tree(depth - 1, item));
        match self.below(if item { 7 } else { 11 }) {
            0 | 1 => Tree::Vector(self.below(4)),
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
        if let Tree::Vector(length) = tree {
            let any = loose || self.below(5) == 0;
            return if any {
                "Vec Int _".into()
            } else {
                format!("Vec Int {length}")
            };
        }
        let mut inner = |tree: &Tree| self.ty(tree, loose);
        match tree {
            Tree::Int => "Int".into(),
            Tree::Text => "String".into(),
            Tree::Vector(_) => unreachable!(),
            Tree::Option(some) => format!("Option ({})", inner(some)),
            Tree::Result(ok, error) => format!("Result ({}) ({})", inner(ok), inner(error)),
            Tree::Tuple(items) => format!("({}, {})", inner(&items[0]), inner(&items[1])),
            Tree::Record(items) => format!("⟨a: {} ∥ b: {}⟩", inner(&items[0]), inner(&items[1])),
            Tree::Items(item) => format!("Seq ({})", inner(item)),
            Tree::Map(value) => format!("Map String ({})", inner(value)),
        }
    }

    /// A value in which one of `wrong` vectors has another length.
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

/// `TESSERA_EXTENT_SEED` replays another draw, and `TESSERA_EXTENT_PROGRAMS`
/// draws more programs.
#[test]
fn generated_results_keep_their_declared_extents() {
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
        let source = match index % 3 {
            0 => format!("main(p) : {loose} → {fixed} ← p\n"),
            1 => format!("main(p) : {loose} → {fixed} ← ⟨a: p.a ∥ b: p.b⟩\n"),
            _ => {
                format!("same(p) : {loose} → {loose} ← p\nmain(p) : {loose} → {fixed} ← same(p)\n")
            }
        };
        let inputs: Vec<_> = (0..24)
            .map(|at| format!("[{}]", draw.value(&tree, [1000, 12, 4][at % 3])))
            .collect();
        let inputs: Vec<_> = inputs.iter().map(|input| ("", input.as_str())).collect();
        let name = format!("generated-{index}");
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
