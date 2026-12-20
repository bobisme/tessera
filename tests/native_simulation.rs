use serde_json::{Value, json};
use std::process::{Command, Output};

const CASES: &str = "tests/fixtures/simulation/native.tes";
const F17: &str = "tests/fixtures/simulation/f17-read.tes";
const STREAMS: &str = "tests/fixtures/simulation/native-streams.tes";
const FAULT_COVERAGE: &str = "tests/fixtures/simulation/fault-coverage.tes";
const FILES_V2: &str = "tests/fixtures/simulation/files-v2.tes";

fn tessera(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_tessera"))
        .args(args)
        .output()
        .unwrap()
}

fn report(output: &Output) -> Value {
    serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "{error}; stdout: {}; stderr: {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    })
}

#[test]
fn files_v2_scenarios_cover_crashes_recovery_and_optional_short_writes() {
    let args = ["sim", FILES_V2, "--faults", "2", "--json"];
    let output = tessera(&args);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, tessera(&args).stdout);
    let evidence = report(&output);
    let case = &evidence["cases"][0];
    assert_eq!(case["models"], json!(["process/1", "files/2"]));
    assert_eq!(case["atomic_rename"], "persists_on_directory_sync");
    assert_eq!(case["trials"][0]["status"], "passed");
    let transition = &case["trials"][0]["transitions"];
    assert_eq!(transition[0]["outcome"]["kind"], "crashed");
    assert_eq!(transition[1]["operation"]["kind"], "power_loss");
    let coverage = &case["replacement_coverage"][0];
    for field in [
        "armed_trials",
        "reached_trials",
        "crashed_trials",
        "recovered_trials",
        "retry_succeeded_trials",
    ] {
        assert_eq!(coverage[field], 1, "{field}");
    }
    let trial = &case["trials"][0]["armed_replacements"][0];
    assert_eq!(trial["recovery"], json!({"event": 2, "task": 1}));
    assert_eq!(trial["retry"], json!({"event": 3, "task": 1}));
    let optional = &evidence["cases"][1];
    assert_eq!(optional["trials"].as_array().unwrap().len(), 2);
    assert_eq!(optional["replacement_coverage"][0]["optional_bit"], 0);
    assert_eq!(optional["replacement_coverage"][0]["armed_trials"], 1);
    assert_eq!(optional["replacement_coverage"][0]["reached_trials"], 1);
    assert_eq!(optional["replacement_coverage"][0]["crashed_trials"], 0);
    assert_eq!(evidence["cases"][2]["trials"][0]["status"], "passed");
}

#[test]
fn phase_parsing_does_not_add_sim_cases_to_unit_tests_or_production() {
    let listed = tessera(&["sim", CASES, "--list", "--json"]);
    assert!(listed.status.success());
    assert_eq!(report(&listed).as_array().unwrap().len(), 4);
    let tests = tessera(&["test", CASES, "--list", "--json"]);
    assert!(tests.status.success());
    assert_eq!(report(&tests), json!([]));
    assert!(tessera(&["type", CASES]).status.success());
    assert!(tessera(&["fmt", "--check", CASES]).status.success());
}

#[test]
fn explores_independent_coordinates_and_reproduces_a_selected_trial() {
    let args = [
        "sim",
        CASES,
        "--only",
        "independent axes",
        "--seeds",
        "2",
        "--faults",
        "2",
        "--schedules",
        "2",
        "--json",
    ];
    let output = tessera(&args);
    assert!(output.status.success());
    assert_eq!(output.stdout, tessera(&args).stdout);
    let evidence = report(&output);
    let case = &evidence["cases"][0];
    assert_eq!(case["models"], json!(["text-files/1"]));
    let trials = case["trials"].as_array().unwrap();
    assert_eq!(trials.len(), 8);
    for (index, trial) in trials.iter().enumerate() {
        let transition = &trial["transitions"][0];
        assert_eq!(trial["seed"], 42 + index / 4);
        assert_eq!(trial["fault_mask"], (index / 2) % 2);
        assert_eq!(trial["schedule"], index % 2);
        assert_eq!(trial["status"], "passed");
        assert_eq!(transition["tick"], if index % 2 == 0 { 0 } else { 3 });
        if (index / 2) % 2 == 0 {
            assert_eq!(transition["outcome"], json!({"kind": "ok"}));
        } else {
            assert_eq!(
                transition["outcome"],
                json!({"kind": "io_error", "error": "unavailable"})
            );
        }
    }
    let exact = tessera(&[
        "test",
        "--sim",
        CASES,
        "--only",
        "independent axes",
        "--seed",
        "43",
        "--fault-mask",
        "1",
        "--schedule",
        "1",
        "--json",
    ]);
    assert!(exact.status.success());
    assert_eq!(report(&exact)["cases"][0]["trials"], json!([trials[7]]));
}

