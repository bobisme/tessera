#![cfg(unix)]

use std::{fs, os::unix::fs::PermissionsExt, path::Path, process::Command};

const FIXTURE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/replay/text-files.json"
);
const F17: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/replay/f17.json"
);

#[test]
fn f17_reexecutes_all_seven_transitions_and_keeps_host_configuration() {
    let directory = tempfile::tempdir().unwrap();
    let host_config = directory.path().join("config.txt");
    fs::write(&host_config, "host configuration").unwrap();
    let tessera = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_tessera"))
            .current_dir(directory.path())
            .args(args)
            .output()
            .unwrap()
    };
    let capture = tessera(&["replay", "record", F17, "f17.replay"]);
    assert!(capture.status.success(), "{capture:?}");
    let artifact: serde_json::Value =
        serde_json::from_slice(&fs::read(directory.path().join("f17.replay")).unwrap()).unwrap();
    let records = artifact["records"].as_array().unwrap();
    let event = |index: usize| &records[index - 1]["observation"];
    assert_eq!(records.len(), 7);
    assert_eq!(event(1)["outcome"]["ok"], "version=1");
    assert_eq!(event(2)["outcome"]["handle"], 2);
    assert_eq!(event(3)["outcome"]["error"], "disk_full");
    assert_eq!(event(3)["outcome"]["written"], 0);
    assert_eq!(event(2)["state"]["files"], event(3)["state"]["files"]);
    assert_eq!(event(4)["outcome"]["error"], "disk_full");
    assert_eq!(event(5)["outcome"]["task"], 1);
    assert_eq!(event(6)["request"]["task"], 1);
    assert_eq!(event(6)["outcome"]["ok"], "");
    assert_eq!(event(7)["outcome"]["preserved"], false);
    for record in records {
        assert_eq!(record["observation"]["request"]["tick"], 0);
    }

    let strict = tessera(&["replay", "f17.replay", "--json"]);
    assert!(strict.status.success(), "{strict:?}");
    let report: serde_json::Value = serde_json::from_slice(&strict.stdout).unwrap();
    assert_eq!(report["matched"], 7);
    assert_eq!(report["failure"], "preserve_previous_after_disk_full");
    assert_eq!(report["first_destructive_event"], 2);
    assert_eq!(
        fs::read_to_string(host_config).unwrap(),
        "host configuration"
    );
}

#[test]
fn cli_captures_checks_and_reexecutes_an_isolated_entry() {
    let directory = tempfile::tempdir().unwrap();
    let recording = directory.path().join("entry.json");
    let tessera = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_tessera"))
            .current_dir(directory.path())
            .args(args)
            .output()
            .unwrap()
    };
    let path = recording.to_str().unwrap();
    fs::write(directory.path().join("data"), "host text").unwrap();
    let captured = tessera(&["replay", "record", FIXTURE, path]);
    assert!(captured.status.success(), "{captured:?}");
    assert_eq!(
        fs::metadata(&recording).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert!(
        !tessera(&["replay", "record", FIXTURE, path])
            .status
            .success()
    );
    assert!(!directory.path().join("copy").exists());

    let read_json = |args: &[&str]| {
        let output = tessera(args);
        let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        (output.status.success(), value)
    };
    let (ok, check) = read_json(&["replay", "check", path, "--json"]);
    assert!(ok);
    assert_eq!(check["eligibility"], "complete");
    assert_eq!(check["events"], 4);
    let (ok, strict) = read_json(&["replay", path, "--json"]);
    assert!(ok);
    assert_eq!(strict["mode"], "strict");
    assert_eq!(strict["matched"], 4);

    let replacement = Path::new("changed.tes");
    let bytes = fs::read(&recording).unwrap();
    let artifact: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(
        artifact["records"][0]["observation"]["outcome"]["ok"],
        "virtual text"
    );
    let source = artifact["header"]["inputs"]["source"].as_str().unwrap();
    fs::write(
        directory.path().join(replacement),
        source.replace(
            "writeText(\"copy\", text)",
            "writeText(\"copy\", \"changed\")",
        ),
    )
    .unwrap();
    let (ok, experiment) = read_json(&[
        "replay",
        path,
        "--experiment",
        replacement.to_str().unwrap(),
        "--json",
    ]);
    assert!(!ok);
    assert_eq!(experiment["mode"], "experiment");
    assert_eq!(experiment["matched"], 1);
    assert_eq!(experiment["first_divergence"]["event"], 2);
    assert_eq!(experiment["first_divergence"]["difference"], "request");
    assert!(!directory.path().join("copy").exists());
    assert_eq!(
        fs::read_to_string(directory.path().join("data")).unwrap(),
        "host text"
    );
    let text = tessera(&[
        "replay",
        path,
        "--experiment",
        replacement.to_str().unwrap(),
    ]);
    assert!(!text.status.success());
    let text = String::from_utf8(text.stdout).unwrap();
    assert!(text.contains("changed-build experiment: 1/4 events matched"));
    assert!(text.contains("First divergence at event 2 (request)"));

    fs::write(&recording, &bytes[..bytes.len() - 1]).unwrap();
    let (ok, truncated) = read_json(&["replay", path, "--json"]);
    assert!(!ok);
    assert_eq!(truncated["eligibility"], "truncated");
    assert_eq!(truncated["matched"], 0);
}
