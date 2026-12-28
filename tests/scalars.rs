#[path = "support/builds.rs"]
mod builds;

use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use tessera::language::Language;

use tessera::{
    FailureClass,
    composite::{FoldBudget, Program},
};

include!("support/typed.rs");

fn run(command: &mut Command, input: &str) -> Output {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

fn tessera() -> Command {
    Command::new(env!("CARGO_BIN_EXE_tessera"))
}

fn text(bytes: &[u8]) -> &str {
    std::str::from_utf8(bytes).unwrap().trim()
}

fn build(backend: &str, dir: &Path, source: &str) -> (std::path::PathBuf, std::path::PathBuf) {
    let file = dir.join("scalars.tes");
    let executable = dir.join("kernel");
    std::fs::write(&file, source).unwrap();
    let out = tessera()
        .args(["build", "--backend", backend])
        .arg(&file)
        .arg("-o")
        .arg(&executable)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out.stderr));
    (file, executable)
}

#[test]
fn scalar_conversions_and_products_share_checked_execution() {
    for backend in builds::backends() {
        let source = "f(x: Int) → (U8, ⟨ok: Bool ∥ unit: Unit⟩) ←
  p ← (toU8(x), ⟨ok: x = 7 ∥ unit: ()⟩)
  (value, rest) ← p
  (value, rest)";
        let dir = tempfile::tempdir().unwrap();
        let (file, kernel) = build(backend, dir.path(), source);
        let expected = "⟨result: (7, ⟨ok: true ∥ unit: ()⟩)⟩";
        for cmd in [
            tessera().arg("run").arg(&file).arg("-"),
            &mut Command::new(kernel),
        ] {
            let out = run(cmd, "7");
            assert!(out.status.success(), "{}", text(&out.stderr));
            assert_eq!(text(&out.stdout), expected);
            let failure = run(cmd, "256");
            assert!(!failure.status.success());
        }
    }
}

#[test]
fn scalar_lowering_reports_conversions_and_rejects_array_only_targets() {
    let program = parse_typed("f(x: Int) → U8 ← toU8(quotient(x, 2))").unwrap();
    let plan = program.primitive_plan();
    let names = plan["slots"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|s| s["primitive"]["name"].as_str())
        .collect::<Vec<_>>();
    assert_eq!(names, ["quotient", "toU8"]);
    assert!(
        Program::train(&[(&program, &[1])])
            .unwrap_err()
            .contains("scalar")
    );
}

#[test]
fn scalar_boundaries_agree_in_interpreter_and_generated_cpu() {
    for backend in builds::backends() {
        let source = "
f(b: U8, i: Int, r: F64, s: F32, flag: Bool, u: Unit) → ⟨wide: Int ∥ narrow: U8 ∥ quotient: Int ∥ real: F64 ∥ single: F32 ∥ flag: Bool ∥ nothing: Unit⟩ ←
  ⟨wide: toInt(b) + 1 ∥ narrow: toU8(i) ∥ quotient: quotient(-7, i) ∥ real: toF64(i) / r ∥ single: s + 1.0 ∥ flag: not(flag) ∥ nothing: u⟩";
        let dir = tempfile::tempdir().unwrap();
        let (file, executable) = build(backend, dir.path(), source);
        let program = parse_typed(source).unwrap();
        let ok = "255 2 4.0 16777216 true ()";
        let expected = "⟨wide: 256, narrow: 2, quotient: -3, real: 0.5, single: 16777216, flag: false, nothing: ()⟩";
        assert_eq!(program.run_scalars(ok, false).unwrap().0, expected);
        let interp = run(tessera().arg("run").arg(&file), ok);
        let native = run(&mut Command::new(&executable), ok);
        for out in [interp, native] {
            assert!(out.status.success(), "{}", text(&out.stderr));
            assert_eq!(text(&out.stdout), expected);
        }
        for (input, class, message) in [
            (
                "256 2 4 1 true ()",
                FailureClass::Precondition,
                "expected U8",
            ),
            (
                "1 256 4 1 true ()",
                FailureClass::Arithmetic,
                "outside U8 range",
            ),
            (
                "1 -1 4 1 true ()",
                FailureClass::Arithmetic,
                "outside U8 range",
            ),
            ("1 2 4 1 1 ()", FailureClass::Precondition, "expected Bool"),
            (
                "1 2 4 1 false 0",
                FailureClass::Precondition,
                "expected Unit",
            ),
            (
                "1 2 inf 1 true ()",
                FailureClass::Precondition,
                "non-finite F64",
            ),
            (
                "1 2 4 NaN true ()",
                FailureClass::Precondition,
                "non-finite F32",
            ),
            (
                "1 0 4 1 true ()",
                FailureClass::Arithmetic,
                "division by zero",
            ),
            (
                "1 2 -0.0 1 true ()",
                FailureClass::Arithmetic,
                "division by zero",
            ),
        ] {
            let failure = program.run_scalars(input, false).unwrap_err();
            assert_eq!(failure.class, class);
            assert!(failure.to_string().contains(message), "{failure}");
            for out in [
                run(tessera().arg("run").arg(&file), input),
                run(&mut Command::new(&executable), input),
            ] {
                assert!(!out.status.success(), "{input}");
                assert!(text(&out.stderr).contains(message), "{}", text(&out.stderr));
            }
            let cli = run(tessera().args(["run", "--json"]).arg(&file), input);
            let native = run(Command::new(&executable).arg("--json"), input);
            assert!(!cli.status.success() && !native.status.success(), "{input}");
            let cli: serde_json::Value = serde_json::from_slice(&cli.stderr).unwrap();
            let native: serde_json::Value = serde_json::from_slice(&native.stderr).unwrap();
            for key in ["class", "operation", "counts", "declaration", "call"] {
                assert_eq!(native[key], cli[key], "{input}");
            }
            assert!(native["message"].as_str().unwrap().contains(message));
        }
    }
}

