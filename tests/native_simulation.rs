use serde_json::{Value, json};
use std::process::{Command, Output};

const CASES: &str = "tests/fixtures/simulation/native.tes";
const F17: &str = "tests/fixtures/simulation/f17-read.tes";
const STREAMS: &str = "tests/fixtures/simulation/native-streams.tes";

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
}
