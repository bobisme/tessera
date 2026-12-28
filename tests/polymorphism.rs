#[path = "support/builds.rs"]
mod builds;

use std::{fs, path::Path, process::Command};

use tessera::{FailureClass, composite::Program, types::describe};

fn cli(command: &str, path: &Path, input: &str) -> (bool, String) {
    let input_path = path.with_extension("txt");
    fs::write(&input_path, input).unwrap();
    let mut cli = Command::new(env!("CARGO_BIN_EXE_tessera"));
    cli.arg(command).arg(path);
    if command == "check" {
        cli.arg("--no-lean");
    }
    if matches!(command, "run" | "inspect") {
        cli.arg(&input_path);
    }
    let output = cli.output().unwrap();
    let success = output.status.success();
    let text = String::from_utf8(if success {
        output.stdout
    } else {
        output.stderr
    })
    .unwrap();
    (success, text)
}

#[test]
fn imported_specializations_match_monomorphic_helpers() {
    let dir = tempfile::tempdir().unwrap();
    let helpers = include_str!("fixtures/polymorphism/helpers.tes");
    fs::write(dir.path().join("helpers.tes"), helpers).unwrap();
    let generic = include_str!("fixtures/polymorphism/specializations.tes");
    let specialized = generic
        .replace("generic.square(i)", "intSquare(i)")
        .replace("generic.square(r)", "f64Square(r)")
        .replace("generic.same(i, 7)", "intSame(i, 7)")
        .replace("generic.same(t, \"seven\")", "textSame(t, \"seven\")");
    let entry = dir.path().join("main.tes");
    for source in [generic, &specialized] {
        fs::write(&entry, source).unwrap();
        for command in ["run", "inspect"] {
            let (success, output) = cli(command, &entry, r#"[7,2.5,"seven"]"#);
            assert!(
                success && output.trim().ends_with("⟨result: (49, 6.25, true, true)⟩"),
                "{output}"
            );
        }
        let (success, output) = cli("type", &entry, "");
        assert!(success && output.contains("Int × F64 × String"), "{output}");
    }
}

#[test]
fn symbolic_signatures_instantiate_each_call_including_imports() {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("main.tes");
    fs::write(&entry, include_str!("fixtures/polymorphism/kinded.tes")).unwrap();
    fs::write(
        dir.path().join("kinded_helpers.tes"),
        include_str!("fixtures/polymorphism/kinded_helpers.tes"),
    )
    .unwrap();
    let (success, output) = cli("run", &entry, r#"[7,"seven"]"#);
    assert!(
        success && output.trim() == "⟨result: (7, \"seven\", 7, 8, [1, 2], [1, 2, 3])⟩",
        "{output}"
    );
    for command in ["type", "check"] {
        let (success, output) = cli(command, &entry, "");
        assert!(success, "{output}");
    }
}

#[test]
fn nested_symbolic_calls_compile_to_native_scalar_code() {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("main.tes");
    fs::write(
        &entry,
        include_str!("fixtures/polymorphism/kinded_native.tes"),
    )
    .unwrap();
    let input = "7 2.5";
    let (success, interpreted) = cli("run", &entry, input);
    assert!(success, "{interpreted}");
    assert_eq!(interpreted.trim(), "⟨result: (7, 2.5)⟩");
    for backend in builds::backends() {
        let executable = dir.path().join(backend);
        let build = Command::new(env!("CARGO_BIN_EXE_tessera"))
            .args(["build", "--backend", backend])
            .arg(&entry)
            .arg("-o")
            .arg(&executable)
            .output()
            .unwrap();
        assert!(
            build.status.success(),
            "{}",
            String::from_utf8_lossy(&build.stderr)
        );
        let output = Command::new(executable)
            .stdin(fs::File::open(entry.with_extension("txt")).unwrap())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(output.stdout, interpreted.as_bytes());
    }
}

#[test]
fn symbolic_signatures_report_kind_and_substitution_errors() {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("main.tes");
    for (source, reasons) in [
        (
            include_str!("fixtures/polymorphism/bad_kind.tes"),
            ["kind Type", "argument 2 requires Nat"],
        ),
        (
            include_str!("fixtures/polymorphism/other_type.tes"),
            ["Type 'origin' from argument 1", "argument 2"],
        ),
        (
            "bad(x) : Type a → Nominal a ← x\nmain() : () → Int ← bad(7)",
            ["Nominal x is not part of Tessera any more", "as in Type x"],
        ),
        (
            "same(a: Type t,b: Type t) → Type t ← a\nmain() → Int ← same(1, \"one\")",
            ["Type 't' from argument 1", "argument 2"],
        ),
        (
            "first(a: Vec (Type t) n,b: Vec (Type t) n) → Vec (Type t) n ← a
main() → Vec Int 2 ← first([1, 2], [1, 2, 3])",
            ["Nat 'n' from argument 1", "argument 2"],
        ),
        (
            "bad(x: Type a) → Type a ← \"not an Int\"\nmain() → Int ← bad(7)",
            ["Type 'a' from argument 1", "result"],
        ),
        (
            "bad(x: Int) → Type a ← x\nmain() → Int ← bad(7)",
            ["unbound output symbol 'a'", "kind Type"],
        ),
    ] {
        fs::write(&entry, source).unwrap();
        let (success, output) = cli("type", &entry, "");
        assert!(
            !success && reasons.iter().all(|reason| output.contains(reason)),
            "{output}"
        );
    }
}

#[test]
fn numeric_specializations_preserve_checked_arithmetic() {
    let source = "main : I64 × F64 → (I64, F64)
square(x) ← x²
main(i,r) ← (square(i), square(r))";
    let direct = "main : I64 × F64 → (I64, F64)
main(i,r) ← (i², r²)";
    let sized = [source, direct].map(|source| source.replace("I64", "I64"));
    for source in [source, direct, &sized[0], &sized[1]] {
        let program = Program::parse(source).unwrap();
        assert_eq!(
            program.run_scalars("7 2.5", false).unwrap().0,
            "⟨result: (49, 6.25)⟩"
        );
        let error = program
            .run_scalars("9223372036854775807 2.5", false)
            .unwrap_err();
        assert_eq!(error.class, FailureClass::Arithmetic);
        assert!(error.message.contains("overflow"), "{error}");
    }
}

#[test]
fn reached_specializations_must_satisfy_primitive_constraints() {
    for (source, expected) in [
        (
            "main : String → Bool\nsame(a,b) ← a = b\nmain(x) ← same(x, 3)",
            "equality (Eq) needs operands of the same kind",
        ),
        (
            "main : String → F64\nsquare(x) ← x²\nmain(x) ← square(x)",
            "multiply needs numbers",
        ),
        (
            "main : () → Bool\nsame(a,b) ← a = b\nmain() ← same(None, None)",
            "ambiguous equality (Eq)",
        ),
        (
            "main : F32 × F64 → F32\nadd(a,b) ← a + b\nmain(x,y) ← add(x,y)",
            "cannot mix typed F32 with F64",
        ),
    ] {
        let error = describe(source).unwrap_err();
        assert!(error.contains(expected), "{error}");
    }

    let source = "main : Option Int → Bool\nsame(a,b) ← a = b\nmain(x) ← same(x, None)";
    let program = Program::parse(source).unwrap();
    assert_eq!(
        program.run_scalars("[null]", false).unwrap().0,
        "⟨result: true⟩"
    );
}

#[test]
fn changing_the_argument_type_does_not_allow_recursive_specialization() {
    let standalone = "main : Int → Int
recur(x) ← recur((x, x))
main(x) ← recur(x)";
    let error = describe(standalone).unwrap_err();
    assert!(
        error.contains("recursive expansion") && error.contains("recur"),
        "{error}"
    );

    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("main.tes");
    fs::write(
        &entry,
        "recur(x) ← recur((x, x))\nmain(x: Int) → Int ← recur(x)\n",
    )
    .unwrap();
    let (success, output) = cli("type", &entry, "");
    assert!(!success, "{output}");
    assert!(
        output.contains("recursive") && output.contains("recur"),
        "{output}"
    );
}

#[test]
fn each_use_of_a_pure_lambda_can_specialize_but_a_callback_parameter_cannot() {
    let source = "main : () → (Int, String)
apply(g, x) ← g(x)
main() ←
  id ← x ↦ x
  (apply(id, 1), apply(id, \"two\"))";
    assert_eq!(
        Program::parse(source)
            .unwrap()
            .run_scalars("", false)
            .unwrap()
            .0,
        "⟨result: (1, \"two\")⟩"
    );

    for body in ["(g(1), g(\"two\"))", "(1 → g, \"two\" → g)"] {
        let source = format!("main : () → (Int, String)\ntwice(g) ← {body}\nmain() ← twice(x ↦ x)");
        let error = describe(&source).unwrap_err();
        assert!(
            error.contains("callback parameter is monomorphic"),
            "{error}"
        );
        assert!(error.contains("Int") && error.contains("String"), "{error}");
    }

    let error = describe("main : () → Bool\nmain() ← (x ↦ x) = (y ↦ y)").unwrap_err();
    assert!(
        error.contains("equality (Eq) does not accept functions"),
        "{error}"
    );
}

#[test]
fn effectful_definitions_and_computed_functions_stay_monomorphic() {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("main.tes");
    for (source, expected) in [
        (
            "use std.fs
notice(x) ←
  _ ← discard(fs.withFile(\"header\", ReadOnly, file ↦ fs.readUpTo(1, file)))
  x
main() → (Int, String) ← (notice(1), notice(\"two\"))",
            "effectful definition is monomorphic",
        ),
        (
            "use std.io (printOrFail as print)
notice(x) ←
  _ ← print(\"hello\")
  x
main() → (Int, String) ← (notice(1), notice(\"two\"))",
            "effectful definition is monomorphic",
        ),
        (
            "use std.io (printOrFail as print)
maker() ←
  _ ← print(\"hello\")
  x ↦ x
main() → (Int, String) ←
  f ← maker()
  alias ← f
  (f(1), \"two\" → alias)",
            "effectful computed function is monomorphic",
        ),
        (
            "use std.io (printOrFail as print)
choose(ignored, x) ← x
main() → (Int, String) ←
  f ← choose(print(\"hello\"))
  (f(1), f(\"two\"))",
            "effectful computed function is monomorphic",
        ),
        (
            "use std.io (printOrFail as print)
keep(ignored,x) ← x
main() → (Int, String) ←
  f ← x ↦ keep(print(\"hello\"), x)
  (f(1), f(\"two\"))",
            "effectful definition is monomorphic",
        ),
    ] {
        fs::write(&entry, source).unwrap();
        let (success, output) = cli("type", &entry, "");
        assert!(!success && output.contains(expected), "{output}");
    }

    fs::write(
        &entry,
        "use std.io (printOrFail as print)
notice(x) ←
  _ ← print(\"hello\")
  x
main() → (Int, Int) ← (notice(1), notice(2))",
    )
    .unwrap();
    let (success, output) = cli("type", &entry, "");
    assert!(success && output.contains("(Int, Int)"), "{output}");
}
