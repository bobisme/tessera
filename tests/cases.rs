use serde_json::Value;
use std::{fs, path::Path, process::Command};

const PREFIX: &str = include_str!("fixtures/cases/prefix.tes");
const PREFIX_ORIGINAL: &str = include_str!("fixtures/cases/prefix-original.json");

fn cli(root: &Path, args: &[&str]) -> Result<String, String> {
    let output = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .current_dir(root)
        .arg("case")
        .args(args)
        .output()
        .unwrap();
    if output.status.success() {
        Ok(String::from_utf8(output.stdout).unwrap())
    } else {
        assert!(output.stdout.is_empty());
        Err(String::from_utf8(output.stderr).unwrap())
    }
}

fn record(root: &Path, source: &str, draw: &str) -> Value {
    let json = cli(root, &["generate", source, "--public", "--draw", draw]).unwrap();
    serde_json::from_str(&json).unwrap()
}

fn replay(root: &Path, source: &str, case: &Value) -> Result<String, String> {
    fs::write(root.join("case.json"), case.to_string()).unwrap();
    cli(root, &["replay", source, "case.json", "--public"])
}

#[test]
fn replay_sites_use_original_lines_after_linking() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(
        root.join("helper.tes"),
        "# header\n\nprefix(xs) ← xs → take(3)\n\nmain(xs) ← prefix(xs)\n",
    )
    .unwrap();
    let case = record(root, "helper.tes", "1");
    assert_eq!(case["expected_failure"]["declaration"]["line"], 3);
    assert_eq!(case["expected_failure"]["call"]["line"], 5);
    replay(root, "helper.tes", &case).unwrap();
}

#[test]
fn original_and_minimized_replay_in_separate_processes() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("prefix.tes"), PREFIX).unwrap();
    let original = record(root, "prefix.tes", "1");
    assert_eq!(
        original,
        serde_json::from_str::<Value>(PREFIX_ORIGINAL).unwrap()
    );
    fs::write(root.join("original.json"), PREFIX_ORIGINAL).unwrap();
    let minimized = cli(root, &["shrink", "prefix.tes", "original.json", "--public"]).unwrap();
    let minimized: Value = serde_json::from_str(&minimized).unwrap();

    assert_eq!(original["provenance"]["kind"], "original");
    assert_eq!(minimized["provenance"]["kind"], "minimized");
    assert_eq!(minimized["provenance"]["original_input"], original["input"]);
    assert_eq!(minimized["input"]["values"], serde_json::json!([]));
    assert_eq!(original["expected_failure"], minimized["expected_failure"]);

    let relocated = "relocated.tes";
    fs::rename(root.join("prefix.tes"), root.join(relocated)).unwrap();
    assert!(
        replay(root, relocated, &original)
            .unwrap()
            .contains("original input")
    );
    assert!(
        replay(root, relocated, &minimized)
            .unwrap()
            .contains("original and minimized inputs")
    );
    fs::write(root.join(relocated), format!("{PREFIX}# Comment edit\n")).unwrap();
    assert!(
        replay(root, relocated, &minimized)
            .unwrap_err()
            .contains("snapshot")
    );
}

#[test]
fn replay_validates_identity_and_preserves_both_failures() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("prefix.tes"), PREFIX).unwrap();
    fs::write(
        root.join("distinct.tes"),
        "main(xs)\n  spec\n    ensures result distinct\n  ← xs\n",
    )
    .unwrap();
    let original = record(root, "prefix.tes", "1");
    let repeated = record(root, "distinct.tes", "42");

    let mut mismatch = original.clone();
    mismatch["expected_failure"] = repeated["expected_failure"].clone();
    assert!(
        replay(root, "prefix.tes", &mismatch)
            .unwrap_err()
            .contains("failure did not reproduce")
    );

    let mut forged = repeated.clone();
    forged["input"]["values"] = serde_json::json!([i64::MAX]);
    forged["provenance"]["kind"] = "minimized".into();
    forged["provenance"]["original_input"] = repeated["input"].clone();
    assert!(
        replay(root, "distinct.tes", &forged)
            .unwrap_err()
            .contains("minimized failure did not reproduce")
    );

    forged["provenance"]["draw"] = 1.into();
    assert!(
        replay(root, "distinct.tes", &forged)
            .unwrap_err()
            .contains("original generator draw")
    );

    let mut stale_entry = original;
    stale_entry["entry"] = "legacy".into();
    assert!(
        replay(root, "prefix.tes", &stale_entry)
            .unwrap_err()
            .contains("entry does not match")
    );
}

#[test]
fn shrinking_keeps_the_first_failing_operation() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(
        root.join("ordered.tes"),
        "main(xs) ←\n  ⟨first: xs → take(1)\n    second: xs → take(2)⟩\n",
    )
    .unwrap();
    let empty = record(root, "ordered.tes", "0");
    let one = record(root, "ordered.tes", "1");
    assert_ne!(empty["expected_failure"], one["expected_failure"]);
    fs::write(root.join("one.json"), one.to_string()).unwrap();
    let result = cli(root, &["shrink", "ordered.tes", "one.json", "--public"]);
    assert!(result.unwrap_err().contains("no smaller case found"));
}

#[test]
fn cases_require_opt_in_and_reject_unrecognized_or_private_data() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("prefix.tes"), PREFIX).unwrap();
    assert!(
        cli(root, &["generate", "prefix.tes"])
            .unwrap_err()
            .contains("--public")
    );
    let original = record(root, "prefix.tes", "1");
    for field in ["schema_version", "generator", "bounds", "model"] {
        let (replacement, expected) = match field {
            "schema_version" => (2.into(), "unsupported case schema version"),
            "generator" => (
                serde_json::json!({"kind": "exhaustive_int_vector", "version": 2}),
                "unsupported case generator version",
            ),
            "bounds" => (
                serde_json::json!({"max_length": 5}),
                "unsupported case bounds",
            ),
            "model" => (
                serde_json::json!({"kind": "files", "version": 2}),
                "unsupported simulation model",
            ),
            _ => unreachable!(),
        };
        let mut case = original.clone();
        case[field] = replacement;
        assert!(
            replay(root, "prefix.tes", &case)
                .unwrap_err()
                .contains(expected)
        );
    }

    let marker = "data-that-must-never-echo";
    let mut private = original.clone();
    private["classification"] = "private".into();
    private["input"]["values"] = serde_json::json!([marker]);
    let error = replay(root, "prefix.tes", &private).unwrap_err();
    assert!(error.contains("invalid public case schema"));
    assert!(!error.contains(marker));

    let mut extra = original;
    extra["expected_failure"]["diagnostic"] = marker.into();
    let error = replay(root, "prefix.tes", &extra).unwrap_err();
    assert!(error.contains("invalid public case schema"));
    assert!(!error.contains(marker));
}
