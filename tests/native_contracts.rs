//! `quotientResult`, and `requires` and `ensures` in programs without effects,
//! in packaged Cranelift and LLVM builds. Every input is compared with the
//! interpreter and stock Rust, and each case names the outcome that it needs.
#![cfg(all(
    feature = "native-cranelift",
    target_os = "linux",
    target_arch = "x86_64",
    target_env = "gnu"
))]

#[path = "support/packaged.rs"]
mod packaged;

use packaged::{Packaged, call, diagnostic, each, limited, text};

/// An input and the class, operation and source line of the failure it needs,
/// or nothing if the run succeeds.
type Input = (&'static str, Option<(&'static str, &'static str, u64)>);
type Case = (&'static str, &'static str, &'static [Input]);

const MIN_BY_MINUS_ONE: &str = "-9223372036854775808 -1";

fn check(cases: &[Case], effects: bool, stock: bool) {
    let packaged = Packaged::new();
    each(cases, |(name, source, inputs)| {
        let mut program = packaged.program(name, source);
        (program.effects, program.stock) = (effects, stock);
        let runs: Vec<_> = inputs.iter().map(|(input, _)| ("", *input)).collect();
        let outcomes = packaged.compare(&program, &runs);
        for ((input, expected), run) in inputs.iter().zip(outcomes) {
            let Some((class, operation, line)) = expected else {
                assert!(run.status.success(), "{name} {input}: {run:?}");
                continue;
            };
            assert_eq!(run.status.code(), Some(1), "{name} {input}: {run:?}");
            let failure = diagnostic(&run);
            assert_eq!(
                (&failure["class"], &failure["operation"]),
                (&(*class).into(), &(*operation).into()),
                "{name} {input}: {failure}"
            );
            assert_eq!(
                failure["declaration"]["line"], *line,
                "{name} {input}: {failure}"
            );
        }
    });
}

const QUOTIENTS: &[Case] = &[
    (
        "entry",
        "main(x, y) : Int × Int → Result Int String ← quotientResult(x, y)\n",
        &[
            ("-7 2", None),
            ("0 5", None),
            ("-9223372036854775808 1", None),
            ("7 0", Some(("returned_error", "result", 1))),
            ("0 0", Some(("returned_error", "result", 1))),
            // Its value needs more than 64 bits, which only `run` has.
            (MIN_BY_MINUS_ONE, None),
        ],
    ),
    (
        // The result is matched, compared, stored, converted and returned early.
        "values",
        r#"add(x, y) : Int × Int → Result Int String ←
  v ← quotientResult(x, y)?
  Ok(v + 1)
say(x, y) : Int × Int → String ← match quotientResult(x, y)
  Ok(v) → f"ok {v}"
  Err(why) → f"{why}, {length(why)}"
main(x, y) : Int × Int → ⟨add: Result Int String ∥ say: String ∥ same: Bool ∥ zero: Bool ∥ stored: Option (Result Int String) ∥ size: Result Int Int ∥ or: Int⟩ ←
  ⟨add: add(x, y) ∥ say: say(x, y) ∥ same: quotientResult(x, y) = quotientResult(y, x) ∥ zero: quotientResult(x, y) = Err("DivisionByZero") ∥ stored: Some(quotientResult(y, x)) ∥ size: mapErr(why ↦ length(why), quotientResult(x, y)) ∥ or: getOr(quotientResult(x, y), 99)⟩
"#,
        &[
            ("7 2", None),
            ("7 0", None),
            ("0 7", None),
            ("0 0", None),
            (MIN_BY_MINUS_ONE, None),
        ],
    ),
    (
        // Error texts join owned lists and table keys, and a clause divides.
        "collections",
        r#"use std.seq as seq
note(s, y, x) : Seq String × Int × Int → Seq String ← match quotientResult(y, x)
  Ok(v) → s
  Err(why) → seq.append(s, [why])
count(m, y, x) : Map String Int × Int × Int → Map String Int ← match quotientResult(y, x)
  Ok(v) → mapInsert(f"{v}", x, m)
  Err(why) → mapInsert(why, x, m)
main(xs, y) : Seq Int × Int → (Seq (Result Int String), Seq String, Seq ((String, Int)))
  spec
    requires isOk(quotientResult(12, y))
  ← (map(x ↦ quotientResult(y, x), xs), fold((s, x) ↦ note(s, y, x), ["a text longer than any inline text"], xs), mapEntries(fold((m, x) ↦ count(m, y, x), mapFromEntries([("first", 1)]), xs)))
"#,
        &[
            ("[[5,0,-1,0],12]", None),
            ("[[-1,0,3],-9223372036854775808]", None),
            ("[[],1]", None),
            ("[[1],0]", Some(("precondition", "requires", 10))),
        ],
    ),
];

#[test]
fn a_quotient_that_has_no_value_gives_the_reason() {
    check(QUOTIENTS, false, true);
}

const CLAUSES: &[Case] = &[
    (
        // Clauses call contracted helpers. A failure inside lists each clause.
        "nested",
        r#"pos(n) : Int → Bool
  spec
    requires n ≠ 3
    requires quotient(6, n - 30) ≠ 9
    ensures result ∨ n < 0
  ← quotient(8, n - 4) > 0 ∨ n > 4
f(n) : Int → Int
  spec
    requires pos(n)
    ensures pos(result)
  ← n + 2
main(n) : Int → Int ← f(n)
"#,
        &[
            ("7", None),
            ("3", Some(("predicate_evaluation", "requires", 3))),
            ("30", Some(("predicate_evaluation", "quotient", 4))),
            ("4", Some(("predicate_evaluation", "quotient", 6))),
            ("2", Some(("predicate_evaluation", "ensures", 5))),
            ("-3", Some(("precondition", "requires", 9))),
        ],
    ),
    (
        // Branches, a captured closure and an early return each reach a clause.
        "paths",
        r#"f(n) : Int → Result Int String
  spec
    requires n ≠ 1
    ensures isOk(result) ∨ n < 0
  ←
    v ← quotientResult(12, n - 2)?
    if n < 0 then Err("negative, and longer than an inline text") else Ok(v)
main(n) : Int → Result Int String
  spec
    ensures result ≠ Ok(15)
  ←
    g ← x ↦ f(x + n)
    a ← if n > 8 ∧ n ≠ 9 then Ok(0) else g(0)
    b ← g(3)
    Ok(a? + b?)
"#,
        &[
            ("4", None),
            ("10", None),
            ("-4", Some(("returned_error", "result", 8))),
            ("1", Some(("precondition", "requires", 3))),
            ("2", Some(("postcondition", "ensures", 4))),
            ("3", Some(("postcondition", "ensures", 10))),
        ],
    ),
    (
        // Clauses run for each item, over values that the loop owns.
        "loops",
        r#"use std.seq as seq
push(xs, x) : Seq String × Int → Seq String
  spec
    requires length(xs) < 5
    ensures length(result) = length(xs) + 1
    ensures x ≠ 8
  ← seq.append(xs, [f"item {x} is longer than an inline text"])
put(m, x) : Map Int Int × Int → Map Int Int
  spec
    requires x ≥ 0
    ensures length(mapEntries(result)) ≥ length(mapEntries(m))
  ← mapInsert(x, x * 2, m)
half(x) : Int → Int
  spec
    ensures quotient(6, x - 7) ≠ 9
  ← quotient(x, 2)
main(xs) : Seq Int → (Seq String, Seq ((Int, Int)), Seq Int) ←
  (fold((s, x) ↦ push(s, x), ["the first one, which is also long"], xs), mapEntries(fold((m, x) ↦ put(m, x), mapFromEntries([(1, 1)]), xs)), map(half, xs))
"#,
        &[
            ("[[5,6,5]]", None),
            ("[[]]", None),
            ("[[1,2,3,4,5]]", Some(("precondition", "requires", 4))),
            ("[[1,8,8]]", Some(("postcondition", "ensures", 6))),
            ("[[1,-1]]", Some(("precondition", "requires", 10))),
            ("[[1,7]]", Some(("predicate_evaluation", "quotient", 15))),
        ],
    ),
    (
        // A clause may build and drop lists of its own.
        "owned",
        r#"use std.seq as seq
total(xs) : Seq Int → Int ← fold((s, x) ↦ s + x, 0, xs)
f(xs) : Seq Int → Seq Int
  spec
    requires length(seq.append(xs, [1, 2])) < 6
    ensures seq.append(xs, [4]) ≠ result
    ensures total(result) = total(xs) + 5
  ← seq.append(xs, [if length(xs) = 2 then 4 else if length(xs) = 1 then 6 else 5])
main(xs) : Seq Int → Seq Int ← f(xs)
"#,
        &[
            ("[[1,2,3]]", None),
            ("[[1,2,3,4]]", Some(("precondition", "requires", 5))),
            ("[[1,2]]", Some(("postcondition", "ensures", 6))),
            ("[[1]]", Some(("postcondition", "ensures", 7))),
        ],
    ),
];

#[test]
fn clauses_fail_like_the_interpreter() {
    check(CLAUSES, false, true);
}

macro_rules! extents {
    ($head:literal, $tail:literal) => {
        concat!(
            $head,
            "\n  spec\n    requires xs[0] ≠ 0\n    ensures xs[0] ≠ 5\n    ensures quotient(6, xs[0] - 6) ≠ 9\n  ← if quotient(4, xs[0] - 4) = 99 then Err(\"none\") else Ok(xs)\n",
            $tail
        )
    };
}

const SHAPE: &str = "type ascription";

/// Every input breaks several rules, and the first in order is reported: the
/// parameter's length, `requires`, the body, the result's length, `ensures`.
const EXTENTS: &[Case] = &[
    (
        "parameter",
        extents!(
            "f(xs) : Vec Int 2 → Result (Vec Int 2) String",
            "main(xs) : Vec Int _ → Result (Vec Int 2) String ← f(xs)\n"
        ),
        &[
            ("[[1,2]]", None),
            ("[[0,2,3]]", Some(("precondition", SHAPE, 7))),
            ("[[0,2]]", Some(("precondition", "requires", 3))),
        ],
    ),
    (
        "helper",
        extents!(
            "f(xs) : Vec Int _ → Result (Vec Int 2) String",
            "main(xs) : Vec Int _ → Result (Vec Int 2) String ← f(xs)\n"
        ),
        &[
            ("[[1,2]]", None),
            ("[[0,2,3]]", Some(("precondition", "requires", 3))),
            ("[[4,2,3]]", Some(("arithmetic", "quotient", 6))),
            ("[[5,1,2]]", Some(("precondition", SHAPE, 7))),
            ("[[6,1,2]]", Some(("precondition", SHAPE, 7))),
            ("[[5,1]]", Some(("postcondition", "ensures", 4))),
            ("[[6,1]]", Some(("predicate_evaluation", "quotient", 5))),
        ],
    ),
    (
        "main",
        extents!("main(xs) : Vec Int _ → Result (Vec Int 2) String", ""),
        &[
            ("[[1,2]]", None),
            ("[[0,2,3]]", Some(("precondition", "requires", 3))),
            ("[[4,2,3]]", Some(("arithmetic", "quotient", 6))),
            ("[[5,1,2]]", Some(("precondition", SHAPE, 6))),
            ("[[5,1]]", Some(("postcondition", "ensures", 4))),
        ],
    ),
];

#[test]
fn a_declared_length_is_compared_between_the_clauses() {
    check(EXTENTS, false, true);
}

const TASKS: &str = r#"use std.task as task
g(n) : Int → Int
  spec
    requires n ≥ 0
    ensures quotient(6, result - 8) ≠ 9
    ensures result ≠ 9
  ← quotient(20, n - 3) + n
work(a, unit) ←
  _ ← task.yield()
  fold((s, x) ↦ s + g(x), 0, [a, 13])
run(a, b, unit) ←
  x ← task.spawn(work(a), [])
  y ← task.spawn(unit ↦ quotientResult(b, a), [])
  _ ← task.yield()
  ⟨x: task.join(x) ∥ y: task.join(y)⟩
main(a, b) : Int × Int → ⟨x: Option Int ∥ y: Option (Result Int String)⟩ ← task.scope(run(a, b))
"#;

const GROUP: &str = r#"use std.task as task
f(n) : Int → Int
  spec
    requires n > 0
    ensures result > 2
  ← n + 1
main(xs) : Seq Int → Seq Int ← task.mapConcurrent(2, f, xs, [])
"#;

#[test]
fn clauses_and_quotients_run_inside_tasks() {
    let inputs: &[Input] = &[
        ("5 7", None),
        ("0 7", None),
        ("-1 7", Some(("precondition", "requires", 4))),
        ("3 7", Some(("arithmetic", "quotient", 7))),
    ];
    let grouped: &[Input] = &[
        ("[[4,5]]", None),
        ("[[4,0,5]]", Some(("precondition", "requires", 4))),
        ("[[4,5,1]]", Some(("postcondition", "ensures", 5))),
    ];
    let programs = [("tasks", TASKS, inputs), ("group", GROUP, grouped)];
    check(&programs, true, false);
}

const PLAIN: &str = "f(n) : Int → Int\n  spec\n    requires n > 0\n    ensures result > 2\n  ← n + 1\nmain(n) : Int → Int ← f(n)\n";

/// Profiles that hold no contract keep refusing one, and a limit that the
/// launcher cannot meter stays refused.
#[test]
fn other_profiles_and_limits_refuse_contracts() {
    let packaged = Packaged::new();
    let mut plain = packaged.program("plain", PLAIN);
    plain.flags = &["--native-snapshots"];
    let refusal = ("entry", "native snapshots require primitive scalar slots");
    packaged.refuses(&plain, ("", "4"), refusal);

    plain.flags = &["--native-fusion"];
    for backend in packaged::distribution::llvm_helper::backends() {
        let (built, binary) = packaged.build(&plain, backend);
        assert!(built.status.success(), "{backend}: {built:?}");
        let run = |input: &str, flag: &str| call(limited(&binary).args(["--json", flag]), input);
        assert_eq!(text(&run("4", "--max-memory=100").stdout), "⟨result: 5⟩\n");
        let refused = run("4", "--max-memory=1");
        assert_eq!(diagnostic(&refused)["class"], "resource_limit");
        let failed = run("0", "--max-memory=100");
        assert_eq!(diagnostic(&failed)["class"], "precondition");
        for flag in ["--max-work=100", "--require-termination"] {
            let refused = diagnostic(&run("4", flag));
            assert_eq!(refused["class"], "unsupported_target", "{refused}");
        }
    }
}
