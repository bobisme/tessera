//! Operations on whole arrays, such as `a @ b`, in functions that have more than
//! arrays (bn-1xn3u): the same value and the same failure as in a function of
//! arrays only, in `tessera run` and in native builds.
#![cfg(all(
    feature = "native-images",
    target_os = "linux",
    target_env = "gnu",
    target_arch = "x86_64"
))]

#[path = "support/packaged.rs"]
mod packaged;
#[path = "support/run_and_builds.rs"]
mod run_and_builds;

use packaged::{Packaged, diagnostic, text};
use run_and_builds::Engines;
use serde_json::Value;
use std::{fs, process::Command};

const TESSERA: &str = env!("CARGO_BIN_EXE_tessera");

/// Parameters, result and body, with `#` for the type of the numbers.
const STEPS: &[(&str, &str, &str)] = &[
    ("a: Matrix # m n, b: Matrix # n k", "Matrix # m k", "a @ b"),
    ("a: Matrix # m n", "Matrix # n m", "a → transpose"),
    ("a: Matrix # m n", "Matrix # n m", "transpose(a)"),
    ("a: Matrix # m n", "Matrix # n m", "a → swapAxes 0 1"),
    ("a: Matrix # m n", "Vec # n", "a → sumAxis 0"),
    ("a: Matrix # m n", "Vec # m", "a → sumAxis 1"),
    (
        "a: Matrix # m n, b: Matrix # k n",
        "Matrix # m k",
        "einsum[ij,kj→ik](a, b)",
    ),
    ("a: Matrix # m m", "#", "einsum[ii→](a)"),
    ("a: Matrix # m n", "Matrix # m n", "a → softmax 1"),
    ("a: Matrix # m n", "Matrix # m n", "a → layerNorm 1"),
    ("a: Matrix # m n", "Matrix # m n", "exp(a)"),
    ("a: Matrix # m n", "Matrix # m n", "a → sqrt"),
    ("a: Matrix # m n", "Vec # _", "a → flatten"),
    ("a: Matrix # m n", "Matrix # m n", "a → compact"),
    ("a: Matrix # m n", "Matrix # _ 4", "a → reshape [_, 4]"),
    ("a: Matrix # m n", "Matrix # 4 1", "a → reshape([4, 1])"),
    ("a: Matrix # m n", "Matrix # _ n", "a → sliceAxis 0 1 2"),
    ("a: Matrix # m n", "Matrix # m _", "a → sliceAxis(1, 0, 1)"),
];

/// The last grid makes a sum too large and an `exp`, and has a negative number.
fn grids(ty: &str) -> [[&'static str; 2]; 4] {
    if matches!(ty, "Int" | "I64") {
        [
            ["[[1,2],[3,4]]", "[[5,6],[7,8]]"],
            ["[[1,2],[3,4]]", "[[0,0],[0,0]]"],
            ["[[7]]", "[[-7]]"],
            ["[[9223372036854775807,1],[1,1]]", "[[1,1],[1,1]]"],
        ]
    } else {
        [
            ["[[1.5,2.0],[3.0,4.25]]", "[[0.1,0.2],[0.3,1.0]]"],
            ["[[],[]]", "[[],[]]"],
            ["[[0.5]]", "[[2.0]]"],
            ["[[3e38,1.0],[3e38,-1.0]]", "[[3e38,1.0],[1.0,1.0]]"],
        ]
    }
}

/// A program without effects in `run` and in each native build.
fn engines(packaged: &Packaged, name: &str, source: &str) -> Engines {
    Engines::build(packaged, &packaged.program(name, source))
}

fn run(source: &str, input: &str) -> (Option<i32>, String, Value) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("p.tes");
    fs::write(&file, source).unwrap();
    let mut command = Command::new(TESSERA);
    command.arg("run").arg(&file).args(["-", "--json"]);
    let output = packaged::call(&mut command, input);
    let report = if output.status.success() {
        Value::Null
    } else {
        let place = format!("{}/", dir.path().display());
        serde_json::from_str(&text(&output.stderr).replace(&place, "")).unwrap_or_default()
    };
    (output.status.code(), text(&output.stdout).into(), report)
}

