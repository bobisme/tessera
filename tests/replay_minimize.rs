#![cfg(unix)]

use serde_json::{Value, json};
use std::{fs, os::unix::fs::PermissionsExt, path::Path, process::Command};

const F17: &str = include_str!("fixtures/replay/f17.json");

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
fn minimization_creates_fresh_evidence_and_keeps_the_original() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    let mut fixture: Value = serde_json::from_str(F17).unwrap();
    fixture["inputs"]["choices"]["preamble"] = json!([
        {"timer": {"source": 12, "delay": 100}},
        {"choice": {"index": 2, "alternatives": 4}}
    ]);
    fixture["inputs"]["choices"]["replacement"] = json!("version=24");
    fixture["inputs"]["choices"]["faults"]
        .as_array_mut()
        .unwrap()
        .push(json!({"operation":{"read_text":"unrelated"},"occurrence":1,"error":"not_found"}));
    fixture["inputs"]["initial"]["budgets"]["events"] = json!(15);
    fixture["inputs"]["initial"]["budgets"]["horizon"] = json!(1000);
    fs::write(path.join("fixture.json"), fixture.to_string()).unwrap();
    assert!(tessera(path, &["replay", "record", "fixture.json", "original"]).0);
    let original = fs::read(path.join("original")).unwrap();

    let args = ["replay", "minimize", "original", "minimized", "--json"];
    let (ok, report) = tessera(path, &args);
    assert!(ok, "{report}");
    let report: Value = serde_json::from_str(&report).unwrap();
    assert_eq!(report["original_events"], 10);
    assert_eq!(report["minimized_events"], 6);
    assert_eq!(report["accepted"], 5);
    assert_eq!(report["locally_minimal"], true);
    let artifact: Value =
        serde_json::from_slice(&fs::read(path.join("minimized")).unwrap()).unwrap();
    let choices = &artifact["header"]["inputs"]["choices"];
    assert_eq!(choices["diagnostic_read"], false);
    assert_eq!(choices["faults"].as_array().unwrap().len(), 1);
    assert_eq!(choices["preamble"], json!([]));
    assert_eq!(choices["replacement"], "version=0");
    assert_eq!(
        artifact["records"][0]["observation"]["request"]["site"],
        "fs.open_truncate"
    );
    assert_eq!(artifact["records"][0]["observation"]["request"]["tick"], 0);

    let (ok, strict) = tessera(path, &["replay", "minimized", "--json"]);
    assert!(ok, "{strict}");
    let strict: Value = serde_json::from_str(&strict).unwrap();
    assert_eq!(strict["failure"], "preserve_previous_after_disk_full");
    assert_eq!(strict["first_destructive_event"], 1);
    assert_eq!(
        fs::metadata(path.join("minimized"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    assert!(
        !tessera(path, &args).0,
        "evidence must never be overwritten"
    );
    assert_eq!(fs::read(path.join("original")).unwrap(), original);
}

#[test]
fn truncated_recording_cannot_produce_minimized_evidence() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    fs::write(path.join("truncated"), b"{").unwrap();
    let (ok, report) = tessera(
        path,
        &["replay", "minimize", "truncated", "minimized", "--json"],
    );
    assert!(!ok);
    assert!(report.contains("insufficient_recording"), "{report}");
    assert!(!path.join("minimized").exists());
}

#[test]
fn successful_reexecution_is_not_a_failure_to_minimize() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    let mut fixture: Value = serde_json::from_str(F17).unwrap();
    fixture["inputs"]["choices"]["faults"] = json!([]);
    fs::write(path.join("fixture.json"), fixture.to_string()).unwrap();
    assert!(tessera(path, &["replay", "record", "fixture.json", "original"]).0);
    let (ok, report) = tessera(
        path,
        &["replay", "minimize", "original", "minimized", "--json"],
    );
    assert!(!ok);
    assert!(
        report.contains("original_failure_not_reproduced"),
        "{report}"
    );
    assert!(!path.join("minimized").exists());
}