#[test]
fn signed_minimum_and_real_conversion_boundaries() {
    for backend in builds::backends() {
        let source = "
f(i: Int, r: F64) → ⟨integral: Int ∥ mixed: F64 ∥ minimum: Int ∥ unsignedZero: Bool⟩ ← ⟨integral: toInt(r) ∥ mixed: toF64(i) + r ∥ minimum: -9223372036854775808 ∥ unsignedZero: 0.0 = -0.0⟩";
        let dir = tempfile::tempdir().unwrap();
        let (file, executable) = build(backend, dir.path(), source);
        let program = parse_typed(source).unwrap();
        // A written conversion rounds to the nearest F64, ties to even.
        for (input, mixed) in [
            (
                "9007199254740992 -9223372036854775808",
                "-9214364837600035000",
            ),
            ("9007199254740993 0", "9007199254740992"),
            ("9007199254740995 0", "9007199254740996"),
            ("-9007199254740993 0", "-9007199254740992"),
            ("-9223372036854775808 0", "-9223372036854776000"),
        ] {
            let (output, warnings) = program.run_scalars(input, false).unwrap();
            assert!(warnings.is_empty(), "{input}");
            assert!(output.contains(&format!("mixed: {mixed}, ")), "{output}");
            assert!(output.contains("minimum: -9223372036854775808, unsignedZero: true"));
            for out in [
                run(tessera().arg("run").arg(&file), input),
                run(&mut Command::new(&executable), input),
            ] {
                assert!(out.status.success(), "{}", text(&out.stderr));
                assert_eq!(text(&out.stdout), output);
                assert_eq!(text(&out.stderr), "");
            }
        }
        for input in ["0 9223372036854775808", "0 -9223372036854777856", "0 0.25"] {
            let failure = program.run_scalars(input, false).unwrap_err();
            assert!(failure.to_string().contains("integral value in Int range"));
            let out = run(&mut Command::new(&executable), input);
            assert!(!out.status.success());
            assert!(text(&out.stderr).contains("integral value in Int range"));
        }
    }
}

