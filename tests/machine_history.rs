use std::process::Command;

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
