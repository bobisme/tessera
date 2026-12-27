use serde_json::Value;
use std::process::{Command, Output};

const ORDER: &str = "examples/order-machine.tes";
const DUPLICATE: &str = "tests/fixtures/machine/duplicate-shipment.tes";
const COVERAGE: &str = "tests/fixtures/machine/coverage.tes";
const TEMPORAL: &str = "tests/fixtures/machine/temporal-adequacy.tes";
const CONDITIONAL: &str = "tests/fixtures/machine/conditional-shipment.tes";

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
    machine("inspect", path, flags)
}

fn machine(command: &str, path: &str, flags: &[&str]) -> Value {
    let mut args = vec!["machine", command, path];
    args.extend_from_slice(flags);
    let output = tessera(&args);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

fn liveness(step: &str, depth: &str, steps: &str, flags: &[&str]) -> Value {
    let mut args = vec![
        "--step",
        step,
        "--fairness",
        "providerAnswers",
        "--fairness",
        "retryScheduled",
        "--max-depth",
        depth,
        "--max-steps",
        steps,
    ];
    args.extend_from_slice(flags);
    machine("liveness", CONDITIONAL, &args)["liveness"].clone()
}

#[test]
fn liveness_replays_a_nonprogress_cycle_meeting_separate_assumptions() {
    let check = liveness("step", "3", "30", &[]);
    assert_eq!(check["status"], "counterexample", "{check}");
    assert_eq!(check["conclusion"], "refuted_under_declared_fairness");
    assert_eq!(check["exhaustive_alphabet"], true);
    assert_eq!(check["attempted_steps"], 20);
    assert_eq!(check["assumptions"][0]["name"], "providerAnswers");
    assert_eq!(check["assumptions"][0]["site"]["line"], 19);
    assert_eq!(check["assumptions"][1]["name"], "retryScheduled");
    let prefix = check["witness"]["prefix"].as_array().unwrap();
    let cycle = check["witness"]["cycle"].as_array().unwrap();
    assert_eq!(prefix[0]["from"], "Ready()");
    assert_eq!(prefix[0]["commands"], serde_json::json!(["Dispatch()"]));
    assert_eq!(prefix.last().unwrap()["to"], cycle[0]["from"]);
    assert_eq!(cycle.last().unwrap()["to"], cycle[0]["from"]);
    assert!(
        cycle.iter().any(|step| step["event"] == "Reply(true)"
            && step["from"] == "Waiting(true)"
            && step["to"] == "Waiting(false)"
            && step["fairness_met"] == serde_json::json!(["providerAnswers"])
            && step["arms"][0]["line"] == 32),
        "{cycle:?}"
    );
    assert!(cycle.iter().any(|step| step["event"] == "Retry()"
        && step["from"] == "Waiting(false)"
        && step["to"] == "Waiting(true)"
        && step["fairness_met"] == serde_json::json!(["retryScheduled"])));
    assert!(!cycle.iter().any(|step| step["to"] == "ProviderLost()"));

    let replay = tessera(&["run", CONDITIONAL, "--only", "loopReplay"]);
    assert!(replay.status.success(), "{replay:?}");
    let history = String::from_utf8(replay.stdout).unwrap();
    assert_eq!(history.matches("Waiting(true)").count(), 2, "{history}");
}

#[test]
fn liveness_distinguishes_exhaustive_completion_provider_loss_and_bounds() {
    let fixed = liveness("stepFixed", "2", "10", &[]);
    assert_eq!(fixed["status"], "exhaustive", "{fixed}");
    assert_eq!(fixed["conclusion"], "terminal_on_all_modeled_executions");
    assert_eq!(fixed["attempted_steps"], 10);
    assert!(fixed["witness"].is_null());
    let replay = tessera(&["run", CONDITIONAL, "--only", "main"]);
    assert!(replay.status.success(), "{replay:?}");
    assert!(
        String::from_utf8(replay.stdout)
            .unwrap()
            .contains("Shipped()")
    );

    let loss = liveness("stepLoss", "2", "15", &[]);
    assert_eq!(loss["status"], "assumption_unmet", "{loss}");
    assert_eq!(
        loss["unmet_assumptions"],
        serde_json::json!(["providerAnswers", "retryScheduled"])
    );
    assert_eq!(loss["witness"]["prefix"][1]["to"], "ProviderLost()");
    assert_eq!(loss["witness"]["cycle"][0]["from"], "ProviderLost()");
    assert_eq!(loss["witness"]["cycle"][0]["to"], "ProviderLost()");

    let stale = machine(
        "liveness",
        CONDITIONAL,
        &[
            "--step",
            "stepLoss",
            "--fairness",
            "staleReplyDelivered",
            "--max-depth",
            "2",
            "--max-steps",
            "15",
        ],
    );
    assert_eq!(stale["liveness"]["status"], "counterexample");
    let cycle = stale["liveness"]["witness"]["cycle"].as_array().unwrap();
    assert!(cycle.iter().any(|step| step["event"] == "Reply(false)"
        && step["disposition"] == "rejected"
        && step["fairness_met"] == serde_json::json!(["staleReplyDelivered"])));

    let separated = liveness("stepSeparated", "2", "15", &[]);
    assert_eq!(separated["status"], "assumption_unmet", "{separated}");

    for (step, depth, steps, flags, reason) in [
        ("step", "1", "30", &[][..], "depth_limit"),
        ("step", "3", "19", &[][..], "step_limit"),
        (
            "step",
            "3",
            "30",
            &["--events", "samples"],
            "incomplete_event_alphabet",
        ),
        (
            "step",
            "3",
            "30",
            &["--fairness", "failedFairness"],
            "execution_failure",
        ),
    ] {
        let check = liveness(step, depth, steps, flags);
        assert_eq!(check["status"], "bounded_unknown", "{check}");
        assert_eq!(check["reason"], reason, "{check}");
        assert!(check["witness"].is_null());
    }
}

#[test]
fn liveness_rejects_mistyped_and_duplicate_fairness_declarations() {
    for (declaration, error) in [
        (
            "badFairness",
            "fairness must have signature State × EventInput → Bool",
        ),
        (
            "providerAnswers",
            "duplicate machine liveness fairness declaration",
        ),
    ] {
        let output = tessera(&[
            "machine",
            "liveness",
            CONDITIONAL,
            "--fairness",
            "providerAnswers",
            "--fairness",
            declaration,
            "--max-depth",
            "3",
            "--max-steps",
            "30",
        ]);
        assert!(!output.status.success(), "{output:?}");
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(stderr.contains(error), "{stderr}");
    }
}

#[test]
fn fairness_text_and_fairness_predicates_stay_distinct() {
    let report = temporal(
        "waiting",
        "2",
        "30",
        &["--fairness", "Reply eventually arrives"],
    );
    assert_eq!(
        report["query"]["assumptions"]["fairness"],
        "Reply eventually arrives"
    );
    assert_eq!(report["temporal"]["eventuality"], "unverified");

    for (args, error) in [
        (
            &[
                "machine",
                "check",
                TEMPORAL,
                "--trigger",
                "waiting",
                "--goal",
                "delivered",
                "--fairness",
                "first text",
                "--fairness",
                "second text",
                "--max-depth",
                "2",
                "--max-steps",
                "30",
            ][..],
            "duplicate machine check option --fairness",
        ),
        (
            &[
                "machine",
                "liveness",
                CONDITIONAL,
                "--fairness",
                "Reply eventually arrives",
                "--max-depth",
                "3",
                "--max-steps",
                "30",
            ][..],
            "usage:",
        ),
    ] {
        let output = tessera(args);
        assert!(!output.status.success(), "{output:?}");
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(stderr.contains(error), "{stderr}");
    }
}

/// A report names what it was made from: program, definitions, declarations and bounds.
#[test]
fn a_context_id_changes_with_each_part_of_the_query_and_the_program() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("machine.tes");
    let source = include_str!("fixtures/machine/conditional-shipment.tes");
    let report = |source: &str, step, depth, steps, fairness: &[&str]| {
        std::fs::write(&path, source).unwrap();
        let mut args = vec!["--step", step, "--max-depth", depth, "--max-steps", steps];
        for name in fairness {
            args.extend(["--fairness", name]);
        }
        machine("liveness", path.to_str().unwrap(), &args)
    };
    let both = ["providerAnswers", "retryScheduled"];
    let first = report(source, "stepLoss", "3", "30", &both);
    assert_eq!(first["query"]["fairness"], serde_json::json!(both));
    assert_eq!(first["query"]["max_depth"], 3);
    assert_eq!(first["query"]["max_steps"], 30);
    let again = report(source, "stepLoss", "3", "30", &both);
    assert_eq!(first["context_id"], again["context_id"]);
    for (step, depth, steps, fairness) in [
        ("step", "3", "30", &both[..]),
        ("stepLoss", "2", "30", &both),
        ("stepLoss", "3", "31", &both),
        ("stepLoss", "3", "30", &both[..1]),
        ("stepLoss", "3", "30", &both[1..]),
    ] {
        let other = report(source, step, depth, steps, fairness);
        assert_eq!(first["subject"]["snapshot"], other["subject"]["snapshot"]);
        assert_ne!(first["context_id"], other["context_id"]);
    }
    let edited = source.replace(
        "(Waiting(true), Reply(true)) → true",
        "(Waiting(true), Reply(false)) → true",
    );
    assert_ne!(edited, source);
    let other = report(&edited, "stepLoss", "3", "30", &both);
    assert_ne!(first["subject"]["snapshot"], other["subject"]["snapshot"]);
    assert_ne!(first["context_id"], other["context_id"]);

    let text = |fairness| temporal("waiting", "2", "30", &["--fairness", fairness]);
    assert_ne!(
        text("Reply is selected")["context_id"],
        text("Retry is selected")["context_id"]
    );
}