#[test]
fn typed_scalar_errors_and_explicit_conversions() {
    for backend in builds::backends() {
        for (source, message) in [
            ("f(x: Int) → Bool ← not(x)", "not needs Bool"),
            ("f(x: Bool) → Int ← x + 1", "needs numbers"),
            ("f(x: Unit) → Bool ← x = 0", "same kind"),
            (
                "f(x: U8) → Int ← x + 1",
                "inferred result: U8; write toInt(x) + 1",
            ),
            (
                "f(x: F32, y: F64) → F32 ← x + y",
                "explicit numeric conversion",
            ),
            (
                "f(x: F32, y: Int) → F32 ← x + y",
                "explicit numeric conversion",
            ),
            ("f(x: F32) → F32 ← x + 1.0e40", "literal outside F32 range"),
            (
                "f(x: F32) → ⟨a: Int ∥ b: F32⟩ ←\n  p ← ⟨v: 1⟩\n  ⟨a: p.v + 2 ∥ b: x + p.v⟩",
                "explicit numeric conversion",
            ),
            (
                "f() → Int ← 9223372036854775808",
                "integer literal out of range",
            ),
        ] {
            assert!(
                parse_typed(source).err().unwrap().contains(message),
                "{source}"
            );
        }
        let source = "f(r: F64,s: F32) → F64 ← toF64(s + toF32(r))";
        let program = parse_typed(source).unwrap();
        assert_eq!(
            program.run_scalars("1.5 2.25", false).unwrap().0,
            "⟨result: 3.75⟩"
        );
        assert!(
            program
                .run_scalars("1e40 0", false)
                .unwrap_err()
                .to_string()
                .contains("non-finite F32")
        );
        let source = "f() → Unit ← ()";
        assert_eq!(
            parse_typed(source)
                .unwrap()
                .run_scalars("", false)
                .unwrap()
                .0,
            "⟨result: ()⟩"
        );
        for number in ["Int", "I64"] {
            let source = format!("f(x: {number}) → {number} ← quotient(x, -1)");
            let dir = tempfile::tempdir().unwrap();
            let (_, executable) = build(backend, dir.path(), &source);
            let input = "-9223372036854775808";
            let ran = parse_typed(&source).unwrap().run_scalars(input, false);
            let stops = if number == "Int" {
                assert_eq!(ran.unwrap().0, "⟨result: 9223372036854775808⟩");
                "this Int needs more than 64 bits"
            } else {
                assert!(ran.unwrap_err().to_string().contains("integer overflow"));
                "integer overflow"
            };
            let out = run(&mut Command::new(executable), input);
            assert!(!out.status.success());
            assert!(text(&out.stderr).contains(stops));
        }
    }
}

#[test]
fn generated_cpu_rejects_out_of_range_and_nonfinite_results() {
    for backend in builds::backends() {
        let source = "
main(x: Int, r: F64, s: F32) → ⟨bounded: Int[-8..8] ∥ real: F64 ∥ single: F32⟩
  ← ⟨bounded: x → toInt[-8..8] ∥ real: r × 10.0 ∥ single: s × 10.0⟩";
        let dir = tempfile::tempdir().unwrap();
        let (file, executable) = build(backend, dir.path(), source);
        let types = tessera().arg("type").arg(&file).output().unwrap();
        assert!(types.status.success(), "{}", text(&types.stderr));
        assert!(text(&types.stdout).contains("Int[-8..8]"));
        for (input, message) in [
            ("-9 1 1", "value outside Int range -8..8"),
            ("8 1e308 1", "non-finite F64"),
            ("8 1 1e38", "non-finite F32"),
        ] {
            for out in [
                run(tessera().arg("run").arg(&file), input),
                run(&mut Command::new(&executable), input),
            ] {
                assert!(!out.status.success(), "{input}");
                assert!(text(&out.stderr).contains(message), "{}", text(&out.stderr));
            }
        }
    }
}

