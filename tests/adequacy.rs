use serde_json::{Value, json};
use std::process::Command;

fn report(name: &str, flags: &[&str]) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .args([
            "spec",
            "examples/specs/adequacy.tes",
            "--only",
            name,
            "--adequacy",
        ])
        .args(flags)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{name}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

fn finding<'a>(report: &'a Value, kind: &str) -> &'a Value {
    report["findings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|finding| finding["kind"] == kind)
        .unwrap_or_else(|| panic!("missing {kind} in {report:#}"))
}

#[test]
fn accepted_alternatives_distinguish_weak_and_strong_receipt_contracts() {
    let flags = ["--account", "account:owner", "--json"];
    let weak = report("weak", &flags);
    assert_eq!(weak["status"], "findings");
    assert_eq!(weak["counts"]["admitted"], 10);
    assert_eq!(weak["inputs_exhaustive"], false);
    assert_eq!(weak["returns_exhaustive"], false);
    let constant = &finding(&weak, "constant_answer")["witness"];
    assert_eq!(constant["accepted_inputs"], 10);
    assert_ne!(constant["first_input"], constant["second_input"]);
    assert_eq!(
        constant["accepted_return"],
        json!({"ok": {"owner": "", "units": 0}})
    );
    let account = &finding(&weak, "unrelated_account")["witness"];
    assert_eq!(
        account["accepted_return"]["ok"]["owner"],
        account["other_account_input"][0]
    );
    assert_ne!(account["input"][0], account["other_account_input"][0]);
    assert_eq!(account["input"][1], account["other_account_input"][1]);
    let fields = weak["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|finding| finding["kind"] == "field_alternative")
        .map(|finding| finding["witness"]["field"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(fields, ["owner", "units"]);
    let alternatives = &finding(&weak, "competing_answers")["witness"];
    assert_ne!(alternatives["first"], alternatives["second"]);
    let missing = &finding(&weak, "missing_failure_requirement")["witness"];
    assert_eq!(missing["observed_error"], json!({"err": "declined"}));
    assert!(missing["accepted_ok"].get("ok").is_some());

    let strong = report("strong", &flags);
    assert_eq!(strong["status"], "no_findings_in_bounds");
    assert_eq!(strong["findings"], json!([]));
    assert_eq!(strong["counts"]["implementation_ok"], 5);
    assert_eq!(strong["counts"]["implementation_err"], 5);
}

#[test]
fn distinguishes_finite_conflicts_from_unsampled_inputs_and_predicate_failures() {
    let closed = report("closed", &[]);
    let conflict = finding(&closed, "conflicting_requirements");
    assert_eq!(conflict["evidence"], "exhaustive_finite");
    let rejected = conflict["witness"]["rejected_examples"].as_array().unwrap();
    assert_eq!(rejected[0]["input"], json!([false]));
    assert_eq!(rejected[1]["input"], json!([true]));
    assert_ne!(
        rejected[0]["failure"]["declaration"]["line"],
        rejected[1]["failure"]["declaration"]["line"]
    );

    let conflict = report("conflict", &[]);
    let evidence = finding(&conflict, "conflicting_guarantees");
    assert_eq!(evidence["evidence"], "exhaustive_finite");
    assert_eq!(evidence["witness"]["trials"], 4);
    assert_eq!(evidence["witness"]["undecided"], 0);
    assert_eq!(conflict["counts"]["implementation_ok"], 2);
    finding(&conflict, "implementation_violates_guarantee");

    let beyond = report("beyondSamples", &[]);
    assert_eq!(beyond["status"], "inconclusive");
    assert_eq!(
        finding(&beyond, "no_admitted_input")["evidence"],
        "bounded_absence"
    );

    let undecided = report("undecided", &[]);
    let failure = &finding(&undecided, "guarantee_evaluation_failed")["witness"]["failure"];
    assert_eq!(failure["class"], "predicate_evaluation");
    assert_eq!(
        finding(&undecided, "no_legal_candidate")["witness"]["undecided"],
        2
    );
    assert!(
        !undecided["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|finding| finding["kind"] == "conflicting_guarantees")
    );
}

#[test]
fn distinguishes_an_unexercised_trigger_and_a_checked_body_failure() {
    let vacuous = report("vacuous", &[]);
    assert_eq!(vacuous["counts"]["implementation_ok"], 0);
    let missing = finding(&vacuous, "unexercised_result_variant");
    assert_eq!(missing["evidence"], "bounded_absence");
    assert_eq!(missing["witness"]["variant"], "ok");
    assert_eq!(
        missing["witness"]["other_variant_example"]["return"],
        json!({"err": "declined"})
    );

    let checked = report("checked", &[]);
    assert_eq!(checked["counts"]["admitted"], 1);
    assert_eq!(checked["counts"]["implementation_failures"], 1);
    let failure = &finding(&checked, "failure_bypasses_guarantees")["witness"];
    assert_eq!(failure["input"], json!([0]));
    assert_eq!(failure["failure"]["class"], "arithmetic");
}

#[test]
fn separates_entry_admission_from_predicate_errors_and_nested_helper_contracts() {
    let bad = report("badRequirement", &[]);
    assert_eq!(bad["counts"]["admission_errors"], 1);
    let failed = &finding(&bad, "requirement_evaluation_failed")["witness"];
    assert_eq!(failed["input"], json!([0]));
    assert_eq!(failed["failure"]["class"], "predicate_evaluation");

    let nested = report("propagated", &[]);
    assert_eq!(nested["counts"]["inputs"], 7);
    assert_eq!(nested["counts"]["admitted"], 7);
    assert_eq!(nested["counts"]["implementation_err"], 1);
    assert_eq!(nested["counts"]["implementation_failures"], 3);
    let failure = &finding(&nested, "failure_bypasses_guarantees")["witness"];
    assert_eq!(failure["input"], json!([-1]));
    assert_eq!(failure["failure"]["class"], "precondition");
    assert!(failure["failure"]["call"]["line"].is_number());
    assert!(
        !nested["findings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|finding| {
                matches!(
                    finding["kind"].as_str(),
                    Some("missing_failure_requirement" | "unexercised_result_variant")
                )
            })
    );
}

#[test]
fn checks_independent_authority_without_dispatching_the_operation() {
    let denied = report("authority", &[]);
    assert_eq!(denied["counts"]["inputs"], 0);
    let gap = finding(&denied, "authority_gap");
    assert_eq!(gap["witness"]["capability"], "io.stdout");
    assert_eq!(gap["witness"]["operation"], "printOrFail");
    assert!(gap["witness"]["declaration"]["line"].is_number());

    let allowed = report("authority", &["--allow", "io.stdout"]);
    assert_eq!(allowed["status"], "inconclusive");
    assert_eq!(allowed["findings"], json!([]));
    assert_eq!(allowed["allowed_authority"], json!(["io.stdout"]));
    assert_eq!(allowed["required_authority"], json!(["io.stdout"]));
    assert_eq!(allowed["counts"]["inputs"], 0);
}
