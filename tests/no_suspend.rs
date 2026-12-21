use serde_json::Value;
use std::process::{Command, Output};

const APP: &str = "tests/fixtures/no-suspend/app.tes";
const REJECT: &str = "tests/fixtures/no-suspend/reject.tes";
const REJECT_STREAM: &str = "tests/fixtures/no-suspend/reject-stream.tes";

fn tessera(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_tessera"))
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn no_suspend_allows_pure_callback_execution_and_lazy_construction() {
    for (args, expected) in [
        (&["run", APP][..], "⟨result: 7⟩"),
        (
            &[
                "run",
                APP,
                "--only",
                "abandon",
                "--fs-root=tests/fixtures/no-suspend",
            ][..],
            "⟨result: ()⟩",
        ),
        (&["run", APP, "--only", "queueDemo"][..], "⟨result: ()⟩"),
    ] {
        let run = tessera(args);
        assert!(run.status.success(), "{run:?}");
        assert_eq!(String::from_utf8(run.stdout).unwrap().trim(), expected);
    }
    let formatted = tessera(&["fmt", "--check", APP]);
    assert!(formatted.status.success(), "{formatted:?}");
}

#[test]
fn no_suspend_witnesses_distinguish_deferred_and_immediate_calls() {
    let output = tessera(&["effects", APP, "--json"]);
    assert!(output.status.success(), "{output:?}");
    let report: Vec<Value> = serde_json::from_slice(&output.stdout).unwrap();
    let summary = |name| &report.iter().find(|item| item["name"] == name).unwrap()["effects"];
    assert_eq!(summary("main")["no_suspend"], true);
    assert_eq!(
        summary("main")["suspension"]["witnesses"],
        serde_json::json!({})
    );
    let load = &summary("load")["suspension"]["witnesses"]["fs.read"];
    let sites = load
        .as_array()
        .unwrap()
        .iter()
        .map(|step| step["site"]["text"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(sites, ["batch", "map", "tryReadText", "tryReadText"]);
    assert_eq!(summary("producer")["no_suspend"], true);
    assert!(summary("producer")["latent_stream_suspension"]["witnesses"]["fs.read"].is_array());
    assert_eq!(
        summary("closeQueue")["inferred"],
        serde_json::json!(["task.schedule"])
    );
    assert_eq!(summary("closeQueue")["no_suspend"], true);
}

#[test]
fn no_suspend_rejects_transitive_provider_calls_and_stream_pulls() {
    for (fixture, path) in [
        (REJECT, ["load at", "batch at", "map at"]),
        (REJECT_STREAM, ["takeUpTo at", "producer at", "defer at"]),
    ] {
        let output = tessera(&["run", fixture]);
        assert!(!output.status.success(), "{output:?}");
        let error = String::from_utf8(output.stderr).unwrap();
        for part in [
            "noSuspend for 'main'",
            "possible suspension (fs.read)",
            "helpers.tes",
            "tryReadText at",
        ]
        .into_iter()
        .chain(path)
        {
            assert!(error.contains(part), "{error}");
        }
    }
}

#[test]
fn no_suspend_rejects_unknown_callbacks_and_direct_scheduler_waits() {
    for (source, expected) in [
        (
            "guarded(callback)\n  noSuspend\n  ← callback(1)\n",
            "unresolved suspension: callback at",
        ),
        (
            "use std.task (yield)\nmain()\n  noSuspend\n  ← yield()\n",
            "possible suspension (task.schedule): yield at",
        ),
        (
            "missing(x) : Int → Int ← ?\nmain()\n  noSuspend\n  ← missing(1)\n",
            "unresolved suspension: missing at",
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("app.tes");
        std::fs::write(&file, source).unwrap();
        let output = tessera(&["effects", file.to_str().unwrap()]);
        assert!(!output.status.success(), "{output:?}");
        let error = String::from_utf8(output.stderr).unwrap();
        assert!(error.contains(expected), "{error}");
    }
}