#[test]
fn distinguishes_a_returned_error_an_invariant_violation_and_a_budget_limit() {
    let run = |name| tessera(&["sim", CASES, "--only", name, "--json"]);
    let returned = run("failed write preserves prior contents");
    assert!(returned.status.success());
    let returned = report(&returned);
    assert_eq!(
        returned["cases"][0]["trials"][0]["transitions"][0]["fault"],
        1
    );
    let violation = run("known violation before the second write");
    assert_eq!(violation.status.code(), Some(1));
    let violation = report(&violation);
    let trial = &violation["cases"][0]["trials"][0];
    assert_eq!(trial["failure"]["operation"], "simulation.invariant");
    assert_eq!(trial["transitions"].as_array().unwrap().len(), 1);
    let limit = run("horizon is inconclusive");
    assert_eq!(limit.status.code(), Some(2));
    let limit = report(&limit);
    let trial = &limit["cases"][0]["trials"][0];
    assert_eq!(trial["status"], "inconclusive");
    assert_eq!(
        trial["limit"],
        json!({"kind": "horizon", "next": 3, "permitted": 2})
    );
    assert_eq!(trial["tick"], 0);
    assert_eq!(trial["transitions"], json!([]));
}

#[test]
fn native_f17_reports_the_seven_boundaries_and_restart_epoch() {
    let run = |name| tessera(&["sim", F17, "--only", name, "--json"]);
    let failure = run("F17 preservation violation");
    assert_eq!(failure.status.code(), Some(1));
    let evidence = report(&failure);
    let trial = &evidence["cases"][0]["trials"][0];
    assert_eq!(
        evidence["cases"][0]["models"],
        json!(["files/1", "process/1"])
    );
    assert_eq!(trial["failure"]["class"], "postcondition");
    let transitions = trial["transitions"].as_array().unwrap();
    let expected = [
        "read_text",
        "open_truncate",
        "write_handle",
        "acknowledge",
        "restart",
        "read_text",
        "check",
    ];
    assert_eq!(transitions.len(), expected.len());
    for (index, (transition, operation)) in transitions.iter().zip(expected).enumerate() {
        assert_eq!(transition["operation"]["kind"], operation);
        assert_eq!(transition["event"], index + 1);
        assert_eq!(transition["task"], usize::from(index >= 4));
    }
    assert_eq!(transitions[2]["outcome"]["error"], "disk_full");
    assert_eq!(transitions[2]["fault"], 1);
    assert_eq!(transitions[3]["outcome"]["error"], "disk_full");
    let preserved = run("restart retains acknowledgment and closes handles");
    assert!(preserved.status.success(), "{}", report(&preserved));
}