#[test]
fn a_step_says_what_an_array_function_says() {
    let mut failures = 0;
    for (params, result, body) in STEPS {
        for ty in ["Int", "I64", "F64", "F32"] {
            let fill = |text: &str| text.replace('#', ty);
            let (params, result) = (fill(params), fill(result));
            let array = format!("main({params}) → {result} ← {body}\n");
            let scalar = format!("main({params}, t: String) → {result} ← {body}\n");
            for [a, b] in grids(ty) {
                let two = if params.contains("b:") {
                    format!("{a},{b}")
                } else {
                    a.into()
                };
                let mut expected = run(&array, &format!("[{two}]"));
                let mut step = run(&scalar, &format!("[{two},\"x\"]"));
                let shown = format!("{scalar}{two}\n{expected:?}\n{step:?}");
                if step.2["message"]
                    .as_str()
                    .is_some_and(|text| text.contains("infer Nat"))
                    || step.2.is_null() && step.0 != Some(0)
                {
                    // An empty grid, or an operation that has no whole numbers:
                    // both are refused before they run.
                    assert_eq!(expected.0, Some(1), "{shown}");
                    continue;
                }
                // Refused before it runs, for its types or its input.
                let early = step.2["operation"] == "input" || step.2["declaration"].is_null();
                if let Some(report) = step.2.as_object_mut().filter(|_| !early) {
                    // The step says where the operation is, not the whole body.
                    let at = report.remove("declaration").expect("a place");
                    let (start, end) = (at["start"].as_u64(), at["end"].as_u64());
                    let at = start.unwrap() as usize..end.unwrap() as usize;
                    assert!(
                        body.contains(&scalar[at.clone()]) && at.len() < 10,
                        "{shown}"
                    );
                    let report = expected.2.as_object_mut().expect("a report");
                    report.remove("declaration");
                    failures += 1;
                }
                // An array function prints every empty grid as `[]` (bn-1xn3u, slice 6).
                step.1 = step.1.replace("[[], []]", "[]").replace("[[]]", "[]");
                assert_eq!(step, expected, "{shown}");
            }
        }
    }
    assert!(failures > 12, "{failures}");
}

/// Every step beside texts, records and options, in one program.
const ALL: &str = r#"layer(l: ⟨w: Matrix F64 _ _ ∥ name: String⟩, x: Matrix F64 _ _) → ⟨out: Matrix F64 _ _ ∥ name: String⟩ ←
  ⟨out: x @ l.w → softmax(1) ∥ name: f"{l.name}!"⟩
powers(xs: Seq Int, m: Matrix Int _ _, n: Matrix Int _ _) → Matrix Int _ _ ← match xs
  [] → n
  [x, ..rest] → m @ powers(rest, m, n)
hot(xs: Seq Int, m: Matrix F64 _ _) → Matrix F64 _ _ ← match xs
  [] → m
  [x, ..rest] → exp(hot(rest, m))
main(which: Int, a: Matrix Int _ _, b: Matrix Int _ _, f: Matrix F64 _ _, g: Matrix F64 _ _, xs: Seq Int) → String ← match which
  0 → f"{a @ b} {transpose(a) @ a} {length(transpose(b))}"
  1 → f"{a → sumAxis(0)} {(b → sumAxis(1)) → sumAxis(0)} {einsum[ij,j→i](a, b → sumAxis(0))}"
  2 → f"{einsum[ij,ij→](a, b)} {einsum[ii→](a)} {a → swapAxes(0, 1)}"
  3 → f"{Some(f @ g)} {layer(⟨w: g ∥ name: "w"⟩, f)}"
  4 → f"{exp(f)} {f → layerNorm(1)} {sqrt(g)} {g → softmax(0)}"
  5 → f"{fold((s, x) ↦ s @ a, a, xs)}"
  6 → f"{map(x ↦ (a → sumAxis(1)) × x, xs)} {map(x ↦ transpose(a), xs)}"
  7 → f"{powers(xs, a, b)}"
  8 → f"{hot(xs, f)}"
  9 → f"{a → flatten} {transpose(b) → reshape([_, 2])} {g → sliceAxis(0, 0, 1)} {(f → compact) → sliceAxis(1, 0, 1)}"
  10 → f"{a → reshape([2, 2])} {b → reshape([_, 3])}"
  11 → f"{b → sliceAxis(1, 1, 3)}"
  12 → f"{a → reshape([2, 2, _]) → swapAxes(0, 1) → flatten} {f → reshape([1, _])}"
  _ → ""
