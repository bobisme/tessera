#![cfg(unix)]

use serde_json::Value;
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::Path,
    process::{Command, Output},
};
use tessera::observe::{
    CapturePolicy, Classification, Grant, Mode,
    events::{Application, MetadataRecorder, check_trace, write_trace},
    query::Snapshot,
};

fn cli(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_tessera"))
        .current_dir(dir)
        .env("NO_COLOR", "1")
        .args(args)
        .output()
        .unwrap()
}

fn report(output: Output) -> Value {
    assert!(output.status.success(), "{:?}", output);
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn queries_keep_loss_static_inventory_and_attempt_outcomes_separate() {
    let dir = tempfile::tempdir().unwrap();
    let raw = recording(include_str!("../examples/day1.tes"), 3, vec![1, 1, 2]);
    let grant = Grant::Metadata;
    let policy = CapturePolicy::new(grant, grant, grant, grant);
    for (policy, class) in [
        (CapturePolicy::default(), Classification::Public),
        (policy, Classification::Sensitive),
        (policy, Classification::Unknown),
    ] {
        assert!(matches!(
            Snapshot::read(b"not parsed", false, policy, class),
            Err("observation withheld by policy")
        ));
    }
    let path = dir.path().join("loss");
    fs::write(&path, raw).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    let view = report(cli(dir.path(), &["trace", "query", "loss"]));
    assert_eq!(view["evidence"], "observed");
    assert_eq!(view["summary"]["application"], "failed");
    assert_eq!(view["summary"]["complete"], false);
    assert_eq!(view["summary"]["dropped"]["value"], "1");
    assert_eq!(view["attempts"].as_array().unwrap().len(), 2);
    assert!(
        view["attempts"]
            .as_array()
            .unwrap()
            .iter()
            .all(|row| { row["outcome"] == "ok" && row.get("duration").is_none() })
    );
    assert_eq!(view["static_operations"].as_array().unwrap().len(), 7);
    assert_eq!(view["static_operations"][2]["kind"], "take");
    assert!(
        !cli(
            dir.path(),
            &["trace", "query", "loss", "--salvage", "--salvage"]
        )
        .status
        .success()
    );
    let raw = fs::read_to_string(&path).unwrap();
    let truncated = &raw[..raw.find(",\"trailer\":").unwrap()];
    fs::write(
        &path,
        truncated.replacen(
            "\"kind\":\"frequencies\"",
            "\"kind\":\"untrusted_label\"",
            1,
        ),
    )
    .unwrap();
    let view = report(cli(dir.path(), &["trace", "query", "loss", "--salvage"]));
    assert_eq!(view["summary"]["application"], Value::Null);
    assert_eq!(view["summary"]["dropped"], Value::Null);
    assert_eq!(view["static_operations"][0]["kind"], Value::Null);
    assert!(!view.to_string().contains("untrusted_label"));
}

#[test]
fn export_requires_explicit_private_destination_and_preserves_prefix_loss() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let raw = recording(include_str!("../examples/day1.tes"), 3, vec![9, 9, 2]);
    let source = dir.join("private-source.json");
    fs::write(&source, &raw).unwrap();
    fs::set_permissions(&source, fs::Permissions::from_mode(0o644)).unwrap();
    let export = |flags: &[&str]| {
        let mut args = vec!["trace", "export", "private-source.json"];
        args.extend(flags);
        cli(dir, &args)
    };
    let destination = dir.join("export.json");
    assert!(!export(&["--to", "export.json"]).status.success());
    assert!(!destination.exists());
    fs::set_permissions(&source, fs::Permissions::from_mode(0o600)).unwrap();
    for flags in [
        &[][..],
        &["--to", "-"],
        &["--to", "https://example.invalid/receive"],
        &["--to", "private-source.json"],
    ] {
        let output = export(flags);
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        assert_eq!(fs::read(&source).unwrap(), raw);
    }
    symlink(&source, &destination).unwrap();
    assert!(!export(&["--to", "export.json"]).status.success());
    assert!(fs::symlink_metadata(&destination).unwrap().is_symlink());
    fs::remove_file(&destination).unwrap();
    let output = export(&["--to", "export.json"]);
    assert!(output.status.success(), "{output:?}");
    assert!(output.stdout.is_empty());
    assert_eq!(
        fs::metadata(&destination).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let payload = fs::read_to_string(&destination).unwrap();
    let artifact: Value = serde_json::from_slice(&raw).unwrap();
    for protected in [
        artifact["header"]["run"].as_str().unwrap(),
        artifact["header"]["dictionary"].as_str().unwrap(),
        "private-source",
        "frequencies",
        "integer_metadata",
    ] {
        assert!(!payload.contains(protected), "{payload}");
    }
    let export_json: Value = serde_json::from_str(&payload).unwrap();
    assert_eq!(export_json["version"], 1);
    assert_eq!(export_json["collection"]["complete"], false);
    assert_eq!(export_json["collection"]["application"], "failed");
    assert_eq!(export_json["collection"]["loss"][0]["value"], "1");
    assert_eq!(export_json["counters"]["observed_attempts"]["value"], "2");
    assert_eq!(export_json["spans"], serde_json::json!([]));

    let prefix = std::str::from_utf8(&raw).unwrap();
    fs::write(&source, prefix.split_once(",\"trailer\":").unwrap().0).unwrap();
    let salvaged = dir.join("prefix.json");
    assert!(!export(&["--to", "prefix.json"]).status.success());
    assert!(!salvaged.exists());
    assert!(
        export(&["--to", "prefix.json", "--salvage"])
            .status
            .success()
    );
    let export_json: Value = serde_json::from_slice(&fs::read(salvaged).unwrap()).unwrap();
    assert_eq!(export_json["collection"]["complete"], false);
    assert_eq!(export_json["collection"]["application"], Value::Null);
    assert_eq!(export_json["collection"]["loss"], Value::Null);
}

#[test]
fn explain_links_only_granted_failures_and_labels_explicit_reconstruction() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let source = "# original\nf(xs) ← xs → take(2)\n";
    fs::write(dir.join("private.tes"), source).unwrap();
    fs::write(dir.join("private.in"), "2389121783").unwrap();
    let explain = |extra: &[&str]| {
        let mut args = vec!["explain", "--run", "private.tes", "private.in", "--json"];
        args.extend(extra);
        let output = cli(dir, &args);
        assert!(!output.status.success());
        assert!(output.stderr.is_empty(), "{output:?}");
        let raw = String::from_utf8(output.stdout).unwrap();
        for secret in ["2389121783", "private.in", "# original", "requires length"] {
            assert!(!raw.contains(secret), "{raw}");
        }
        serde_json::from_str::<Value>(&raw).unwrap()
    };
    let metadata = explain(&[]);
    assert_eq!(metadata["observed"]["summary"]["application"], "failed");
    assert_eq!(metadata["observed"]["attempts"][0]["outcome"], "bounds");
    assert_eq!(
        metadata["observed"]["attempts"][0]["sources"],
        serde_json::json!([])
    );
    assert!(!metadata.to_string().contains("private.tes"));
    assert!(metadata["reconstructed"].is_null());

    let linked = explain(&["--source", "--reconstruct"]);
    let failure = &linked["observed"]["attempts"][0]["sources"][0];
    assert_eq!(failure["path"], "private.tes");
    assert_eq!(failure["location"]["line"], 1);
    let bytes = &failure["location"]["bytes"];
    let boundary = |name: &str| bytes[name].as_u64().unwrap() as usize;
    assert_eq!(&source[boundary("start")..boundary("end")], "take(2)");
    assert_eq!(linked["reconstructed"]["evidence"], "reconstructed");
    assert_eq!(linked["reconstructed"]["mode"], "reference");
    assert_ne!(linked["observed"]["run"], linked["reconstructed"]["run"]);
    assert_ne!(
        linked["observed"]["dictionary"],
        linked["reconstructed"]["dictionary"]
    );
}

