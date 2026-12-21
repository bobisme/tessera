use std::{io::Write, process::Command};

const PARCEL: &str = "examples/parcel-history.tes";

fn run(entry: &str) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args(["run", PARCEL, "--only", entry])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}: {}",
        entry,
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

#[test]
fn seeded_and_directed_histories_match_the_reference() {
    assert_eq!(run("main"), "⟨result: true⟩");
    assert_eq!(run("emptyHistory"), "⟨result: []⟩");
    assert_eq!(
        run("generated"),
        "⟨result: [Start(), Noise(), Start(), Start(), Timeout(), Timeout(), Cancel(), Start(), Cancel(), Cancel(), Cancel(), Timeout()]⟩"
    );
}

#[test]
fn shrink_preserves_the_original_invariant_and_replays_the_saved_events() {
    let witness = concat!(
        "Some(⟨invariant: ⟨kind: \"disposition\" ∥ event: Start()⟩ ∥ index: 1 ∥ ",
        "expected: ⟨state: Sending() ∥ outcome: Ok(None)⟩ ∥ ",
        "actual: ⟨state: Sending() ∥ outcome: Ok(Some([Send(), Watch()]))⟩⟩)"
    );
    assert_eq!(
        run("counterexample"),
        format!("⟨result: ⟨events: [Start(), Start()] ∥ mismatch: {witness}⟩⟩")
    );
    assert_eq!(run("replayCounterexample"), format!("⟨result: {witness}⟩"));
    assert_eq!(run("reductionCheck"), "⟨result: true⟩");
}

#[test]
fn replay_reports_ordered_commands_rejection_and_state_differences() {
    assert_eq!(run("differenceCheck"), "⟨result: true⟩");
}

#[test]
fn segmented_batches_and_prefix_edits_match_sequential_snapshots() {
    let output = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args(["run", "examples/machine-batch.tes"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8(output.stdout).unwrap().trim(),
        "⟨result: true⟩"
    );
}

#[test]
fn batch_and_prefix_edits_report_the_same_first_failure_as_sequential_scans() {
    for (sequential, segmented, input, operation) in [
        (
            "sequentialBatch",
            "batch",
            "[[[],[9223372036854775807,1,-1],[-1]]]",
            "add",
        ),
        (
            "sequentialBatch",
            "batch",
            "[[[],[-1,9223372036854775807,1],[9223372036854775807,1]]]",
            "quotient",
        ),
        (
            "sequentialEdits",
            "edits",
            "[[1],[[],[9223372036854775806,1,-1],[-1]]]",
            "add",
        ),
        (
            "sequentialEdits",
            "edits",
            "[[1],[[],[-1],[9223372036854775807]]]",
            "quotient",
        ),
        (
            "sequentialEdits",
            "edits",
            "[[1,-1],[[9223372036854775807]]]",
            "quotient",
        ),
    ] {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        file.write_all(input.as_bytes()).unwrap();
        let failure = |entry| {
            let output = Command::new(env!("CARGO_BIN_EXE_tessera"))
                .current_dir(env!("CARGO_MANIFEST_DIR"))
                .args(["run", "tests/fixtures/machine/batch-failures.tes"])
                .arg(file.path())
                .args(["--only", entry, "--json"])
                .output()
                .unwrap();
            assert!(!output.status.success(), "{entry}: {input}");
            serde_json::from_slice::<serde_json::Value>(&output.stderr)
                .unwrap_or_else(|_| panic!("{entry}: {}", String::from_utf8_lossy(&output.stderr)))
        };
        let expected = failure(sequential);
        let actual = failure(segmented);
        assert_eq!(actual["class"], "arithmetic", "{actual}");
        assert_eq!(actual["operation"], operation, "{actual}");
        assert_eq!(actual["class"], expected["class"]);
        assert_eq!(actual["operation"], expected["operation"]);
        assert_eq!(actual["declaration"], expected["declaration"]);
    }
}

#[test]
fn cached_and_parallel_histories_reject_effectful_transitions() {
    for entry in ["main", "batch"] {
        let output = Command::new(env!("CARGO_BIN_EXE_tessera"))
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .args([
                "run",
                "tests/fixtures/backends/machine-effectful-prefix.tes",
                "--only",
                entry,
            ])
            .output()
            .unwrap();
        assert!(!output.status.success(), "{entry}");
        assert!(output.stdout.is_empty(), "{entry}");
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(error.contains("parMap callback must be pure"), "{error}");
        assert!(error.contains("io.stdout"), "{error}");
    }
}