fn invariant(path: &str, predicate: &str, depth: &str, steps: &str, flags: &[&str]) -> Value {
    let mut args = vec![
        "--invariant",
        predicate,
        "--max-depth",
        depth,
        "--max-steps",
        steps,
    ];
    args.extend_from_slice(flags);
    machine("check", path, &args)["invariant"].clone()
}

fn temporal(trigger: &str, depth: &str, steps: &str, flags: &[&str]) -> Value {
    let mut args = vec![
        "--trigger",
        trigger,
        "--goal",
        "delivered",
        "--max-depth",
        depth,
        "--max-steps",
        steps,
    ];
    args.extend_from_slice(flags);
    machine("check", TEMPORAL, &args)
}

#[test]
fn temporal_check_replays_a_trigger_and_one_possible_response() {
    let report = temporal(
        "waiting",
        "2",
        "30",
        &[
            "--fairness",
            "An enabled reply is eventually selected",
            "--availability",
            "The provider eventually replies",
            "--retry",
            "The host retries transient loss",
        ],
    );
    let evidence = &report["temporal"];
    let trigger = &evidence["trigger"];
    let response = &evidence["response_from_witnessed_trigger"];
    assert_eq!(trigger["status"], "reachable");
    assert_eq!(trigger["witness"][0]["event"], "Request()");
    assert_eq!(trigger["witness"][0]["commands"][0], "Send()");
    assert_eq!(trigger["destination"], "Waiting(false)");
    assert_eq!(response["status"], "reachable");
    assert_eq!(response["source"], trigger["destination"]);
    assert_eq!(response["witness"][0]["event"], "Reply()");
    assert!(response["witness"][0]["arms"][0].is_object());
    assert_eq!(response["destination"], "Delivered()");
    assert_eq!(evidence["findings"], serde_json::json!([]));
    assert_eq!(evidence["eventuality"], "unverified");
    assert_eq!(
        report["query"]["assumptions"]["retry"],
        "The host retries transient loss"
    );
}