#[test]
fn optimized_cpu_preserves_lazy_if_and_strict_where() {
    for backend in builds::backends() {
        let dir = tempfile::tempdir().unwrap();
        let source = include_str!("../examples/reciprocal-or-zero.tes");
        let formatted = tessera::format::format(source, Language::Today).unwrap();
        assert!(
            tessera::syntax_tree::parse(source, Language::Today)
                .equivalent(&tessera::syntax_tree::parse(&formatted, Language::Today))
        );
        let (file, executable) = build(backend, dir.path(), source);
        let trace = run(tessera().arg("inspect").arg(&file), "0");
        assert!(trace.status.success(), "{}", text(&trace.stderr));
        assert!(!text(&trace.stdout).contains("= 1"));
        let plan = tessera().arg("plan").arg(&file).output().unwrap();
        assert!(plan.status.success(), "{}", text(&plan.stderr));
        assert!(text(&plan.stdout).contains("(lazy)"));
        for (input, expected) in [("0", "0"), ("-0", "0"), ("2", "0.5"), ("-2", "-0.5")] {
            for out in [
                run(tessera().arg("run").arg(&file), input),
                run(&mut Command::new(&executable), input),
            ] {
                assert!(out.status.success(), "{}", text(&out.stderr));
                assert_eq!(text(&out.stdout), format!("⟨result: {expected}⟩"));
            }
        }

        for (source, input, message) in [(
            "f(x: F64) → F64 ← if x > 0.0 then 0.0 else 1.0 ÷ x",
            "0",
            "division by zero",
        )] {
            let dir = tempfile::tempdir().unwrap();
            let (file, executable) = build(backend, dir.path(), source);
            let failure = parse_typed(source)
                .unwrap()
                .run_scalars(input, false)
                .unwrap_err();
            assert_eq!(failure.class, FailureClass::Arithmetic);
            assert!(failure.to_string().contains(message));
            assert_eq!(failure.declaration.unwrap().line, 2);
            for out in [
                run(tessera().arg("run").arg(&file), input),
                run(&mut Command::new(&executable), input),
            ] {
                assert!(!out.status.success());
                assert!(text(&out.stderr).contains(message), "{}", text(&out.stderr));
            }
        }
    }
}

