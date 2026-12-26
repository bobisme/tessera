// structured conflict at tests/int_in_float.rs
// base blob: 7dc85b24e5bb153c91ccb22be5efd46c0af9ad8f
// side epoch blob: bb5c772c30b40e5d44afbe048381468a48b4d23a
// side large-ints blob: 029b70e253c5065442b463a5e8b18c9ce225e608

//! Int arithmetic in F64 and F32 array programs is exact and checked, and is
//! converted once (bn-5v1vl): `run`, stock Rust, Cranelift and LLVM.
#![cfg(all(
    feature = "native-cranelift",
    target_os = "linux",
    target_arch = "x86_64",
    target_env = "gnu"
))]

#[path = "support/packaged.rs"]
mod packaged;

use packaged::{Packaged, Program, call, each, text};
use std::{path::Path, process::Command};

fn vector(ty: &str, body: &str) -> String {
    format!("main(x) : Vec {ty} n → Vec {ty} n ← {body}\n")
}

#[test]
fn constants_are_exact() {
    let ones = "x * (9007199254740993 - 9007199254740992)";
    let helper = "h(y, k) : Vec F64 n × F64 → Vec F64 n ← y * k\n";
    let cases = [
        ("difference", vector("F64", ones), "[1.5, 2]"),
        (
            "single",
            vector("F32", "x * (16777217 - 16777216)"),
            "[1.5, 2]",
        ),
        (
            "square",
            vector("F64", "x * (94906267² - 9007199515875288)"),
            "[1.5, 2]",
        ),
        (
            "named",
            "main(x) : Vec F64 n → Vec F64 n ←\n  k ← 9007199254740993\n  x * (k - 9007199254740992)\n"
                .into(),
            "[1.5, 2]",
        ),
        (
            "argument",
            format!(
                "{helper}{}",
                vector("F64", "h(x, 9007199254740993 - 9007199254740992)")
            ),
            "[1.5, 2]",
        ),
        // As `x * -0` with a scalar x: beside an F64 this is an Int.
        ("zero", vector("F64", "x * -0 + x * (-0 * 1)"), "[0, 0]"),
        ("single-zero", vector("F32", "x * -0"), "[-0, -0]"),
        ("single-zeros", vector("F32", "x * (-0 * 1)"), "[0, 0]"),
        (
            "array-only",
            vector("F64", "abs(x) * (9007199254740993 - 9007199254740992)"),
            "[1.5, 2]",
        ),
        (
            "length",
            vector("F32", "x * (4 * length(x) + 4)"),
            "[18, 24]",
        ),
        (
            "gradient",
            "main(x) : Vec F64 n → Vec F64 n ←\n  loss ← sum(x * (9007199254740993 - 9007199254740992))\n  grad(loss, x)\n".into(),
            "[1, 1]",
        ),
    ];
    let packaged = Packaged::new();
    each(&cases, |(name, source, expected)| {
        let found = packaged.compare(&packaged.program(name, source), &[("", "[[1.5,2]]")]);
        let expected = format!("⟨result: {expected}⟩");
        assert_eq!(text(&found[0].stdout).trim(), expected, "{name}");
    });
}

/// `÷` of two constants rounds only the quotient, as `÷` of other Ints does.
#[test]
fn a_quotient_of_constants_is_rounded_once() {
    let packaged = Packaged::new();
<<<<<<< epoch (current)
    let quotient = "9007199254740993 ÷ 3";
    for (name, body) in [
        ("quotient", format!("x * ({quotient})")),
        ("array-quotient", format!("abs(x) * ({quotient})")),
    ] {
        let program = packaged.program(name, &vector("F64", &body));
        let found = packaged.compare(&program, &[("", "[[1,2]]")]);
        let expected = "⟨result: [3002399751580331, 6004799503160662]⟩";
        assert_eq!(text(&found[0].stdout).trim(), expected, "{name}");
    }
}