#[test]
fn temporal_check_distinguishes_vacuity_missing_fairness_and_an_unreachable_response() {
    let report = temporal("waitingAfterRetry", "2", "30", &[]);
    let evidence = &report["temporal"];
    assert_eq!(evidence["trigger"]["status"], "unreachable");
    assert_eq!(
        evidence["findings"],
        serde_json::json!(["missing_fairness", "unreachable_trigger"])
    );
    assert!(evidence["response_from_witnessed_trigger"].is_null());
    assert_eq!(report["query"]["assumptions"]["fairness"], Value::Null);

    let report = temporal("stranded", "2", "30", &[]);
    let evidence = &report["temporal"];
    assert_eq!(evidence["trigger"]["witness"][1]["event"], "GiveUp()");
    assert_eq!(
        evidence["response_from_witnessed_trigger"]["status"],
        "unreachable"
    );
    assert_eq!(
        evidence["findings"][1],
        "unreachable_response_from_witnessed_trigger"
    );
}

#[test]
fn temporal_search_preserves_unknowns_from_each_bound_and_checked_failure() {
    for (report, reason) in [
        (temporal("waitingAfterRetry", "0", "30", &[]), "depth_limit"),
        (temporal("waitingAfterRetry", "2", "0", &[]), "step_limit"),
        (
            temporal(
                "waitingAfterRetry",
                "2",
                "30",
                &["--events", "sampleRequests"],
            ),
            "incomplete_event_alphabet",
        ),
        (
            temporal("checkedTrigger", "2", "30", &[]),
            "execution_failure",
        ),
    ] {
        let evidence = &report["temporal"];
        assert_eq!(evidence["trigger"]["status"], "bounded_unknown");
        assert_eq!(evidence["trigger"]["reason"], reason);
        assert_eq!(evidence["findings"][1], "trigger_inconclusive");
        assert!(evidence["response_from_witnessed_trigger"].is_null());
    }
    let report = temporal("waiting", "2", "30", &["--events", "sampleRequests"]);
    assert_eq!(report["temporal"]["trigger"]["status"], "reachable");
    assert_eq!(
        report["temporal"]["response_from_witnessed_trigger"]["status"],
        "bounded_unknown"
    );
    assert_eq!(report["temporal"]["findings"][1], "response_inconclusive");
}

