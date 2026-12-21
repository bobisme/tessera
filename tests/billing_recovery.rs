use std::process::{Command, Stdio};

const SCENARIOS: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/examples/packages/billing-recovery/src/scenarios.tes"
);

fn passes(scenario: &str) {
    let output = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .args(["run", SCENARIOS, "-", "--only", scenario])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{scenario}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8(output.stdout).unwrap().trim(),
        "⟨result: true⟩",
        "{scenario}"
    );
}

#[test]
fn recovers_committed_intents_and_resolves_unknown_results() {
    for scenario in [
        "intentBeforeDispatch",
        "attemptBeforeDispatch",
        "reconcileRemoteSuccess",
        "restartDuringLookup",
        "timeoutWithoutRestart",
        "retryWithStableKey",
        "decline",
    ] {
        passes(scenario);
    }
}

#[test]
fn ambiguous_unkeyed_charge_cannot_be_sent_again() {
    passes("blockUnsafeRetry");
    passes("blindRetryCounterexample");
}

#[test]
fn ignores_replies_from_other_attempts_and_reuses_committed_results() {
    passes("ignoreStaleAndDuplicateReplies");
    passes("preservePendingDispatch");
}