/// Every command refuses an Int that an F64 may not hold.
#[test]
fn an_int_that_could_be_rounded_is_refused() {
    let packaged = Packaged::new();
    for (name, body, message) in [
        (
            "literal",
            "x * 9007199254740993",
            "no F64 is exactly 9007199254740993; write toF64(9007199254740993) for the nearest one",
        ),
        ("length", "x * (length(x) * 1000000)", "write toF64(…)"),
        (
            "array-only",
            "abs(x) + 9007199254740993",
            "write toF64(9007199254740993)",
        ),
||||||| base
    let length = "x * (length(x) * 9007199254740993 - 18014398509481985)";
    let large = length.replace(" - 18014398509481985", "");
    let operations = "main(ns, xs, n, x) : Seq Int × Seq F64 × Int × F64 → (Seq F64, Seq F64, Seq F64, Seq F64) ←
  (ns - x, x * ns, xs + n, n ÷ xs)
";
    let pairs =
        "main(a, b, c, xs) : Seq Int × Seq Int × Vec Int _ × Seq F64 → (Seq F64, Seq F64, F64) ←
  (a ÷ b, xs - a, sum(c * 0.5))
";
    let loops = "use std.stats as stats
use std.io (printOrFail as print)
main(all) : Seq (Seq Int) → Seq F64 ←
  _ ← print(\"first\")
  map(xs ↦ stats.stddev(xs) + sum(xs - 0.5), all)
";
    let cases = [
        (
            "length",
            vector("F64", length),
            vec!["[[1.5,2]]".into(), "[[0,1,2]]".into()],
            1,
        ),
        (
            "large",
            vector("F64", &large),
            vec!["[[]]".into(), "[[1.5,2]]".into()],
            1,
        ),
        (
            "overflow",
            vector(
                "F64",
                &large.replace("9007199254740993", "9223372036854775807"),
            ),
            vec!["[[]]".into(), "[[1]]".into(), "[[1,2]]".into()],
            1,
        ),
        (
            "operations",
            operations.into(),
            vec![
                "[[9007199254740992,-9007199254740992],[1.5,2],9007199254740992,0.5]".into(),
                format!("[[1,{BIG},-{BIG}],[1.5,2],{BIG},0.5]"),
                format!("[[],[],{BIG},0.5]"),
                format!("[[{BIG}],[0.0],1,0.5]"),
                format!("[[{BIG}],[1e308],{BIG},1e308]"),
                "[[1],[2],3,0.0]".into(),
            ],
            4,
        ),
        (
            "pairs",
            pairs.into(),
            vec![
                "[[1,2],[4,5],[7],[0.5,1]]".into(),
                format!("[[{BIG},1],[1,-{BIG}],[2,{BIG}],[1,2]]"),
                format!("[[1,{BIG}],[-{BIG},{BIG}],[],[1,2]]"),
                format!("[[{BIG}],[0],[1],[1]]"),
                "[[1,2],[1],[1],[1,2]]".into(),
                "[[9223372036854775807],[-9223372036854775808],[1],[1]]".into(),
            ],
            3,
        ),
=======
    let quotient = "9007199254740993 ÷ 3";
    for (name, body) in [
        ("quotient", format!("x * ({quotient})")),
        ("array-quotient", format!("abs(x) * ({quotient})")),
    ] {
        let program = packaged.program(name, &vector("F64", &body));
        let found = packaged.compare(&program, &[("", "[[1,2]]")]);
        let expected = "⟨result: [3002399751580331, 6004799503160662]⟩";
        assert_eq!(text(&found[0].stdout).trim(), expected, "{name}");
    }
}

/// Every command refuses an Int that an F64 may not hold.
#[test]
fn an_int_that_could_be_rounded_is_refused() {
    let packaged = Packaged::new();
    for (name, body, message) in [
>>>>>>> large-ints (workspace changes)
        (
<<<<<<< epoch (current)
            "array-only-length",
            "abs(x) + length(x) * 1000000",
            "write toF64(…)",
||||||| base
            "loops",
            loops.into(),
            vec![
                "[[[1,2,5],[3]]]".into(),
                format!("[[[1,2],[{BIG},{BIG}],[-{BIG}]]]"),
                "[[[1],[]]]".into(),
            ],
            9,
=======
            "literal",
            "x * 9007199254740993",
            "no F64 is exactly 9007199254740993; write toF64(9007199254740993) for the nearest one",
>>>>>>> large-ints (workspace changes)
        ),
<<<<<<< epoch (current)
    ] {
        let program = packaged.program(name, &vector("F64", body));
        let mut run = Command::new(env!("CARGO_BIN_EXE_tessera"));
        let ran = call(run.arg("run").arg(&program.source).arg("-"), "[[1.5,2]]");
        for output in [ran]
            .into_iter()
            .chain(["rust", "cranelift"].map(|backend| packaged.build(&program, backend).0))
        {
            assert!(!output.status.success(), "{output:?}");
            let error = text(&output.stderr);
            assert!(
                error.contains("line 1: ") && error.contains(message),
                "{name}: {error}"
            );
        }
    }
||||||| base
    ];
    each(&cases, |(name, source, inputs, most)| {
        let effects = *name == "loops";
        let program = Program {
            effects,
            // Stock names no file in a warning, and another line.
            stock: false,
            ..packaged.program(name, source)
        };
        let inputs: Vec<_> = inputs
            .iter()
            .map(|input: &String| ("", input.as_str()))
            .collect();
        let warnings = |output: &Output| text(&output.stderr).matches("may lose precision").count();
        let found: Vec<_> = packaged
            .compare(&program, &inputs)
            .iter()
            .map(warnings)
            .collect();
        assert_eq!(found[0], 0, "{name}: {found:?}");
        assert!(
            found.iter().any(|&count| 0 < count && count <= *most),
            "{name}: {found:?}"
        );
    });
=======
        ("length", "x * (length(x) * 1000000)", "write toF64(…)"),
        ("array-only", "abs(x) + 9007199254740993", "write toF64(9007199254740993)"),
        ("array-only-length", "abs(x) + length(x) * 1000000", "write toF64(…)"),
    ] {
        let program = packaged.program(name, &vector("F64", body));
        let mut run = Command::new(env!("CARGO_BIN_EXE_tessera"));
        let ran = call(run.arg("run").arg(&program.source).arg("-"), "[[1.5,2]]");
        for output in [ran]
            .into_iter()
            .chain(["rust", "cranelift"].map(|backend| packaged.build(&program, backend).0))
        {
            assert!(!output.status.success(), "{output:?}");
            let error = text(&output.stderr);
            assert!(error.contains("line 1: ") && error.contains(message), "{name}: {error}");
        }
    }
>>>>>>> large-ints (workspace changes)
}

/// No evaluator can run these, so every command refuses them.
#[test]
fn a_constant_that_overflows_is_refused() {
    let packaged = Packaged::new();
    let program = packaged.program("always", &vector("F32", "x * (9223372036854775807 + 1)"));
    let mut run = Command::new(Path::new(env!("CARGO_BIN_EXE_tessera")));
    let ran = call(run.arg("run").arg(&program.source).arg("-"), "[[1.5,2]]");
    for output in [ran]
        .into_iter()
        .chain(["rust", "cranelift"].map(|backend| packaged.build(&program, backend).0))
    {
        assert!(!output.status.success(), "{output:?}");
        let message = text(&output.stderr);
        assert!(message.contains("line 1: integer overflow"), "{message}");
    }
}

/// A helper of a program that has text chooses its evaluator on its own.
#[test]
fn a_helper_follows_the_same_rule() {
    let packaged = Packaged::new();
    let program = |name, ty: &str, body: &str| {
        let source = format!(
            "h(x) : Vec {ty} n → Vec {ty} n ← {body}\nmain(x, s) : Vec {ty} n × String → ({ty}, String) ← (sum(h(x)), s)\n"
        );
        packaged.program(name, &source)
    };
    let run = |program: &Program<'_>| {
        let mut run = Command::new(env!("CARGO_BIN_EXE_tessera"));
        run.arg("run").arg(&program.source).arg("-");
        call(&mut run, "[[1.5,2],\"s\"]")
    };
    for (name, ty, body, expected) in [
        (
            "constant",
            "F64",
            "x * (9007199254740993 - 9007199254740992)",
            "(3.5, \"s\")",
        ),
        ("length", "F64", "x * (length(x) - 1)", "(3.5, \"s\")"),
        ("single", "F32", "x * (4 * length(x) + 4)", "(42, \"s\")"),
    ] {
        let found = run(&program(name, ty, body));
        let expected = format!("⟨result: {expected}⟩");
        assert_eq!(text(&found.stdout).trim(), expected, "{name}: {found:?}");
    }
    for (name, ty) in [("overflow", "F64"), ("single-overflow", "F32")] {
        let program = program(name, ty, "x * (9223372036854775807 + 1)");
        let found = run(&program);
        assert!(!found.status.success(), "{name}");
        let message = text(&found.stderr);
        assert!(message.contains("integer overflow"), "{name}: {message}");
        assert!(!packaged.build(&program, "cranelift").0.status.success());
    }
}