#[test]
fn typed_std_observe_queries_the_authorized_projection() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let bytes = recording(include_str!("../examples/day1.tes"), 30, vec![1, 1, 2]);
    fs::write(dir.join("trace.json"), bytes).unwrap();
    fs::set_permissions(dir.join("trace.json"), fs::Permissions::from_mode(0o600)).unwrap();
    let projection = cli(dir, &["trace", "query", "trace.json", "--tessera"]);
    assert!(projection.status.success(), "{projection:?}");
    fs::write(dir.join("input.json"), projection.stdout).unwrap();
    fs::write(
        dir.join("query.tes"),
        include_str!("../examples/trace-query.tes"),
    )
    .unwrap();
    let output = cli(dir, &["run", "query.tes", "input.json"]);
    assert!(output.status.success(), "{output:?}");
    let output = String::from_utf8(output.stdout).unwrap();
    assert!(output.contains("failures: 1"), "{output}");
    assert!(output.contains("sealed: true"), "{output}");
    assert!(output.contains("status: \"failed\""), "{output}");
}

#[test]
fn explain_rejects_effectful_programs_before_input_and_reconstruction() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    fs::write(
        dir.join("effect.tes"),
        "use std.io (printOrFail as print)\nmain(text: String) → Unit ← print(text)\n",
    )
    .unwrap();
    let output = cli(
        dir,
        &[
            "explain",
            "--run",
            "effect.tes",
            "absent-input",
            "--reconstruct",
        ],
    );
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    let error = String::from_utf8(output.stderr).unwrap();
    assert!(error.contains("dictionary"), "{error}");
    assert!(!error.contains("absent-input"), "{error}");
}

