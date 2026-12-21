use serde_json::Value;
use std::process::{Command, Output};

const ORDER: &str = "examples/order-machine.tes";

fn tessera(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_tessera"))
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args(args)
        .output()
        .unwrap()
}

fn run_order(entry: &str) -> String {
    let output = tessera(&["run", ORDER, "--only", entry]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

#[test]
fn order_machine_runs_and_checks_histories() {
    assert_eq!(
        run_order("main"),
        concat!(
            "⟨result: [⟨state: Authorized(7) ∥ outcome: Ok(Some([]))⟩, ",
            "⟨state: Shipping(7) ∥ outcome: Ok(Some([Dispatch(7)]))⟩, ",
            "⟨state: Shipping(7) ∥ outcome: Ok(None)⟩, ",
            "⟨state: Shipped(\"track-7\") ∥ outcome: Ok(Some([]))⟩]⟩"
        )
    );
    assert_eq!(run_order("replayCheck"), "⟨result: true⟩");
    assert_eq!(
        run_order("cancelledHistory"),
        concat!(
            "⟨result: [⟨state: Pending() ∥ outcome: Err(UnexpectedEvent())⟩, ",
            "⟨state: Cancelled() ∥ outcome: Ok(Some([]))⟩, ",
            "⟨state: Cancelled() ∥ outcome: Err(AlreadyTerminal())⟩, ",
            "⟨state: Cancelled() ∥ outcome: Ok(None)⟩]⟩"
        )
    );
}

#[test]
fn a_pure_machine_entry_rejects_an_effectful_callback() {
    let output = tessera(&["type", "tests/fixtures/backends/effectful-machine.tes"]);
    assert!(!output.status.success(), "{output:?}");
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stderr.contains("effects bound for 'main'"), "{stderr}");
    assert!(stderr.contains("io.stdout"), "{stderr}");
}

fn graph(path: &str, flags: &[&str]) -> Value {
    let mut args = vec!["machine", "inspect", path];
    args.extend_from_slice(flags);
    let output = tessera(&args);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

fn decisions<'a>(report: &'a Value, state: &str, event: &str) -> &'a [Value] {
    report["cells"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["state"] == state && c["event"] == event)
        .unwrap()["alternatives"]
        .as_array()
        .unwrap()
}

#[test]
fn order_inspection_tracks_tag_pairs_and_source_sites() {
    let report = graph(ORDER, &[]);
    assert_eq!(report["initial_states"], serde_json::json!(["Pending"]));
    assert_eq!(report["cells"].as_array().unwrap().len(), 20);
    assert!(
        report["diagnostics"].as_array().unwrap().is_empty(),
        "{report}"
    );
    let accepted = decisions(&report, "Pending", "Authorize");
    assert_eq!(accepted.len(), 1);
    assert_eq!(accepted[0]["destination"], "Authorized");
    assert_eq!(accepted[0]["destination_site"]["line"], 22);
    assert_eq!(accepted[0]["site"]["line"], 32);
    assert_eq!(accepted[0]["arms"][0]["line"], 22);
    assert_eq!(
        decisions(&report, "Cancelled", "Authorize")[0]["kind"],
        "reject"
    );
    let duplicate = decisions(&report, "Shipped", "Dispatched");
    assert_eq!(
        duplicate
            .iter()
            .map(|d| d["kind"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["ignore", "reject"]
    );
    assert!(
        duplicate
            .iter()
            .all(|d| !d["uncertain"].as_array().unwrap().is_empty())
    );
}

#[test]
fn http_inspection_follows_nested_matches_and_helpers() {
    let report = graph(
        "examples/packages/http-service/src/service.tes",
        &["--initial", "open", "--event-field", "event"],
    );
    assert_eq!(report["initial_states"], serde_json::json!(["Running"]));
    assert_eq!(report["cells"].as_array().unwrap().len(), 16);
    assert_eq!(
        decisions(&report, "Stopped", "Arrived")[0]["kind"],
        "reject"
    );
    assert_eq!(decisions(&report, "Stopped", "Tick")[0]["kind"], "ignore");
    assert!(
        decisions(&report, "Running", "Tick")
            .iter()
            .any(|d| d["destination"] == "Stopped")
    );
}

#[test]
fn reports_guarded_overlap_dead_end_and_unreachable_state() {
    let path = "tests/fixtures/machine/coverage.tes";
    let report = graph(path, &[]);
    let diagnostics = report["diagnostics"].as_array().unwrap();
    let has = |code: &str, message: &str| {
        diagnostics
            .iter()
            .any(|d| d["code"] == code && d["message"].as_str().unwrap().contains(message))
    };
    assert!(has("guarded_overlap", "overlap"), "{diagnostics:#?}");
    assert!(has("pattern_overlap", "overlap"), "{diagnostics:#?}");
    assert!(has("nonterminal_dead_end", "Stalled"));
    assert!(has("unknown_terminal", "Payload"));
    assert!(has("unreachable_state", "Orphan"));
    assert!(
        decisions(&report, "Ready", "Finish")
            .iter()
            .all(|d| d["kind"] == "reject")
    );

    let report = graph(path, &["--step", "stepUnknown"]);
    let diagnostics = report["diagnostics"].as_array().unwrap();
    assert!(
        diagnostics
            .iter()
            .any(|d| d["code"] == "unknown_transition")
    );
    assert!(diagnostics.iter().all(|d| d["code"] != "unreachable_state"));
    let unknown = decisions(&report, "Payload", "Probe");
    assert_eq!(unknown[0]["kind"], "accept");
    assert!(unknown[0]["destination"].is_null());
    let run = tessera(&["run", path]);
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert!(String::from_utf8_lossy(&run.stdout).contains("Done()"));
}

#[test]
fn inspection_rejects_effectful_steps_and_requires_model_declarations() {
    let effectful = tessera(&[
        "machine",
        "inspect",
        "tests/fixtures/machine/coverage.tes",
        "--step",
        "stepEffect",
    ]);
    assert!(!effectful.status.success());
    let error = String::from_utf8(effectful.stderr).unwrap();
    assert!(
        error.contains("must be pure") && error.contains("io.stdout"),
        "{error}"
    );
    let missing = tessera(&["machine", "inspect", ORDER, "--terminal", "missing"]);
    assert!(!missing.status.success());
    let error = String::from_utf8(missing.stderr).unwrap();
    assert!(
        error.contains("no local machine definition 'missing'"),
        "{error}"
    );
}

#[test]
fn propagated_errors_remain_a_possible_rejection() {
    let report = graph(
        "tests/fixtures/machine/coverage.tes",
        &["--step", "stepPropagate"],
    );
    let outcomes = decisions(&report, "Payload", "Finish");
    assert!(outcomes.iter().any(|d| d["destination"] == "Done"));
    let reject = outcomes.iter().find(|d| d["kind"] == "reject").unwrap();
    assert!(!reject["uncertain"].as_array().unwrap().is_empty());
}

#[test]
fn missing_events_and_shadowed_rows_keep_compiler_source_diagnostics() {
    for (file, line, message) in [
        (
            "tests/fixtures/machine/missing.tes",
            "line 12",
            "non-exhaustive match; missing (Open, Retry)",
        ),
        (
            "tests/fixtures/machine/unreachable-arm.tes",
            "line 14",
            "unreachable match arm",
        ),
    ] {
        let output = tessera(&["machine", "inspect", file]);
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        let error = String::from_utf8(output.stderr).unwrap();
        assert!(
            error.contains(file) && error.contains(line) && error.contains(message),
            "{error}"
        );
    }
}