#[test]
fn induction_checks_both_obligations_and_quantifies_over_unreachable_values() {
    let fixed = ["--step", "stepFixed"];
    let proved = invariant(DUPLICATE, "safeState", "6", "100", &fixed);
    assert_eq!(proved["initial_obligation"]["status"], "holds", "{proved}");
    assert_eq!(
        proved["preservation_obligation"]["status"], "holds",
        "{proved}"
    );
    assert_eq!(proved["preservation_obligation"]["checked_states"], 8);
    assert_eq!(proved["preservation_obligation"]["attempted_steps"], 30);
    assert_eq!(proved["induction"], "proved");
    assert_eq!(proved["reachable"]["status"], "exhaustive");

    let weak = invariant(DUPLICATE, "noDuplicate", "6", "100", &fixed);
    assert_eq!(
        weak["preservation_obligation"]["status"], "violated",
        "{weak}"
    );
    let step = &weak["preservation_obligation"]["step"];
    assert_eq!(step["from"], "Shipping(true)");
    assert_eq!(step["event"], "Dispatched()");
    assert_eq!(step["to"], "DuplicateShipment()");
    assert_eq!(weak["reachable"]["status"], "exhaustive");
    assert_eq!(weak["induction"], "not_inductive");

    let bad = invariant(
        DUPLICATE,
        "safeState",
        "0",
        "100",
        &["--step", "stepFixed", "--initial", "badInitial"],
    );
    assert_eq!(bad["initial_obligation"]["state"], "DuplicateShipment()");
    assert_eq!(bad["initial_obligation"]["status"], "violated");
    assert_eq!(bad["preservation_obligation"]["status"], "holds");
    assert_eq!(bad["reachable"]["status"], "counterexample");
    assert_eq!(bad["reachable"]["prefix"], serde_json::json!([]));
    assert_eq!(bad["induction"], "not_inductive");
}