"#;

#[test]
fn native_builds_agree_with_run() {
    let packaged = Packaged::new();
    let engines = engines(&packaged, "all", ALL);
    let square = [
        "[[1,2],[3,4]]",
        "[[5,6],[7,8]]",
        "[[0.5,1.0],[1.5,-2.0]]",
        "[[4.0,9.0],[2.0,0.25]]",
        "[1,2]",
    ];
    let uneven = [
        "[[1,2],[3,4]]",
        "[[5,6,7],[7,8,9],[1,1,1]]",
        "[[0.5,900.0]]",
        "[[4.0],[-9.0],[1.0]]",
        "[1,2,3]",
    ];
    let flat = ["[[],[]]", "[[]]", "[[],[]]", "[[]]", "[]"];
    let one = ["[[3]]", "[[-3]]", "[[1.0]]", "[[2.0]]", "[0,0,0,0]"];
    let mut stopped = 0;
    for which in 0..13 {
        for inputs in [square, uneven, flat, one] {
            let input = format!("[{which},{}]", inputs.join(","));
            for args in [&["-"][..], &["-", "--json"]] {
                let output = engines.compare(args, input.as_bytes());
                stopped += usize::from(!output.status.success());
            }
        }
    }
    assert!((24..72).contains(&stopped), "{stopped}");
}

#[test]
fn steps_run_in_tasks_and_below_contracts() {
    let source = r#"use std.io (printOrFail)
use std.task
work(m, unit) ←
  a ← task.spawn(unit ↦ m @ m, [])
  b ← task.spawn(unit ↦ exp(m), [])
  (task.join(a), task.join(b))
most(k: Int) → Int
  spec
    requires k > 0
  ← sum([[k, 1], [2, k]] @ [[k, 0], [0, 1]])
main(m: Matrix F64 2 2, k: Int) → Int ←
  _ ← printOrFail(f"{task.scope(work(m))}")
  _ ← printOrFail(f"{most(k)}")
  length(m @ m)
"#;
    let packaged = Packaged::new();
    let engines = Engines::new(&packaged, "tasks", source);
    for input in [
        "[[[1.0,2.0],[3.0,4.0]],1]",
        "[[[1.0,2.0],[3.0,900.0]],1]",
        "[[[1.0,2.0],[3.0,4.0]],0]",
    ] {
        for args in [&["-", "--stdout"][..], &["-", "--stdout", "--json"]] {
            engines.compare(args, input.as_bytes());
        }
    }
}

