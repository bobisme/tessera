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
const FILES_V2: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/replay/files-v2.json"
);

#[test]
fn exact_replay_reproduces_the_files_v2_crash_and_recovery() {
    let directory = tempfile::tempdir().unwrap();
    let checkpoint = directory.path().join("checkpoint");
    fs::write(&checkpoint, "host checkpoint").unwrap();
    let tessera = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_tessera"))
            .current_dir(directory.path())
            .args(args)
            .output()
            .unwrap()
    };
    let capture = tessera(&["replay", "record", FILES_V2, "checkpoint.replay"]);
    assert!(capture.status.success(), "{capture:?}");
    let artifact: serde_json::Value =
        serde_json::from_slice(&fs::read(directory.path().join("checkpoint.replay")).unwrap())
            .unwrap();
    let records = artifact["records"].as_array().unwrap();
    assert_eq!(records.len(), 3);
    let event = |index: usize| &records[index]["observation"];
    assert!(
        event(0)["request"]["site"]
            .as_str()
            .unwrap()
            .starts_with("fs.replace_atomic#")
    );
    assert_eq!(event(1)["request"]["site"], "process.power_loss");
    assert_eq!(event(1)["request"]["task"], 0);
    assert_eq!(event(1)["state"]["task"], 1);
    assert_ne!(event(0)["state"]["files"], event(1)["state"]["files"]);
    assert_eq!(event(2)["request"]["site"], "entry.crash");
    assert_eq!(event(2)["outcome"]["crashed"]["point"], "after_rename");
    let strict = tessera(&["replay", "checkpoint.replay", "--json"]);
    assert!(strict.status.success(), "{strict:?}");
    let report: serde_json::Value = serde_json::from_slice(&strict.stdout).unwrap();
    assert_eq!(report["matched"], 3);
    // Both F17 and files/2 use object-valued choices. A replacement script
    // cannot supply F17's preservation oracle.
    let reduction = tessera(&[
        "replay",
        "minimize",
        "checkpoint.replay",
        "smaller",
        "--json",
    ]);
    assert!(!reduction.status.success());
    let refusal = String::from_utf8(reduction.stdout).unwrap();
    assert!(refusal.contains("unsupported_obligation"), "{refusal}");
    assert!(!directory.path().join("smaller").exists());
    assert_eq!(fs::read_to_string(checkpoint).unwrap(), "host checkpoint");
}

#[test]
fn exact_scalar_recording_refuses_task_scopes_without_provider_effects() {
    let directory = tempfile::tempdir().unwrap();
    let mut spec: serde_json::Value = serde_json::from_slice(&fs::read(FIXTURE).unwrap()).unwrap();
    spec["inputs"]["source"] = serde_json::json!(
        "use std.task as task\nrun(unit) : Unit → Int ← 17\nmain() : () → Int ← task.scope(run)\n"
    );
    spec["inputs"]["input"] = serde_json::json!("");
    fs::write(
        directory.path().join("task.json"),
        serde_json::to_vec(&spec).unwrap(),
    )
    .unwrap();
    let rejected = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .current_dir(directory.path())
        .args(["replay", "record", "task.json", "task.replay"])
        .output()
        .unwrap();
    assert!(!rejected.status.success(), "{rejected:?}");
    assert!(
        String::from_utf8_lossy(&rejected.stderr).contains("incompatible"),
        "{rejected:?}"
    );
    assert!(!directory.path().join("task.replay").exists());
}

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