#[test]
fn traced_run_preserves_output_failure_and_privacy() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    fs::write(
        dir.join("private-source.tes"),
        include_str!("../examples/day1.tes"),
    )
    .unwrap();
    let run = |args: &[&str]| {
        let mut base = vec!["run", "private-source.tes", "private-input.txt"];
        base.extend(args);
        cli(dir, &base)
    };

    fs::write(dir.join("private-input.txt"), "1 2 3").unwrap();
    let ordinary = run(&[]);
    assert!(ordinary.status.success());
    assert_eq!(fs::read_dir(dir).unwrap().count(), 2);
    let traced = run(&["--trace-out", "success.json"]);
    assert_eq!(traced.status, ordinary.status);
    assert_eq!(traced.stdout, ordinary.stdout);
    assert_eq!(traced.stderr, ordinary.stderr);
    let result = report(cli(dir, &["trace", "check", "success.json"]));
    assert_eq!(result["complete"], true);
    assert_eq!(result["application"], "ok");
    assert_eq!(result["observed_attempts"]["value"], "7");
    let success = fs::read(dir.join("success.json")).unwrap();
    let payload: Value = serde_json::from_slice(&success).unwrap();
    assert_eq!(payload["dictionary"]["specialization"]["mode"], "optimized");
    assert!(
        payload["dictionary"]["work"]
            .as_array()
            .unwrap()
            .iter()
            .any(|work| { work["kind"] == "stable_frequency_prefix" && work["selected"] == true })
    );
    assert_eq!(
        fs::metadata(dir.join("success.json"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );

    fs::write(dir.join("private-input.txt"), "743812976456 743812976456 1").unwrap();
    let ordinary = run(&["--json"]);
    assert!(!ordinary.status.success());
    let traced = run(&["--json", "--trace-out", "failure.json"]);
    assert_eq!(traced.status, ordinary.status);
    assert_eq!(traced.stdout, ordinary.stdout);
    assert_eq!(traced.stderr, ordinary.stderr);
    let raw = fs::read_to_string(dir.join("failure.json")).unwrap();
    for withheld in [
        "743812976456",
        "private-input",
        "private-source",
        "requires length",
        "KeysByCount",
        "most",
        "least",
    ] {
        assert!(!raw.contains(withheld), "trace disclosed {withheld}");
    }
    let result = report(cli(dir, &["trace", "check", "failure.json"]));
    assert_eq!(result["complete"], true);
    assert_eq!(result["application"], "failed");
    assert_eq!(result["observed_attempts"]["value"], "3");
}

#[test]
fn unsupported_modes_and_failed_sinks_do_not_replace_results() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    fs::write(dir.join("graph.tes"), include_str!("../examples/day1.tes")).unwrap();
    fs::write(
        dir.join("composite.tes"),
        include_str!("../examples/matmul.tes"),
    )
    .unwrap();
    for args in [
        [
            "inspect",
            "graph.tes",
            "no-input",
            "--trace-out",
            "trace.json",
        ]
        .as_slice(),
        [
            "run",
            "graph.tes",
            "no-input",
            "--dims",
            "n=1",
            "--trace-out",
            "trace.json",
        ]
        .as_slice(),
        [
            "run",
            "composite.tes",
            "no-input",
            "--trace-out",
            "trace.json",
        ]
        .as_slice(),
    ] {
        let output = cli(dir, args);
        assert!(!output.status.success());
        let error = String::from_utf8(output.stderr).unwrap();
        assert!(error.contains("--trace-out"), "{error}");
        assert!(!error.contains("no-input"), "{error}");
        assert!(!dir.join("trace.json").exists());
    }

    fs::write(dir.join("data"), "1 2 3").unwrap();
    let ordinary = cli(dir, &["run", "graph.tes", "data"]);
    let sink_failure = cli(dir, &["run", "graph.tes", "data", "--trace-out", "data"]);
    assert!(ordinary.status.success());
    assert_eq!(sink_failure.status, ordinary.status);
    assert_eq!(sink_failure.stdout, ordinary.stdout);
    assert_eq!(sink_failure.stderr, b"trace: cannot publish artifact\n");
    assert_eq!(fs::read(dir.join("data")).unwrap(), b"1 2 3");
    assert_eq!(fs::read_dir(dir).unwrap().count(), 3);

    fs::write(dir.join("data"), "1 1 2").unwrap();
    let ordinary = cli(dir, &["run", "graph.tes", "data"]);
    let traced = cli(
        dir,
        &["run", "graph.tes", "data", "--trace-out", "missing/out"],
    );
    assert!(!ordinary.status.success());
    assert_eq!(traced.status, ordinary.status);
    assert_eq!(traced.stdout, ordinary.stdout);
    assert_eq!(
        traced
            .stderr
            .strip_suffix(b"trace: cannot publish artifact\n"),
        Some(ordinary.stderr.as_slice())
    );
    let ordinary = cli(dir, &["run", "graph.tes", "data", "--json"]);
    let traced = cli(
        dir,
        &[
            "run",
            "graph.tes",
            "data",
            "--json",
            "--trace-out",
            "missing/out",
        ],
    );
    assert_eq!(traced.status, ordinary.status);
    assert_eq!(traced.stderr, ordinary.stderr);
}

