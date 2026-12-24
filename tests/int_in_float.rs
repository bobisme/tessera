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

/// Arrays would build these and give a wrong result.
#[test]
fn native_refuses_what_it_would_get_wrong() {
    let packaged = Packaged::new();
    let length = "x * (length(x) * 9007199254740993 - 18014398509481985)";
    let program = |name, body: &str| Program {
        stock: false,
        ..packaged.program(name, &vector("F64", body))
    };
    let why = "converts an Int to F64 only if it is one number that is known to be at most 2^53 in size; write `toF64(x)` on the right";
    let input = ("", "[[1.5,2]]");
    packaged.refuses(&program("length", length), input, ("multiply", why));
    // What the message asks for, and an overflow, on both backends.
    let converted = length.replace("(length(x) *", "toF64(length(x) *");
    let found = packaged.compare(&program("converted", &converted), &[input]);
    assert_eq!(text(&found[0].stdout).trim(), "⟨result: [1.5, 2]⟩");
    let overflow = "x * toF64(9223372036854775807 + 1)";
    let found = packaged.compare(&program("overflow", overflow), &[input]);
    assert!(text(&found[0].stderr).contains("integer overflow"));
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
    let length = "(length(x) * 9007199254740993 - 18014398509481985)";
    for (name, ty, body, expected) in [
        (
            "constant",
            "F64",
            "x * (9007199254740993 - 9007199254740992)",
            "(3.5, \"s\")",
        ),
        ("length", "F64", &format!("x * {length}"), "(3.5, \"s\")"),
        ("single", "F32", "x * (4 * length(x) + 4)", "(42, \"s\")"),
        // Only arrays have `abs`, so this is still wrong (bn-2ngs9).
        (
            "array-only",
            "F64",
            &format!("abs(x) * {length}"),
            "(0, \"s\")",
        ),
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