#[test]
fn native_process_streams_are_virtual_and_denials_leave_no_dispatch() {
    let run = |name| tessera(&["sim", STREAMS, "--only", name, "--json"]);
    let streams = run("stdin stdout and stderr stay virtual across restart");
    assert!(streams.status.success(), "{}", report(&streams));
    let evidence = report(&streams);
    let trial = &evidence["cases"][0]["trials"][0];
    let transitions = trial["transitions"].as_array().unwrap();
    assert_eq!(transitions[4]["task"], 1);
    assert_eq!(transitions[4]["operation"]["kind"], "stdin");
    assert_eq!(transitions[6]["operation"]["kind"], "stderr");
    assert_eq!(transitions[6]["outcome"]["error"], "broken_pipe");
    assert_eq!(transitions[6]["fault"], 1);

    let denied = run("denied requests do not dispatch");
    assert!(denied.status.success(), "{}", report(&denied));
    let evidence = report(&denied);
    let trial = &evidence["cases"][0]["trials"][0];
    assert_eq!(trial["events"], 1);
    assert_eq!(trial["transitions"][0]["operation"]["kind"], "check");
    let fault = &evidence["cases"][0]["fault_coverage"][0];
    assert_eq!(fault["armed_trials"], 1);
    assert_eq!(fault["fired_trials"], 0);
    assert!(trial["armed_faults"][0]["witness"].is_null());
}

#[test]
fn fault_coverage_requires_dispatch_and_distinguishes_retry_from_restart() {
    let output = tessera(&["sim", FAULT_COVERAGE, "--faults", "4", "--json"]);
    assert!(output.status.success(), "{}", report(&output));
    let evidence = report(&output);
    let case = &evidence["cases"][0];
    let reached = &case["fault_coverage"][0];
    assert_eq!(reached["armed_trials"], 2);
    assert_eq!(reached["fired_trials"], 2);
    assert_eq!(reached["retry_succeeded_trials"], 2);
    assert_eq!(reached["restarted_after_fault_trials"], 2);
    let unreached = &case["fault_coverage"][1];
    assert_eq!(unreached["armed_trials"], 2);
    assert_eq!(unreached["fired_trials"], 0);
    assert_eq!(
        case["trials"][3]["armed_faults"][0]["witness"],
        json!({"event":1,"restart":{"event":2,"task":1},"retry":{"event":3,"task":1}})
    );
    let f17 = tessera(&["sim", F17, "--only", "F17 preservation violation", "--json"]);
    let f17 = report(&f17);
    assert_eq!(
        f17["cases"][0]["fault_coverage"][0]["restarted_after_fault_trials"],
        1
    );
    assert_eq!(
        f17["cases"][0]["fault_coverage"][0]["retry_succeeded_trials"],
        0
    );
}

#[test]
fn fault_suggestions_reexecute_existing_and_generated_rules_without_saving() {
    let temp = tempfile::tempdir().unwrap();
    let source = std::fs::read_to_string(FAULT_COVERAGE).unwrap();
    let fixture = temp.path().join("faults.tes");
    std::fs::write(&fixture, &source).unwrap();
    let args = [
        "sim",
        fixture.to_str().unwrap(),
        "--fault-mask",
        "2",
        "--suggest-faults",
        "--json",
    ];
    let output = tessera(&args);
    assert!(output.status.success(), "{}", report(&output));
    assert_eq!(output.stdout, tessera(&args).stdout);
    let evidence = report(&output);
    let suggestions = &evidence["cases"][0]["fault_suggestions"];
    assert_eq!(suggestions["review_required"], true);
    let proposals = suggestions["proposals"].as_array().unwrap();
    let enabled = &proposals[0];
    assert_eq!(enabled["fault_mask"], 1);
    assert_eq!(enabled["seed"], 17);
    assert_eq!(enabled["schedule"], 0);
    assert!(enabled["added_rule"].is_null());
    assert_eq!(
        enabled["adds"],
        json!(["fired", "retry_succeeded", "restarted_after_fault"])
    );
    assert_eq!(enabled["outcome"]["status"], "passed");
    let generated = proposals
        .iter()
        .find(|proposal| {
            proposal["added_rule"]["task"] == 1 && proposal["added_rule"]["error"] == "disk_full"
        })
        .unwrap();
    assert_eq!(generated["fault_mask"], 0);
    assert_eq!(generated["observed"]["witness"]["event"], 3);
    assert_eq!(generated["adds"], json!(["fired"]));
    assert_eq!(generated["outcome"]["status"], "failed");
    assert_eq!(std::fs::read_to_string(fixture).unwrap(), source);
    assert_eq!(std::fs::read_dir(temp.path()).unwrap().count(), 1);
}
