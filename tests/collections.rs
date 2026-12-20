use std::{path::Path, process::Command};
use tessera::{FailureClass, composite::Program};

#[test]
fn contextual_literals_run_and_type_through_the_cli() {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/collection-values.tes");
    for (command, expected) in [
        (
            "run",
            "⟨words: [\"a\", \"long\"], rows: [[1], [2, 3]], matrix: [[1, 2], [3, 4]], empty: [], runes: \"λ🙂\"⟩",
        ),
        ("type", "empty: Matrix Int 0 3"),
        ("inspect", "Matrix Int 0 3 = []"),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_tessera"))
            .args([command])
            .arg(&source)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{command}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout = String::from_utf8(output.stdout).unwrap();
        assert!(stdout.contains(expected), "{command}: {stdout}");
    }
}

#[test]
fn deeply_nested_sequence_types_are_rejected_before_execution() {
    let nested = "Seq ".repeat(128);
    let source = format!("f : () → {nested}Int\nf() ← []");
    assert!(Program::parse(&source).is_err());
}

#[test]
fn literal_inference_checks_shapes_and_element_kinds() {
    for (source, expected) in [
        ("f : () → Int\nf() ← length([])", "empty literal needs"),
        (
            "f : () → Int\nf() ← length([[1], [2, 3]])",
            "ragged array literal",
        ),
        (
            "f : () → Int\nf() ← length([[1], 2])",
            "ragged array literal",
        ),
        ("f : () → Matrix Int 0 _\nf() ← []", "known element shape"),
        ("f : () → Vec Int 1\nf() ← []", "extent 0"),
        (
            "f : () → Seq Int\nf() ← [1, true]",
            "expected sequence element Int",
        ),
        (
            "f : () → Matrix F32 1 1\nf() ← [[1e39]]",
            "outside F32 range",
        ),
    ] {
        let error = Program::parse(source)
            .err()
            .expect("invalid collection program");
        assert!(error.contains(expected), "{source}: {error}");
    }
    for (source, expected) in [
        ("f : () → Int\nf() ← length([\"a\", \"long\"])", "2"),
        ("f : () → Int\nf() ← [[1, 2], [3, 4]][1][0]", "3"),
        ("f : () → Vec F32 2\nf() ← [1, 2.5]", "[1, 2.5]"),
        ("f : () → Seq (Seq Int)\nf() ← [[], [1]]", "[[], [1]]"),
        ("f : Bool → Seq Int\nf(b) ← if b then [] else [1]", "[]"),
    ] {
        let plan = Program::parse(source).unwrap();
        let raw = if source.contains("f(b)") { "true" } else { "" };
        assert_eq!(
            plan.run_scalars(raw, false).unwrap().0,
            format!("⟨result: {expected}⟩")
        );
    }
}

#[test]
fn stack_checks_ragged_inputs_and_preserves_empty_element_shapes() {
    let plan = Program::parse("f : Seq (Seq Int) → Matrix Int _ _\nf(xs) ← xs → stack").unwrap();
    for (raw, expected) in [
        ("[[[1,2],[3,4]]]", "[[1, 2], [3, 4]]"),
        ("[[[],[]]]", "[[], []]"),
    ] {
        assert_eq!(
            plan.run_scalars(raw, false).unwrap().0,
            format!("⟨result: {expected}⟩")
        );
    }
    for (raw, expected) in [
        ("[[[1],[2,3]]]", "element 2 has shape [2]; expected [1]"),
        ("[[]]", "empty collection needs a known element shape"),
    ] {
        let failure = plan.run_scalars(raw, false).unwrap_err();
        assert_eq!(failure.class, FailureClass::Precondition);
        assert_eq!(failure.operation.as_deref(), Some("stack"));
        assert!(failure.declaration.is_some());
        assert!(failure.message.contains(expected), "{failure}");
    }
    for source in [
        "f : Seq (Seq Int) → Matrix Int _ 3\nf(xs) ← stack(xs)",
        "f : Seq (Vec Int 3) → Matrix Int _ _\nf(xs) ← stack(xs)",
    ] {
        let plan = Program::parse(source).unwrap();
        let (output, _) = plan.run_scalars("[[]]", true).unwrap();
        assert!(output.contains("Matrix Int _ 3 = []"), "{output}");
        assert!(plan.rust().unwrap_err().contains("CPU interpreter"));
    }
    let plan = Program::parse("f : () → Matrix Int 0 3\nf() ← stack([])").unwrap();
    assert_eq!(plan.run_scalars("", false).unwrap().0, "⟨result: []⟩");
}

#[test]
fn filter_lengths_are_independent_and_input_checks_are_checked() {
    let plan = Program::parse(concat!(
        "f : Seq String × Vec Int 3 → ⟨a: Seq String ∥ b: Vec Int _ ∥ c: Vec Int _⟩\n",
        "f(xs, nums) ← ⟨a: xs → filter([false, true]) ∥ b: filter([true, false, true], nums) ∥ c: filter([false, false, false], nums)⟩",
    )).unwrap();
    let (out, _) = plan.run_scalars(r#"[["a","b"], [1,2,3]]"#, false).unwrap();
    assert_eq!(out, "⟨a: [\"b\"], b: [1, 3], c: []⟩");
    let err = plan.run_scalars(r#"[["a"], [1,2,3]]"#, false).unwrap_err();
    assert_eq!(err.operation.as_deref(), Some("filter"));
    assert!(err.message.contains("mask has length 2; expected 1"));
    let err = plan
        .run_scalars(r#"[["a","b"], [1,2]]"#, false)
        .unwrap_err();
    assert!(err.message.contains("argument 2: array extent 2"));

    let plan = Program::parse("f : Seq (Seq Int) → Seq Int\nf(xs) ← slice(0, 1, xs)[0]").unwrap();
    assert_eq!(
        plan.run_scalars("[[[2],[]]]", false).unwrap().0,
        "⟨result: [2]⟩"
    );
    let err = plan.run_scalars(r#"[[["private"]]]"#, false).unwrap_err();
    assert!(err.message.contains("element 1: element 1: expected Int"));
    assert!(!err.message.contains("private"));
}

#[test]
fn dense_shape_is_part_of_equality_and_checked_at_return() {
    let plan = Program::parse(
        "f : Seq (Vec Int 3) × Seq (Vec Int 4) → Bool\nf(a, b) ← stack(a) = stack(b)",
    )
    .unwrap();
    assert_eq!(
        plan.run_scalars("[[],[]]", false).unwrap().0,
        "⟨result: false⟩"
    );

    let plan =
        Program::parse("f : Vec Int 3 → Vec Int 2\nf(xs) ← xs → filter([true, false, false])")
            .unwrap();
    let err = plan.run_scalars("[[1,2,3]]", false).unwrap_err();
    assert_eq!(err.class, FailureClass::Postcondition);
    assert!(
        err.message
            .contains("shape [1] does not match expected [2]")
    );
}
