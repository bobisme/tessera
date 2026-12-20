use serde_json::Value;
use std::process::Command;

fn cli(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_tessera"))
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn campaign_distinguishes_executed_blocked_and_unavailable_paths() {
    let cases = tempfile::tempdir().unwrap();
    let destination = cases.path().join("case.json");
    let args = [
        "test",
        "--plans",
        "--seed",
        "71",
        "--draws",
        "256",
        "--save",
        destination.to_str().unwrap(),
    ];
    let first = cli(&args);
    assert!(first.status.success(), "{first:?}");
    assert_eq!(first.stdout, cli(&args).stdout);
    assert!(!destination.exists());
    let report: Value = serde_json::from_slice(&first.stdout).unwrap();
    let count = |field: &str| report[field].as_u64().unwrap();
    assert_eq!(report["policy"], "checked-i64/1");
    assert_eq!(report["draws"], 256);
    assert_eq!(report["disagreements"], 0);
    assert_eq!(
        count("eligible"),
        count("executed") + count("blocked_by_first_error")
    );
    assert_eq!(
        count("executed"),
        count("matching_returns") + count("matching_first_errors")
    );
    for field in [
        "matching_returns",
        "matching_first_errors",
        "blocked_by_first_error",
        "no_eligible_plan",
    ] {
        assert!(count(field) > 0, "{report}");
    }
    assert!(report["unsupported"].as_array().unwrap().len() >= 3);
    let ordered = &report["ordered_provider"];
    assert_eq!(ordered["optimization"], "no_eligible_optimization");
    assert_eq!(ordered["eligible_optimizations"], 0);
    assert_eq!(ordered["compared"], 32);
    assert_eq!(ordered["disagreements"], 0);
    assert!(ordered["matching_returns"].as_u64().unwrap() > 0);
    assert!(ordered["matching_first_errors"].as_u64().unwrap() > 0);
    let witness = &ordered["checked_failure_witness"];
    let reference = &witness["reference"];
    assert_eq!(reference, &witness["lowered"]);
    assert_eq!(reference["outcome"]["first_error"]["operation"], "quotient");
    let transcript = reference["transcript"].as_array().unwrap();
    assert_eq!(
        transcript
            .iter()
            .map(|event| event["operation"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["read", "print", "write", "read"],
    );
    assert_eq!(reference["final_file"], transcript[2]["text"]);
    assert_eq!(reference["final_file"], transcript[3]["result"]["returned"]);
}

#[test]
fn symmetry_reports_the_tested_properties_and_only_the_established_domain() {
    let run = cli(&["test", "--plan-symmetry"]);
    assert!(run.status.success(), "{run:?}");
    let report: Value = serde_json::from_slice(&run.stdout).unwrap();
    assert_eq!(report["policy"], "checked-i64/1");
    let domain = &report["established_domain_coverage"];
    assert_eq!(
        domain["alphabet"],
        serde_json::json!([i64::MIN, -1, 0, i64::MAX])
    );
    assert_eq!(domain["maximum_length"], 5);
    assert_eq!(domain["maximum_quota"], 3);
    assert_eq!(domain["input_configurations"], 10_920);
    assert_eq!(domain["representative_configurations"], 600);
    let properties = &report["tested_properties"];
    for implementation in ["reference", "forced_plan"] {
        assert_eq!(properties[implementation]["transport_checks"], 10_920);
        assert_eq!(properties[implementation]["transport_violations"], 0);
    }
    let control = &properties["value_tie_control"];
    assert_eq!(control["representative_comparisons"], 600);
    assert_eq!(control["representative_disagreements"], 0);
    assert!(control["transport_violations"].as_u64().unwrap() > 0);
    let witnesses = &report["witnesses"];
    assert!(witnesses["reference_transport_violation"].is_null());
    assert!(witnesses["plan_transport_violation"].is_null());
    let witness = &witnesses["control_transport_violation"];
    assert_ne!(witness["expected"], witness["observed"]);
    assert!(witness["relabeling"].is_array());
}