#[test]
fn invariant_search_replays_shortest_prefix_and_distinguishes_limits_and_failures() {
    let defective = invariant(DUPLICATE, "safeState", "6", "100", &[]);
    assert_eq!(defective["induction"], "not_inductive", "{defective}");
    assert_eq!(defective["reachable"]["status"], "counterexample");
    let prefix = defective["reachable"]["prefix"].as_array().unwrap();
    assert_eq!(prefix.len(), 5);
    assert_eq!(prefix[4]["event"], "RequestShip()");
    assert_eq!(prefix[4]["commands"], serde_json::json!(["Dispatch()"]));
    assert_eq!(prefix[4]["to"], "Shipping(true)");
    assert_eq!(prefix[4]["arms"][0]["line"], 22);

    let bounded = invariant(DUPLICATE, "safeState", "4", "100", &[]);
    assert_eq!(bounded["reachable"]["reason"], "depth_limit");
    let budget = invariant(DUPLICATE, "safeState", "6", "0", &["--step", "stepFixed"]);
    assert_eq!(budget["induction"], "unknown");
    assert_eq!(budget["preservation_obligation"]["reason"], "step_limit");
    assert_eq!(budget["reachable"]["reason"], "step_limit");

    let samples = invariant(
        DUPLICATE,
        "safeState",
        "6",
        "100",
        &["--step", "stepFixed", "--events", "duplicateEvents"],
    );
    assert_eq!(samples["induction"], "proved");
    assert_eq!(samples["reachable"]["reason"], "incomplete_event_alphabet");

    let failed_samples = invariant(
        DUPLICATE,
        "safeState",
        "6",
        "100",
        &["--step", "stepFixed", "--events", "failedAlphabet"],
    );
    assert_eq!(failed_samples["induction"], "proved");
    assert_eq!(failed_samples["reachable"]["reason"], "execution_failure");

    let bits = invariant(DUPLICATE, "safeState", "1", "2", &["--step", "stepBit"]);
    assert_eq!(bits["induction"], "not_inductive", "{bits}");
    assert_eq!(
        bits["preservation_obligation"]["step"]["event"],
        "SetDuplicate(true)"
    );
    assert_eq!(bits["reachable"]["exhaustive_alphabet"], true);
    assert_eq!(
        bits["reachable"]["event_alphabet"],
        serde_json::json!(["SetDuplicate(false)", "SetDuplicate(true)"])
    );
    assert_eq!(
        bits["reachable"]["prefix"][0]["event"],
        "SetDuplicate(true)"
    );

    let step_failure = invariant(
        DUPLICATE,
        "safeState",
        "1",
        "2",
        &["--step", "stepBitOverflow"],
    );
    assert_eq!(step_failure["induction"], "unknown", "{step_failure}");
    assert_eq!(step_failure["initial_obligation"]["status"], "holds");
    assert_eq!(
        step_failure["preservation_obligation"]["reason"],
        "execution_failure"
    );
    assert_eq!(step_failure["reachable"]["reason"], "execution_failure");

    let failed = invariant(
        COVERAGE,
        "notDone",
        "6",
        "100",
        &["--step", "stepOverflow", "--events", "overflowEvents"],
    );
    assert_eq!(failed["induction"], "unknown");
    assert_eq!(
        failed["preservation_obligation"]["reason"],
        "state_domain_not_enumerated"
    );
    assert_eq!(failed["reachable"]["reason"], "execution_failure");
    assert!(
        failed["reachable"]["failure"]["message"]
            .as_str()
            .unwrap()
            .contains("overflow")
    );
}

