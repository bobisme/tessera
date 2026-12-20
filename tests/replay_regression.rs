#![cfg(unix)]

use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

fn tessera(directory: &Path, args: &[&str]) -> (bool, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .current_dir(directory)
        .args(args)
        .output()
        .unwrap();
    (
        output.status.success(),
        String::from_utf8(output.stdout).unwrap(),
    )
}

#[test]
fn verifies_the_synthetic_diff_and_requires_a_matching_review_before_writing() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    let mut fixture: Value =
        serde_json::from_str(include_str!("fixtures/replay/f17.json")).unwrap();
    fixture["inputs"]["initial"]["environment"]["INCIDENT"] = json!("private incident sentinel");
    let affected = include_str!("fixtures/replay/regression-affected.tes");
    let repaired = include_str!("fixtures/replay/regression-repaired.tes");
    let approval = include_str!("fixtures/replay/regression-oracle.json");
    fs::write(path.join("fixture.json"), fixture.to_string()).unwrap();
    fs::write(path.join("affected.tes"), affected).unwrap();
    fs::write(path.join("repaired.tes"), repaired).unwrap();
    fs::write(path.join("oracle.json"), approval).unwrap();
    assert!(tessera(path, &["replay", "record", "fixture.json", "incident"]).0);
    let original = fs::read(path.join("incident")).unwrap();
    let propose = |options: &[&str]| {
        let args = [
            "replay",
            "propose",
            "incident",
            "affected.tes",
            "repaired.tes",
        ];
        tessera(path, &[&args[..], options, &["--json"]].concat())
    };
    let (ok, refusal) = propose(&[]);
    assert!(!ok && refusal.contains("missing_oracle"), "{refusal}");

    let mut sampled: Value = serde_json::from_slice(&original).unwrap();
    sampled["capture"] = json!("sampled");
    fs::write(path.join("incident"), sampled.to_string()).unwrap();
    let (ok, refusal) = propose(&["--oracle", "oracle.json"]);
    assert!(
        !ok && refusal.contains("insufficient_recording"),
        "{refusal}"
    );
    fs::write(path.join("incident"), &original).unwrap();

    fs::write(
        path.join("oracle.json"),
        approval.replace("synthetic", "private"),
    )
    .unwrap();
    let (ok, refusal) = propose(&["--oracle", "oracle.json"]);
    assert!(!ok && refusal.contains("private_fixture"), "{refusal}");

    fs::write(path.join("oracle.json"), approval).unwrap();
    fs::write(
        path.join("repaired.tes"),
        include_str!("fixtures/replay/regression-noop.tes"),
    )
    .unwrap();
    let (ok, refusal) = propose(&["--oracle", "oracle.json"]);
    assert!(
        !ok && refusal.contains("replacement_does_not_succeed"),
        "{refusal}"
    );

    fs::write(path.join("repaired.tes"), repaired).unwrap();
    let (ok, proposal) = propose(&["--oracle", "oracle.json"]);
    assert!(ok, "{proposal}");
    assert!(!proposal.contains("private incident sentinel"));
    let proposal: Value = serde_json::from_str(&proposal).unwrap();
    let review_id = proposal["review_id"].as_str().unwrap();
    let diff = proposal["diff"].as_str().unwrap();
    assert!(diff.contains("+    saved = Err(DiskFull)"));
    assert!(diff.contains("+sim \"successful update replaces the saved config\""));
    assert!(!path.join("accepted.tes").exists());
    let apply = || {
        tessera(
            path,
            &[
                "replay",
                "apply",
                "incident",
                "affected.tes",
                "repaired.tes",
                "accepted.tes",
                "--oracle",
                "oracle.json",
                "--review",
                review_id,
                "--json",
            ],
        )
    };
    fs::write(path.join("repaired.tes"), format!("{repaired}\n")).unwrap();
    let (ok, refusal) = apply();
    assert!(!ok && refusal.contains("snapshot_mismatch"), "{refusal}");
    assert!(!path.join("accepted.tes").exists());
    fs::write(path.join("repaired.tes"), repaired).unwrap();
    let (ok, applied) = apply();
    assert!(ok, "{applied}");
    assert!(
        tessera(path, &["sim", "accepted.tes", "--json"]).0,
        "reviewed source must work at the native simulation entry point"
    );
    assert!(
        !apply().0,
        "an existing destination must not be overwritten"
    );
    assert_eq!(fs::read(path.join("incident")).unwrap(), original);
}
