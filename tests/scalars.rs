use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use tessera::{FailureClass, composite::Program};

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

fn build(dir: &Path, source: &str) -> (std::path::PathBuf, std::path::PathBuf) {
    let file = dir.join("scalars.tes");
    let executable = dir.join("kernel");
    std::fs::write(&file, source).unwrap();
    let out = tessera()
        .arg("build")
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
    let source = "f : Int → (Byte, ⟨ok: Bool ∥ unit: Unit⟩)
f(x) ←
  p ← (toByte(x), ⟨ok: x = 7 ∥ unit: ()⟩)
  (value, rest) ← p
  (value, rest)";
    let dir = tempfile::tempdir().unwrap();
    let (file, kernel) = build(dir.path(), source);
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

#[test]
fn scalar_lowering_reports_conversions_and_rejects_array_only_targets() {
    let program = Program::parse("f : Int → Byte\nf(x) ← toByte(quotient(x, 2))").unwrap();
    let plan = program.primitive_plan();
    let names = plan["slots"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|s| s["primitive"]["name"].as_str())
        .collect::<Vec<_>>();
    assert_eq!(names, ["quotient", "toByte"]);
    let error = program.gpu_rust_with_failure("cuda").unwrap_err();
    assert_eq!(error.class, FailureClass::UnsupportedTarget);
    assert!(
        Program::train(&[(&program, &[1])])
            .unwrap_err()
            .contains("scalar")
    );
}

#[test]
fn scalar_boundaries_agree_in_interpreter_and_generated_cpu() {
    let source = "
f : Byte × Int × Real × F32 × Bool × Unit → ⟨wide: Int ∥ narrow: Byte ∥ quotient: Int ∥ real: Real ∥ single: F32 ∥ flag: Bool ∥ nothing: Unit⟩
f(b, i, r, s, flag, u) ←
  ⟨wide: b + 1 ∥ narrow: toByte(i) ∥ quotient: quotient(-7, i) ∥ real: i / r ∥ single: s + 1.0 ∥ flag: not(flag) ∥ nothing: u⟩";
    let dir = tempfile::tempdir().unwrap();
    let (file, executable) = build(dir.path(), source);
    let program = Program::parse(source).unwrap();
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
            "expected Byte",
        ),
        (
            "1 256 4 1 true ()",
            FailureClass::Arithmetic,
            "outside Byte range",
        ),
        (
            "1 -1 4 1 true ()",
            FailureClass::Arithmetic,
            "outside Byte range",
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
            "non-finite Real",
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
    }
}

#[test]
fn signed_minimum_and_real_conversion_boundaries() {
    let source = "
f : Int × Real → ⟨integral: Int ∥ mixed: Real ∥ minimum: Int ∥ unsignedZero: Bool⟩
f(i, r) ← ⟨integral: toInt(r) ∥ mixed: i + r ∥ minimum: -9223372036854775808 ∥ unsignedZero: 0.0 = -0.0⟩";
    let dir = tempfile::tempdir().unwrap();
    let (file, executable) = build(dir.path(), source);
    let program = Program::parse(source).unwrap();
    for (input, warns) in [
        ("9007199254740992 -9223372036854775808", false),
        ("9007199254740993 0", true),
        ("-9007199254740993 0", true),
        ("-9223372036854775808 0", true),
    ] {
        let (output, warnings) = program.run_scalars(input, false).unwrap();
        assert_eq!(!warnings.is_empty(), warns, "{input}");
        assert!(output.contains("minimum: -9223372036854775808, unsignedZero: true"));
        for out in [
            run(tessera().arg("run").arg(&file), input),
            run(&mut Command::new(&executable), input),
        ] {
            assert!(out.status.success(), "{}", text(&out.stderr));
            assert_eq!(text(&out.stdout), output);
            assert_eq!(
                text(&out.stderr).contains("above 2^53"),
                warns,
                "{}",
                text(&out.stderr)
            );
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

#[test]
fn typed_scalar_errors_and_explicit_conversions() {
    for (source, message) in [
        ("f : Int → Bool\nf(x) ← not(x)", "not needs Bool"),
        ("f : Bool → Int\nf(x) ← x + 1", "needs numbers"),
        ("f : Unit → Bool\nf(x) ← x = 0", "same kind"),
        ("f : Byte → Byte\nf(x) ← x + 1", "inferred result: Int"),
        (
            "f : F32 × Real → F32\nf(x, y) ← x + y",
            "explicit numeric conversion",
        ),
        (
            "f : F32 × Int → F32\nf(x, y) ← x + y",
            "explicit numeric conversion",
        ),
        (
            "f : F32 → F32\nf(x) ← x + 1.0e40",
            "literal outside F32 range",
        ),
        (
            "f : F32 → ⟨a: Int ∥ b: F32⟩\nf(x) ←\n  p ← ⟨v: 1⟩\n  ⟨a: p.v + 2 ∥ b: x + p.v⟩",
            "explicit numeric conversion",
        ),
        (
            "f : () → Int\nf() ← 9223372036854775808",
            "integer literal out of range",
        ),
    ] {
        assert!(
            Program::parse(source).err().unwrap().contains(message),
            "{source}"
        );
    }
    let source = "f : F64 × F32 → Real\nf(r,s) ← toReal(s + toF32(r))";
    let program = Program::parse(source).unwrap();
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
    let source = "f : () → Unit\nf() ← ()";
    assert_eq!(
        Program::parse(source)
            .unwrap()
            .run_scalars("", false)
            .unwrap()
            .0,
        "⟨result: ()⟩"
    );
    let source = "f : Int → Int\nf(x) ← quotient(x, -1)";
    let dir = tempfile::tempdir().unwrap();
    let (_, executable) = build(dir.path(), source);
    let input = "-9223372036854775808";
    assert!(
        Program::parse(source)
            .unwrap()
            .run_scalars(input, false)
            .unwrap_err()
            .to_string()
            .contains("integer overflow")
    );
    let out = run(&mut Command::new(executable), input);
    assert!(!out.status.success());
    assert!(text(&out.stderr).contains("integer overflow"));
}

#[test]
fn generated_cpu_rejects_out_of_range_and_nonfinite_results() {
    let source = "
main(x, r, s) : Int × Real × F32 → ⟨bounded: Int[-8..8] ∥ real: Real ∥ single: F32⟩
  ← ⟨bounded: x → toInt[-8..8] ∥ real: r × 10.0 ∥ single: s × 10.0⟩";
    let dir = tempfile::tempdir().unwrap();
    let (file, executable) = build(dir.path(), source);
    let types = tessera().arg("type").arg(&file).output().unwrap();
    assert!(types.status.success(), "{}", text(&types.stderr));
    assert!(text(&types.stdout).contains("Int[-8..8]"));
    for (input, message) in [
        ("-9 1 1", "value outside Int range -8..8"),
        ("8 1e308 1", "non-finite Real"),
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