#[test]
fn monitor_reports_the_first_failing_prefix_of_the_supplied_history() {
    let check = |predicate, limit, step| {
        machine(
            "monitor",
            DUPLICATE,
            &[
                "--monitor",
                predicate,
                "--history",
                "monitorEvents",
                "--max-steps",
                limit,
                "--step",
                step,
            ],
        )["monitor"]
            .clone()
    };
    let defective = check("atMostOneDispatch", "8", "step");
    assert_eq!(defective["status"], "counterexample", "{defective}");
    assert_eq!(defective["history_length"], 8);
    assert_eq!(defective["checked_prefixes"], 7);
    let prefix = defective["prefix"].as_array().unwrap();
    assert_eq!(prefix.len(), 6);
    assert_eq!(prefix[0]["disposition"], "rejected");
    assert_eq!(prefix[0]["rejection"], "UnexpectedEvent()");
    assert_eq!(prefix[0]["from"], prefix[0]["to"]);
    assert_eq!(prefix[3]["commands"], serde_json::json!(["Dispatch()"]));
    assert_eq!(prefix[5]["commands"], serde_json::json!(["Dispatch()"]));
    assert_eq!(prefix[5]["to"], "Shipping(true)");

    let fixed = check("atMostOneDispatch", "8", "stepFixed");
    assert_eq!(fixed["status"], "runtime_pass", "{fixed}");
    assert_eq!(fixed["checked_prefixes"], 9);
    let fixed_prefix = check("fewerThanSeven", "8", "stepFixed");
    assert_eq!(fixed_prefix["prefix"][5]["disposition"], "ignored");
    assert_eq!(fixed_prefix["prefix"][5]["to"], "Shipped()");
    assert_eq!(fixed_prefix["prefix"][5]["commands"], serde_json::json!([]));
    let bounded = check("atMostOneDispatch", "5", "step");
    assert_eq!(bounded["status"], "runtime_unknown");
    assert_eq!(bounded["reason"], "step_limit");
    assert_eq!(bounded["checked_prefixes"], 6);
    let empty = check("neverSafe", "0", "step");
    assert_eq!(empty["status"], "counterexample");
    assert_eq!(empty["prefix"], serde_json::json!([]));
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

#[test]
fn shortest_duplicate_shipment_witness_replays_concrete_values_and_commands() {
    let report = graph(
        DUPLICATE,
        &[
            "--to",
            "DuplicateShipment",
            "--max-depth",
            "6",
            "--max-steps",
            "100",
        ],
    );
    let search = &report["reachability"];
    assert_eq!(search["status"], "reachable", "{search}");
    assert_eq!(search["source"], "Pending()");
    assert_eq!(search["exhaustive_alphabet"], true);
    let witness = search["witness"].as_array().unwrap();
    let events = witness
        .iter()
        .map(|step| step["event"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        events,
        [
            "Authorize()",
            "Confirm()",
            "RequestShip()",
            "Dispatched()",
            "RequestShip()",
            "Dispatched()"
        ]
    );
    assert_eq!(witness[0]["to"], "Authorized(false)");
    assert_eq!(witness[1]["to"], "Authorized(true)");
    assert_eq!(witness[2]["commands"], serde_json::json!(["Dispatch()"]));
    assert_eq!(witness[4]["commands"], serde_json::json!(["Dispatch()"]));
    assert_eq!(witness[5]["to"], "DuplicateShipment()");
    assert_eq!(witness[4]["arms"][0]["line"], 22);
    assert_eq!(witness[4]["event_site"]["line"], 4);
    assert_eq!(witness[5]["arms"].as_array().unwrap().len(), 2);

    for (entry, final_state, commands) in [
        ("main", "DuplicateShipment()", 2),
        ("fixedReplay", "Shipped()", 1),
    ] {
        let output = tessera(&["run", DUPLICATE, "--only", entry]);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let history = String::from_utf8(output.stdout).unwrap();
        assert_eq!(
            history.matches("[Dispatch()]").count(),
            commands,
            "{history}"
        );
        assert!(
            history
                .rsplit("state: ")
                .next()
                .unwrap()
                .starts_with(final_state),
            "{history}"
        );
    }
}

#[test]
fn negative_reachability_distinguishes_closed_search_from_bounds() {
    for (flags, status, reason) in [
        (
            [
                "--step",
                "stepFixed",
                "--max-depth",
                "6",
                "--max-steps",
                "100",
            ],
            "unreachable",
            None,
        ),
        (
            ["--step", "step", "--max-depth", "5", "--max-steps", "100"],
            "bounded_unknown",
            Some("depth_limit"),
        ),
        (
            ["--step", "step", "--max-depth", "6", "--max-steps", "1"],
            "bounded_unknown",
            Some("step_limit"),
        ),
    ] {
        let mut args = vec!["--to", "DuplicateShipment"];
        args.extend(flags);
        let report = graph(DUPLICATE, &args);
        let search = &report["reachability"];
        assert_eq!(search["status"], status, "{search}");
        assert_eq!(search["reason"].as_str(), reason, "{search}");
        assert!(search["witness"].is_null());
    }

    let report = graph(
        DUPLICATE,
        &[
            "--from",
            "Shipped",
            "--to",
            "DuplicateShipment",
            "--max-depth",
            "2",
            "--max-steps",
            "30",
        ],
    );
    assert_eq!(report["reachability"]["source"], "Shipped()");
    assert_eq!(
        report["reachability"]["witness"].as_array().unwrap().len(),
        2
    );

    let report = graph(
        DUPLICATE,
        &[
            "--from",
            "Shipped",
            "--to",
            "Shipped",
            "--max-depth",
            "0",
            "--max-steps",
            "0",
        ],
    );
    assert_eq!(report["reachability"]["status"], "reachable");
    assert_eq!(report["reachability"]["witness"], serde_json::json!([]));
    assert_eq!(report["reachability"]["attempted_steps"], 0);
}

#[test]
fn payload_samples_need_concrete_guards_and_cannot_establish_absence() {
    let query = [
        "--events",
        "sampleEvents",
        "--to",
        "Done",
        "--max-depth",
        "2",
        "--max-steps",
        "20",
    ];
    let report = graph(COVERAGE, &query);
    let search = &report["reachability"];
    assert_eq!(search["status"], "reachable", "{search}");
    assert_eq!(search["exhaustive_alphabet"], false);
    assert_eq!(search["witness"][0]["event"], "Submit(-1)");
    assert_eq!(search["witness"][0]["arms"][0]["line"], 23);
    assert_eq!(search["witness"][1]["to"], "Done()");

    let report = graph(
        COVERAGE,
        &["--to", "Done", "--max-depth", "2", "--max-steps", "20"],
    );
    assert!(
        report["states"]
            .as_array()
            .unwrap()
            .iter()
            .any(|state| { state["name"] == "Done" && state["possibly_reachable"] == true })
    );
    assert_eq!(report["reachability"]["status"], "bounded_unknown");
    assert_eq!(
        report["reachability"]["reason"],
        "incomplete_event_alphabet"
    );

    let mut query = query;
    query[1] = "overflowEvents";
    let mut args = vec!["--step", "stepOverflow"];
    args.extend(query);
    let report = graph(COVERAGE, &args);
    let search = &report["reachability"];
    assert_eq!(search["status"], "bounded_unknown");
    assert_eq!(search["reason"], "execution_failure");
    assert!(
        search["failure"]["message"]
            .as_str()
            .unwrap()
            .contains("overflow"),
        "{search}"
    );
}

#[test]
fn machine_queries_validate_endpoints_budgets_and_sample_types() {
    for (flags, error) in [
        (
            &["--to", "Done"][..],
            "requires --to, --max-depth and --max-steps",
        ),
        (
            &["--to", "missing", "--max-depth", "4", "--max-steps", "100"][..],
            "unknown machine state constructor 'missing'",
        ),
        (
            &[
                "--from",
                "Payload",
                "--to",
                "Done",
                "--max-depth",
                "4",
                "--max-steps",
                "100",
            ][..],
            "needs a nullary state constructor",
        ),
        (
            &[
                "--events",
                "initial",
                "--to",
                "Done",
                "--max-depth",
                "4",
                "--max-steps",
                "100",
            ][..],
            "returning Seq of the full step event input",
        ),
        (
            &["--to", "Done", "--max-depth", "257", "--max-steps", "100"][..],
            "requires --max-depth ≤ 256",
        ),
    ] {
        let mut args = vec!["machine", "inspect", COVERAGE];
        args.extend_from_slice(flags);
        let output = tessera(&args);
        assert!(!output.status.success());
        let message = String::from_utf8(output.stderr).unwrap();
        assert!(message.contains(error), "{message}");
    }
}

#[test]
fn wrapped_event_search_replays_the_full_record() {
    let report = graph(
        COVERAGE,
        &[
            "--step",
            "timedStep",
            "--event-field",
            "event",
            "--events",
            "timedEvents",
            "--to",
            "Done",
            "--max-depth",
            "2",
            "--max-steps",
            "20",
        ],
    );
    let search = &report["reachability"];
    assert_eq!(search["status"], "reachable", "{search}");
    assert_eq!(
        search["witness"][0]["event"],
        "⟨event: Submit(-1) ∥ now: 3⟩"
    );
    assert_eq!(search["witness"][0]["to"], "Payload(-1)");
    assert_eq!(search["witness"][0]["event_site"]["line"], 5);
}