fn recording(source: &str, capacity: usize, input: Vec<i64>) -> Vec<u8> {
    let graph = tessera::parse(source).unwrap();
    let grant = Grant::Metadata;
    let recorder = MetadataRecorder::new(
        &graph,
        Mode::Optimized,
        CapturePolicy::new(grant, grant, grant, grant),
        Classification::Public,
        capacity,
    )
    .unwrap();
    let (_, recording) = recorder.run_with(input, ToString::to_string);
    let mut bytes = Vec::new();
    write_trace(&mut bytes, &recording).unwrap();
    bytes
}

#[test]
fn reader_checks_permissions_and_requires_explicit_salvage() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let bytes = recording(include_str!("../examples/day1.tes"), 64, vec![1, 1, 2]);
    let path = dir.join("trace.json");
    fs::write(&path, &bytes).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(!cli(dir, &["trace", "check", "trace.json"]).status.success());
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    symlink(&path, dir.join("link")).unwrap();
    assert!(
        !cli(dir, &["trace", "check", "link", "--salvage"])
            .status
            .success()
    );
    assert!(!cli(dir, &["trace", "check", "."]).status.success());

    let raw = std::str::from_utf8(&bytes).unwrap();
    let trailer = raw.find(",\"trailer\":").unwrap();
    for partial in [
        &raw[..trailer + 13],
        &raw[..raw.len() - 1],
        &format!("{}}}", &raw[..trailer]),
    ] {
        fs::write(&path, partial).unwrap();
        assert!(!cli(dir, &["trace", "check", "trace.json"]).status.success());
        let result = report(cli(dir, &["trace", "check", "trace.json", "--salvage"]));
        assert_eq!(result["complete"], false);
        assert_eq!(result["application"], Value::Null);
        assert_eq!(result["dropped"], Value::Null);
        assert_eq!(result["observed_attempts"]["value"], "3");
    }
    let events = raw.find("\"events\":[").unwrap() + "\"events\":[".len();
    for cut in events..raw.len() {
        let report = check_trace(&bytes[..cut], true).unwrap_or_else(|err| panic!("{cut}: {err}"));
        assert!(!report.complete);
        assert!(report.application.is_none() && report.dropped.is_none());
    }
    assert!(check_trace(&bytes[..events / 2], true).is_err());
    for malformed in [
        raw.replacen("\"version\":1", "\"version\":2", 1),
        raw.replacen("\"sequence\":\"2\"", "\"sequence\":\"3\"", 1),
        raw.replacen("\"output\":1", "\"output\":999", 1),
        raw.replacen("\"kind\":\"interpret\"", "\"kind\":\"partition_rank\"", 1),
        raw.replacen("\"application\":\"failed\"", "\"application\":\"ok\"", 1),
        format!("{raw} garbage"),
    ] {
        assert!(
            check_trace(malformed.as_bytes(), true).is_err(),
            "{malformed}"
        );
    }
}

#[test]
fn buffer_loss_and_checked_contracts_have_independent_termination() {
    let source = "requires input nonempty\n\
                  requires input length ≥ 2\n\
                  ensures result length = input\n\
                  ensures result nondecreasing\n\
                  ensures result nonempty\n\
                  f(xs) ← xs → reverse\n";
    for (input, capacity, ok, complete, attempts, dropped) in [
        (vec![2, 1], 0, true, false, 0, 7),
        (vec![1], 1, false, false, 1, 2),
        (vec![1], 64, false, true, 2, 0),
        (vec![1, 2], 64, false, true, 5, 0),
        (vec![2, 1], 64, true, true, 6, 0),
    ] {
        let result = check_trace(&recording(source, capacity, input), false).unwrap();
        assert_eq!(result.complete, complete);
        assert_eq!(result.observed_attempts.value, attempts);
        assert_eq!(result.dropped.unwrap().value, dropped);
        assert!(matches!(
            (ok, result.application),
            (true, Some(Application::Ok)) | (false, Some(Application::Failed))
        ));
    }
}
