use std::{path::PathBuf, process::Command};
use tessera::{FailureClass, composite::Program};

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/heterogeneous-products")
}

fn cli(command: &str, file: &str, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_tessera"))
        .arg(command)
        .arg(fixtures().join(file))
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn batch_carries_ids_embeddings_masks_and_labels_and_handles_empty_rows() {
    for (input, expected) in [
        (
            "full.json",
            r#"⟨result: (⟨ids: [9007199254740993, 8] ∥ samples: ([[16777216, 0.5], [2, 3]], [true, false]) ∥ labels: ["oak", "yew"]⟩, [9007199254740993], ["oak"], 2)⟩"#,
        ),
        (
            "empty.json",
            "⟨result: (⟨ids: [] ∥ samples: ([], []) ∥ labels: []⟩, [], [], 0)⟩",
        ),
    ] {
        let input = fixtures().join(input);
        let output = cli("run", "batch.tes", &[input.to_str().unwrap(), "--stdout"]);
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success(), "{stdout}\n{stderr}");
        assert!(
            stdout.contains("accepted batch") && stdout.contains(expected),
            "{stdout}"
        );
    }
    for command in ["type", "plan", "check"] {
        let args: &[_] = if command == "check" {
            &["--no-lean"]
        } else {
            &[]
        };
        let output = cli(command, "batch.tes", args);
        assert!(
            output.status.success(),
            "{command}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn input_admission_rejects_mismatch_before_effects() {
    let input = fixtures().join("bad-extent.json");
    let output = cli("run", "batch.tes", &[input.to_str().unwrap(), "--stdout"]);
    assert!(!output.status.success());
    assert!(output.stdout.is_empty(), "{:?}", output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("Nat 'n'")
            && stderr.contains(".ids axis 0")
            && stderr.contains(".samples.1 axis 0"),
        "{stderr}"
    );
}

#[test]
fn heterogeneous_leaf_types_do_not_imply_implicit_numeric_conversion() {
    let output = cli("type", "bad-precision.tes", &[]);
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("cannot mix typed F32 with Real; use an explicit numeric conversion"),
        "{stderr}"
    );
}

#[test]
fn empty_axes_use_other_witnesses_and_check_hidden_output_shape() {
    let program = Program::parse(
        "main : (Matrix F32 n d, Vec Int d) → Matrix F32 n d
main(data) ← data.0",
    )
    .unwrap();
    assert_eq!(
        program.run_scalars("[[[],[1,2,3]]]", false).unwrap().0,
        "⟨result: []⟩"
    );
    let error = program
        .run_scalars("[[[[1,2],[3]],[1,2]]]", false)
        .unwrap_err();
    assert_eq!(error.class, FailureClass::Precondition);
    assert_eq!(error.operation.as_deref(), Some("input"));

    let program = Program::parse(
        "main : (Matrix F32 n d, Matrix F32 n e, Vec Int d, Vec Int e) → Matrix F32 n d
main(data) ← data.1",
    )
    .unwrap();
    let error = program
        .run_scalars("[[[],[],[1,2],[1,2,3]]]", false)
        .unwrap_err();
    assert_eq!(error.class, FailureClass::Postcondition);
    assert!(
        error
            .message
            .contains("shape [0, 3] does not match expected [0, 2]"),
        "{error}"
    );

    let program = Program::parse(
        "main : (Matrix F32 n d, Vec Int n) → Matrix F32 n d
main(data) ← data.0",
    )
    .unwrap();
    let error = program.run_scalars("[[[],[]]]", false).unwrap_err();
    assert_eq!(error.class, FailureClass::Precondition);
    assert!(error.message.contains("cannot infer Nat 'd'"), "{error}");
}

#[test]
fn shared_extents_also_span_separate_arguments_and_each_run_binds_them_fresh() {
    let program = Program::parse(
        "main : Matrix F32 n 1 × Vec Bool n → (Matrix F32 n 1, Vec Bool n)
main(values, mask) ← (values, mask)",
    )
    .unwrap();
    for (input, expected) in [
        ("[[[1]],[true]]", "⟨result: ([[1]], [true])⟩"),
        ("[[],[]]", "⟨result: ([], [])⟩"),
    ] {
        assert_eq!(program.run_scalars(input, false).unwrap().0, expected);
    }
    for (input, diagnostic) in [
        (
            "[[[1]],[]]",
            "Nat 'n' from argument 1 axis 0 is 1, but argument 2 axis 0 has 0",
        ),
        ("[[[3.5e38]],[true]]", "argument 1: expected F32"),
        ("[[[1]],[1]]", "argument 2: expected Bool"),
    ] {
        let error = program.run_scalars(input, false).unwrap_err();
        assert_eq!(error.class, FailureClass::Precondition);
        assert!(error.message.contains(diagnostic), "{error}");
    }
}
