use std::{fs, path::Path, process::Command};

use tessera::{FailureClass, composite::Program, types::describe};

fn cli(command: &str, path: &Path, input: &str) -> (bool, String) {
    let input_path = path.with_extension("txt");
    fs::write(&input_path, input).unwrap();
    let mut cli = Command::new(env!("CARGO_BIN_EXE_tessera"));
    cli.arg(command).arg(path);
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
        .replace("generic.square(r)", "realSquare(r)")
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
        assert!(
            success && output.contains("Int × Real × String"),
            "{output}"
        );
    }
}

#[test]
fn numeric_specializations_preserve_checked_arithmetic() {
    let source = "main : Int × Real → (Int, Real)
square(x) ← x²
main(i,r) ← (square(i), square(r))";
    let direct = "main : Int × Real → (Int, Real)
main(i,r) ← (i², r²)";
    for source in [source, direct] {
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
            "main : String → Real\nsquare(x) ← x²\nmain(x) ← square(x)",
            "multiply needs numbers",
        ),
        (
            "main : () → Bool\nsame(a,b) ← a = b\nmain() ← same(None, None)",
            "ambiguous equality (Eq)",
        ),
        (
            "main : F32 × Real → F32\nadd(a,b) ← a + b\nmain(x,y) ← add(x,y)",
            "cannot mix typed F32 with Real",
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
        "recur(x) ← recur((x, x))\nmain(x) : Int → Int ← recur(x)\n",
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
            "use std.fs as fs
notice(x) ←
  _ ← discard(fs.withFile(\"header\", ReadOnly, file ↦ fs.readUpTo(1, file)))
  x
main() : () → (Int, String) ← (notice(1), notice(\"two\"))",
            "effectful definition is monomorphic",
        ),
        (
            "use std.io (printOrFail as print)
notice(x) ←
  _ ← print(\"hello\")
  x
main() : () → (Int, String) ← (notice(1), notice(\"two\"))",
            "effectful definition is monomorphic",
        ),
        (
            "use std.io (printOrFail as print)
maker() ←
  _ ← print(\"hello\")
  x ↦ x
main() : () → (Int, String) ←
  f ← maker()
  alias ← f
  (f(1), \"two\" → alias)",
            "effectful computed function is monomorphic",
        ),
        (
            "use std.io (printOrFail as print)
choose(ignored, x) ← x
main() : () → (Int, String) ←
  f ← choose(print(\"hello\"))
  (f(1), f(\"two\"))",
            "effectful computed function is monomorphic",
        ),
        (
            "use std.io (printOrFail as print)
keep(ignored,x) ← x
main() : () → (Int, String) ←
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
main() : () → (Int, Int) ← (notice(1), notice(2))",
    )
    .unwrap();
    let (success, output) = cli("type", &entry, "");
    assert!(success && output.contains("(Int, Int)"), "{output}");
}