#[test]
fn lengths_go_through_a_step() {
    // The signature says how long the results are, and `dot` needs equal lengths.
    let source = "dot(p: Vec Int k, q: Vec Int k) → Int ← sum(p × q)
main(a: Matrix Int m n, b: Matrix Int n k, t: String) → (Matrix Int m k, Vec Int n, Int) ← (a @ b, b → sumAxis(1), dot(a → sumAxis(0), transpose(a) → sumAxis(1)))\n";
    let packaged = Packaged::new();
    let engines = engines(&packaged, "lengths", source);
    let output = engines.compare(&["-"], br#"[[[1,2,3]],[[1],[2],[3]],"x"]"#);
    assert_eq!(text(&output.stdout), "⟨result: ([[14]], [1, 2, 3], 14)⟩\n");
    let wrong = "main(a: Matrix Int 2 3, t: String) → Matrix Int 2 3 ← transpose(a)\n";
    let said = run(wrong, "[[[1,2,3],[1,2,3]],\"x\"]").2["message"].to_string();
    assert!(said.contains("Matrix Int 3 2"), "{said}");
}

/// Numbers and known lengths go through the operations that only move cells.
#[test]
fn moved_cells_keep_known_lengths() {
    let source = "dot(p: Vec Int k, q: Vec Int k) → Int ← sum(p × q)
main(a: Matrix Int 2 3, t: String) → (Int, Matrix Int 3 2, Vec Int 6, Matrix Int 2 2) ← (dot(a → flatten, a → transpose → flatten), a → reshape([3, _]), a → flatten, (a → sliceAxis(1, 0, 2)) @ (a → sliceAxis(1, 1, 3) → transpose))\n";
    let packaged = Packaged::new();
    let engines = engines(&packaged, "moved", source);
    let output = engines.compare(&["-"], br#"[[[1,2,3],[4,5,6]],"x"]"#);
    assert_eq!(
        text(&output.stdout),
        "⟨result: (86, [[1, 2], [3, 4], [5, 6]], [1, 2, 3, 4, 5, 6], [[8, 17], [23, 50]])⟩\n"
    );
}

/// In a function of arrays too, `x → sumAxis(0)` is `x → sumAxis 0`.
#[test]
fn stages_take_brackets() {
    let stages = [
        ("sumAxis 0", "sumAxis(0)"),
        ("softmax 1", "softmax(1)"),
        ("layerNorm 1", "layerNorm(1)"),
        ("swapAxes 0 1", "swapAxes(0, 1)"),
        ("sliceAxis 0 1 2", "sliceAxis(0, 1, 2)"),
        ("reshape [_, 1]", "reshape([_, 1])"),
        ("windowSum 2", "windowSum(2)"),
        ("lagDiff 1", "lagDiff(1)"),
        ("rowSum 2", "rowSum(2)"),
    ];
    for (without, with) in stages {
        // Only programs of one vector have these.
        let vector = ["windowSum", "lagDiff", "rowSum"]
            .iter()
            .any(|name| without.starts_with(name));
        let real = without.starts_with("softmax") || without.starts_with("layerNorm");
        let ty = if real { "F64" } else { "Int" };
        let shape = if vector || without.starts_with("sumAxis") {
            format!("Vec {ty} _")
        } else {
            format!("Matrix {ty} _ _")
        };
        let forms = if vector {
            vec![("Vec Int n", "[[1,2,5]]")]
        } else {
            vec![
                ("Matrix # m n", "[[[1,2],[3,5]]]"),
                ("Matrix # m n, t: String", "[[[1,2],[3,5]],\"\"]"),
            ]
        };
        for (params, input) in forms {
            let params = params.replace('#', ty);
            let [old, new] = [without, with].map(|stage| {
                run(
                    &format!("main(a: {params}) → {shape} ← a → {stage}\n"),
                    input,
                )
            });
            assert_eq!(old.0, Some(0), "{without} {params}: {old:?}");
            assert_eq!(old, new, "{with} {params}");
        }
    }
    let (_, _, report) = run(
        "main(a: Matrix Int m n) → Vec Int n ← a → sumAxis(0, 1)\n",
        "[[[1]]]",
    );
    assert!(
        report["message"].as_str().unwrap().contains("expected )"),
        "{report}"
    );
}

#[test]
fn a_refusal_names_the_operation() {
    let cases = [
        (
            "a: Matrix Int 1 2",
            "a @ a",
            r#"matmul requires equal batch and inner dimensions: ["1", "2"] @ ["1", "2"]"#,
        ),
        (
            "a: Matrix Int _ _, v: Vec Int _",
            "a @ v",
            "for a matrix and a vector, write einsum[ij,j→i](a, b)",
        ),
        (
            "a: Matrix Int _ _, b: Matrix F64 _ _",
            "a @ b",
            "matmul needs arrays that share a numeric type and precision, got Matrix Int _ _ and Matrix F64 _ _",
        ),
        (
            "a: Seq (Seq Int)",
            "transpose(a)",
            "transpose cannot take a Seq, got Seq (Seq Int); use stack to convert the Seq",
        ),
        (
            "a: Matrix Bool _ _",
            "transpose(a)",
            "transpose needs an array of numbers, got Matrix Bool _ _",
        ),
        (
            "a: Matrix U8 _ _",
            "transpose(a)",
            "this array operation does not take U8 yet",
        ),
        (
            "a: Matrix Int _ _",
            "a → sumAxis 2",
            "axis 2 outside rank 2",
        ),
        (
            "a: Matrix Int _ _",
            "exp(a)",
            "operation requires F64 arrays",
        ),
        ("a: Matrix F32 _ _", "exp(a)", "this operation requires F64"),
        ("a: F64", "exp(a)", "call `math.exp`"),
        (
            "a: Matrix Int m n",
            "a → reshape [n, m]",
            "reshape takes numbers and _ here, not the length 'n'",
        ),
        (
            "a: Matrix Int 2 3",
            "a → reshape [4, _]",
            "reshape requires exact divisibility",
        ),
        (
            "a: Matrix Int 2 3",
            "a → reshape [5]",
            "reshape changes element count 6 to 5",
        ),
        (
            "a: Matrix Int 2 3",
            "a → sliceAxis 0 1 3",
            "slice range outside axis extent",
        ),
        (
            "a: Matrix Int _ _",
            "a → sliceAxis 0 2 1",
            "slice range outside axis extent",
        ),
        (
            "a: Seq (Seq Int)",
            "a → flatten",
            "flatten cannot take a Seq, got Seq (Seq Int); use stack",
        ),
        (
            "a: Matrix Int _ _",
            "einsum[ijk→k](a)",
            "einsum labels ijk do not match rank 2",
        ),
    ];
    for (params, body, expected) in cases {
        let source = format!("main({params}, t: String) → String ← f\"{{{body}}}\"\n");
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("p.tes");
        fs::write(&file, &source).unwrap();
        let mut check = Command::new(TESSERA);
        let output = packaged::call(check.args(["check", "--no-lean"]).arg(&file), "");
        let said = [text(&output.stdout), text(&output.stderr)].concat();
        assert!(
            !output.status.success() && said.contains(expected),
            "{source}{said}"
        );
        assert!(said.contains("line 1"), "{source}{said}");
    }
}

/// `run` and native builds share these words, so comparing the two misses a loss.
#[test]
fn lengths_that_differ_when_it_runs_name_the_rule() {
    let packaged = Packaged::new();
    let cases = [
        (
            "a @ b",
            "matmul",
            "matmul requires equal batch and inner dimensions: argument 2 axis 0 expects inner=2, got 3",
        ),
        (
            "einsum[ij,jk→ik](a, b)",
            "einsum",
            "einsum dimension mismatch: argument 2 axis 0 expects j=2, got 3",
        ),
    ];
    for (body, operation, expected) in cases {
        let source = format!(
            "main(a: Matrix Int _ _, b: Matrix Int _ _, t: String) → String ← f\"{{{body}}}\"\n"
        );
        let engines = engines(&packaged, operation, &source);
        let input = r#"[[[1,2]],[[1],[2],[3]],"x"]"#;
        let output = engines.compare(&["-", "--json"], input.as_bytes());
        let report: Value = serde_json::from_str(text(&output.stderr)).unwrap();
        assert_eq!(report["operation"], operation, "{report}");
        assert_eq!(report["class"], "precondition", "{report}");
        let message = report["message"].as_str().unwrap();
        assert!(
            message.ends_with(&format!("line 1: {expected}")),
            "{message}"
        );
    }
}

/// The check that a recursion ends reads these stages too (bn-7ivyi).
#[test]
fn stages_with_several_numbers_work_in_a_recursion() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("p.tes");
    for (stage, expected) in [
        ("swapAxes 0 1", "[[1, 3], [2, 4]]"),
        ("swapAxes(0, 1)", "[[1, 3], [2, 4]]"),
        ("sliceAxis 0 0 1", "[[1, 2]]"),
        ("sliceAxis(0, 0, 1)", "[[1, 2]]"),
    ] {
        let source = format!(
            "f(xs: Seq Int, m: Matrix Int _ _) → Matrix Int _ _ ← match xs\n  [] → m\n  \
             [x, ..rest] → (f(rest, m) → {stage}) → compact\n\
             main(m: Matrix Int 2 2) → (Matrix Int _ _, String) ← (f([1, 2, 3], m), \"s\")\n"
        );
        fs::write(&file, source).unwrap();
        fs::write(dir.path().join("in.json"), "[[[1,2],[3,4]]]").unwrap();
        let output = Command::new(TESSERA)
            .current_dir(dir.path())
            .args(["run", "p.tes", "in.json"])
            .output()
            .unwrap();
        assert_eq!(
            text(&output.stdout).trim(),
            format!("⟨result: ({expected}, \"s\")⟩"),
            "{stage}: {}",
            text(&output.stderr)
        );
    }
}

/// Brackets around a result, and spaces inside of those around lengths (bn-e95fh).
#[test]
fn odd_spellings_of_array_types_are_read() {
    for (ty, result, body, expected) in [
        (
            "Array Int [n]",
            "(Vec Int _)",
            "map(z ↦ z + z, x)",
            "[2, 4]",
        ),
        ("Array Int [ n ]", "Seq Int", "map(z ↦ z + z, x)", "[2, 4]"),
        ("Vec Int n", "((Vec Int n))", "x + x", "[2, 4]"),
        ("Vec Int n", "(Vec Int n, (Int))", "(x, 1)", "([1, 2], 1)"),
    ] {
        let source = format!("main(x: {ty}) → {result} ← {body}\n");
        let (status, output, report) = run(&source, "[[1,2]]");
        assert_eq!(status, Some(0), "{source}{report}");
        assert_eq!(output, format!("⟨result: {expected}⟩\n"), "{source}");
    }
}

#[test]
fn names_of_the_author_win() {
    let source = r#"transpose(xs: Seq (Seq Int)) → Seq Int ← xs[0]
exp(x: Int) → Int ← x + 1
main(a: Matrix Int _ _, t: String) → String ←
  einsum ← [7, 8]
  f"{transpose(a)} {a → transpose} {map(exp, [1])} {einsum[1]}"
"#;
    let (status, output, _) = run(source, r#"[[[1,2],[3,4]],"x"]"#);
    assert_eq!(
        (status, &*output),
        (Some(0), "⟨result: \"[1, 2] [1, 2] [2] 8\"⟩\n")
    );
}

/// Steps that do the same share one function, wherever they are.
#[test]
fn equal_steps_share_their_code() {
    let dir = tempfile::tempdir().unwrap();
    let functions = |body: &str| {
        let file = dir.path().join("p.tes");
        let source = format!(
            "main(a: Matrix Int _ _, x: Matrix F64 _ _, t: String) → String ← f\"{body}\"\n"
        );
        fs::write(&file, source).unwrap();
        let dump = dir.path().join("ssa");
        let mut build = Command::new(TESSERA);
        build
            .arg("build")
            .arg(&file)
            .arg("-o")
            .arg(dir.path().join("out"));
        let output = packaged::call(build.arg("--dump-ssa").arg(&dump), "");
        assert!(output.status.success(), "{}", text(&output.stderr));
        fs::remove_file(dir.path().join("out")).unwrap();
        let text = fs::read_to_string(&dump).unwrap();
        fs::remove_file(&dump).unwrap();
        text.lines()
            .filter(|line| {
                line.starts_with("site") && line.contains("message=\"matmul requires equal")
            })
            .count()
    };
    let one = functions("{a @ a}");
    assert!(one > 0);
    assert_eq!(
        functions("{a @ a} {(a + a) @ a} {map(k ↦ a @ a, [1, 2])}"),
        one
    );
    assert_eq!(functions("{a @ a} {x @ x}"), 2 * one);
}

#[test]
fn a_helper_with_named_lengths_gets_a_map() {
    // bn-or5ij: the vector graph could not read the signature of `dot`.
    let source = "dot(p: Vec Int k, q: Vec Int k) → Bool ← sum(p × q) > 3
main(xs: Vec Int _) → Bool ← dot(sort(xs), map(x ↦ x + 1, xs))\n";
    let (status, output, _) = run(source, "[[1,2,3]]");
    assert_eq!((status, &*output), (Some(0), "⟨result: true⟩\n"));
}

#[test]
fn a_build_with_rust_refuses_by_name() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("p.tes");
    fs::write(
        &file,
        "main(a: Matrix Int 2 2, t: String) → String ← f\"{a @ a}\"\n",
    )
    .unwrap();
    let mut build = Command::new(TESSERA);
    build
        .args(["build", "--backend", "rust", "--json"])
        .arg(&file)
        .arg("-o")
        .arg(dir.path().join("out"));
    let output = packaged::call(&mut build, "");
    assert!(!output.status.success());
    let said = diagnostic(&output)["message"].to_string();
    assert!(said.contains("'matmul'"), "{said}");
}