#[test]
fn boolean_precedence_comparison_chains_and_branch_local_helper_calls() {
    for backend in builds::backends() {
        let source = "
inc(x) ← x + 1
f(n: Int, b: Bool) → ⟨logic: Bool ∥ chain: Bool ∥ once: Bool ∥ shared: Int⟩ ←
  ⟨logic: b or false and quotient(n, 0) = 1
    ∥ chain: 1 < n <= 9007199254740993 != quotient(n, n)
    ∥ once: 0.0 < toF64(n) ≤ 1.0e17 ≠ 0.0
    ∥ shared: if b then 2 × inc(n) else (if n < 0 then 0 else inc(n))⟩";
        let dir = tempfile::tempdir().unwrap();
        let (file, executable) = build(backend, dir.path(), source);
        for (input, logic, chain, once, shared) in [
            ("0 false", false, false, false, 1),
            ("2 true", true, true, true, 6),
            ("2 false", false, true, true, 3),
            (
                "9007199254740993 true",
                true,
                true,
                true,
                18014398509481988_i64,
            ),
            (
                "9007199254740994 false",
                false,
                false,
                true,
                9007199254740995,
            ),
        ] {
            for out in [
                run(tessera().arg("run").arg(&file), input),
                run(&mut Command::new(&executable), input),
            ] {
                assert!(out.status.success(), "{input}: {}", text(&out.stderr));
                assert_eq!(
                    text(&out.stdout),
                    format!("⟨logic: {logic}, chain: {chain}, once: {once}, shared: {shared}⟩")
                );
                assert_eq!(text(&out.stderr), "");
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let (file, executable) = build(
            backend,
            dir.path(),
            "f(n: Int) → Bool ← (n < 0 && false) ∨ (0 < n < quotient(n, 0))",
        );
        for cmd in [
            tessera().arg("run").arg(&file),
            &mut Command::new(executable),
        ] {
            let skipped = run(cmd, "0");
            assert!(skipped.status.success());
            assert_eq!(text(&skipped.stdout), "⟨result: false⟩");
            let reached = run(cmd, "1");
            assert!(!reached.status.success());
            assert!(text(&reached.stderr).contains("division by zero"));
        }
    }
}

#[test]
fn control_flow_checks_unselected_operands_and_arms() {
    for (signature, expression, message) in [
        ("Int → Int", "if x then 1 else 2", "if needs scalar Bool"),
        ("Int → Bool", "true or x", "or needs scalar Bool"),
        ("Int → Bool", "false and x", "and needs scalar Bool"),
        (
            "Int → Int",
            "where(true, 1, 2)",
            "write 'if test then a else b'",
        ),
        ("Int → Int", "if true then 1 else false", "common arm type"),
        (
            "Int → Int",
            "if true then 1 else toU8(false)",
            "needs a number",
        ),
        ("Int → Bool", "1 < 0 < false", "ordering needs numbers"),
        ("Vec Int n → Int", "if x then 1 else 2", "scalar Bool"),
    ] {
        let source = format!("f : {signature}\nf(x) ← {expression}");
        let error = parse_typed(&source).err().unwrap();
        assert!(error.contains(message), "{source}: {error}");
    }
}

#[test]
fn optional_folding_and_budget_fallback_agree_with_reference_and_generated_cpu() {
    let source = include_str!("fixtures/optional-folding.tes");
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("fold.tes");
    std::fs::write(&file, source).unwrap();
    let out = tessera()
        .arg("plan")
        .arg(&file)
        .arg("--explain")
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out.stderr));
    let explanation = text(&out.stdout);
    assert!(explanation.contains("folded if to 42"), "{explanation}");
    assert!(
        explanation.contains("kept quotient at runtime (checked evaluation failed)"),
        "{explanation}"
    );
    let expected = "⟨safe: 42, result: 43⟩";
    let standard = FoldBudget::default();
    let reference = parse_typed(source).unwrap();
    let failure = reference.run_scalars("1", true).unwrap_err();
    assert_eq!(failure.class, FailureClass::Arithmetic);
    assert_eq!(failure.declaration.as_ref().unwrap().line, 7);
    for (budget, reason) in [
        (standard, "folded add to 43"),
        (
            FoldBudget {
                steps: 0,
                ..standard
            },
            "step budget exhausted",
        ),
        (
            FoldBudget {
                memory_bytes: 0,
                ..standard
            },
            "memory budget exhausted",
        ),
        (
            FoldBudget {
                expansion_depth: 1,
                ..standard
            },
            "expansion depth budget",
        ),
        (
            FoldBudget {
                specializations: 1,
                ..standard
            },
            "specialization budget exhausted",
        ),
    ] {
        let program = Program::parse_with_fold_budget(&typed(source), budget).unwrap();
        let explanation = program.explain();
        assert!(explanation.contains(reason), "{explanation}");
        assert_eq!(
            explanation,
            Program::parse_with_fold_budget(&typed(source), budget)
                .unwrap()
                .explain()
        );
        assert_eq!(program.reference(&[0]).unwrap(), expected);
        assert_eq!(program.run_scalars("0", false).unwrap().0, expected);
        assert_eq!(program.run_scalars("1", false).unwrap_err(), failure);

        let rust = program.rust().unwrap();
        if reason == "folded add to 43" {
            assert!(!rust.contains("arithmetic(Binary::Mul,"));
            assert_eq!(rust.matches("arithmetic(Binary::Quotient,").count(), 1);
        } else {
            assert!(rust.contains("arithmetic(Binary::Mul,"));
        }
        let rust_file = dir.path().join("kernel.rs");
        let kernel = dir.path().join("kernel");
        std::fs::write(&rust_file, rust).unwrap();
        let compile = Command::new("rustc")
            .args(["--edition", "2024", "-O"])
            .arg(&rust_file)
            .arg("-o")
            .arg(&kernel)
            .output()
            .unwrap();
        assert!(compile.status.success(), "{}", text(&compile.stderr));
        let out = run(&mut Command::new(&kernel), "0");
        assert!(out.status.success(), "{}", text(&out.stderr));
        assert_eq!(text(&out.stdout), expected);
        let out = run(&mut Command::new(&kernel), "1");
        assert!(!out.status.success());
        assert!(text(&out.stderr).contains("line 7: division by zero"));
    }
}

#[test]
fn folding_does_not_drop_checked_work_from_selected_arms() {
    for backend in builds::backends() {
        for body in ["if true then bad(x) else 0", "if false then 0 else bad(x)"] {
            let source = format!(
                "bad(x) ←\n  _ ← toI64(9223372036854775807) + 1\n  7\nf(x: Int) → Int ← {body}"
            );
            let dir = tempfile::tempdir().unwrap();
            let (file, kernel) = build(backend, dir.path(), &source);
            for out in [
                run(tessera().arg("run").arg(&file), "0"),
                run(&mut Command::new(&kernel), "0"),
            ] {
                assert!(!out.status.success(), "{body}");
                assert!(text(&out.stderr).contains("integer overflow"), "{body}");
            }
        }
    }
}
