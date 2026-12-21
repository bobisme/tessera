use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

const RECEIPTS: &str = "examples/specs/adequacy.tes";
const CONTRACT: &str = "examples/contract.tes";
const TEMPORAL: &str = "tests/fixtures/machine/temporal-adequacy.tes";
const DUPLICATE: &str = "tests/fixtures/machine/duplicate-shipment.tes";

fn command(root: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_tessera"));
    command.current_dir(root);
    command
}

fn output(command: &mut Command, code: i32) -> Value {
    let result = command.output().unwrap();
    assert_eq!(
        result.status.code(),
        Some(code),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    serde_json::from_slice(&result.stdout).unwrap()
}

fn query(root: &Path, args: &[&str]) -> Value {
    output(command(root).arg("assurance").args(args), 0)
}

fn example(args: &[&str]) -> Value {
    query(Path::new(env!("CARGO_MANIFEST_DIR")), args)
}

fn obligations(report: &Value) -> &[Value] {
    report["unresolved_obligations"].as_array().unwrap()
}

#[test]
fn temporal_manifest_binds_source_assumptions_and_limits() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let path = root.join("machine.tes");
    let source = include_str!("fixtures/machine/temporal-adequacy.tes");
    fs::write(&path, source).unwrap();
    let report = |view, depth, fairness| {
        query(
            root,
            &[
                view,
                "machine.tes",
                "--machine",
                "check",
                "--trigger",
                "waiting",
                "--goal",
                "delivered",
                "--max-depth",
                depth,
                "--max-steps",
                "30",
                "--fairness",
                fairness,
            ],
        )
    };
    let manifest = report("manifest", "2", "Reply is selected");
    let assumptions = report("assumptions", "2", "Reply is selected");
    let machine = &manifest["evidence"]["machine"];
    assert_eq!(manifest["schema"], "tessera.assurance-manifest");
    assert_eq!(assumptions["schema"], "tessera.assumptions");
    assert!(assumptions.get("evidence").is_none());
    assert!(manifest["context_id"].is_string());
    assert_eq!(manifest["context_id"], machine["context_id"]);
    assert_eq!(manifest["context_id"], assumptions["context_id"]);
    assert_eq!(manifest["snapshot"], machine["subject"]["snapshot"]);
    assert_eq!(manifest["assumptions"]["query"], machine["query"]);
    assert_eq!(assumptions["assumptions"]["query"]["max_depth"], 2);
    assert_eq!(
        assumptions["assumptions"]["environmental_declarations"],
        "caller_declared_unverified"
    );
    assert!(
        obligations(&assumptions)
            .iter()
            .any(|entry| entry["kind"] == "eventuality" && entry["status"] == "unverified")
    );
    assert_ne!(
        manifest["context_id"],
        report("manifest", "1", "Reply is selected")["context_id"]
    );
    assert_ne!(
        manifest["context_id"],
        report("manifest", "2", "Retry is selected")["context_id"]
    );

    let edited = source.replace("Ready()\n", "Stranded()\n");
    assert_ne!(edited, source);
    fs::write(&path, edited).unwrap();
    let changed = report("manifest", "2", "Reply is selected");
    assert_ne!(manifest["snapshot"], changed["snapshot"]);
    assert_ne!(manifest["context_id"], changed["context_id"]);
    assert_eq!(
        changed["evidence"]["machine"]["temporal"]["trigger"]["status"],
        "unreachable"
    );
}

#[test]
fn liveness_manifest_binds_each_checked_assumption_snapshot_and_bounds() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let path = root.join("machine.tes");
    let source = include_str!("fixtures/machine/conditional-shipment.tes");
    fs::write(&path, source).unwrap();
    let report = |view, step, depth, steps, fairness: &[&str]| {
        let mut args = vec![
            view,
            "machine.tes",
            "--machine",
            "liveness",
            "--step",
            step,
            "--max-depth",
            depth,
            "--max-steps",
            steps,
        ];
        for name in fairness {
            args.extend(["--fairness", name]);
        }
        query(root, &args)
    };
    let fairness = ["providerAnswers", "retryScheduled"];
    let manifest = report("manifest", "stepLoss", "3", "30", &fairness);
    let assumptions = report("assumptions", "stepLoss", "3", "30", &fairness);
    let machine = &manifest["evidence"]["machine"];
    let liveness = &machine["liveness"];
    assert_eq!(manifest["context_id"], machine["context_id"]);
    assert_eq!(manifest["context_id"], assumptions["context_id"]);
    assert_eq!(manifest["snapshot"], machine["subject"]["snapshot"]);
    assert_eq!(assumptions["assumptions"]["query"], machine["query"]);
    assert_eq!(machine["query"]["fairness"], json!(fairness));
    assert_eq!(machine["query"]["max_depth"], 3);
    assert_eq!(machine["query"]["max_steps"], 30);
    assert!(assumptions.get("evidence").is_none());
    assert_eq!(
        assumptions["assumptions"]["environmental_declarations"],
        "model_predicates_only"
    );
    assert_eq!(
        assumptions["assumptions"]["liveness_conclusion"],
        "terminal_under_declared_fairness"
    );
    assert_eq!(liveness["status"], "assumption_unmet");
    assert_eq!(liveness["unmet_assumptions"], json!(fairness));
    assert_eq!(liveness["witness"]["cycle"][0]["from"], "ProviderLost()");
    assert!(obligations(&assumptions).iter().any(|entry| {
        entry["kind"] == "fairness_in_deployment" && entry["status"] == "unverified"
    }));
    assert!(
        !obligations(&assumptions)
            .iter()
            .any(|entry| entry["kind"] == "eventuality")
    );

    for (step, depth, steps, declarations) in [
        ("step", "3", "30", &fairness[..]),
        ("stepLoss", "2", "30", &fairness[..]),
        ("stepLoss", "3", "31", &fairness[..]),
        ("stepLoss", "3", "30", &fairness[..1]),
        ("stepLoss", "3", "30", &fairness[1..]),
    ] {
        assert_ne!(
            manifest["context_id"],
            report("manifest", step, depth, steps, declarations)["context_id"]
        );
    }

    let unknown = report("assumptions", "stepLoss", "3", "0", &fairness);
    assert_eq!(
        unknown["assumptions"]["liveness_conclusion"],
        "inconclusive"
    );
    assert!(
        obligations(&unknown)
            .iter()
            .any(|entry| { entry["kind"] == "eventuality" && entry["status"] == "inconclusive" })
    );

    let edited = source.replace(
        "(Waiting(true), Reply(true)) → true",
        "(Waiting(true), Reply(false)) → true",
    );
    assert_ne!(edited, source);
    fs::write(&path, edited).unwrap();
    let changed = report("manifest", "stepLoss", "3", "30", &fairness);
    assert_ne!(manifest["snapshot"], changed["snapshot"]);
    assert_ne!(manifest["context_id"], changed["context_id"]);
}

#[test]
fn machine_assurance_retains_history_counterexamples_and_setup_errors() {
    let report = example(&[
        "manifest",
        DUPLICATE,
        "--machine",
        "monitor",
        "--monitor",
        "atMostOneDispatch",
        "--history",
        "monitorEvents",
        "--max-steps",
        "8",
    ]);
    let monitor = &report["evidence"]["machine"]["monitor"];
    assert_eq!(monitor["status"], "counterexample");
    assert_eq!(monitor["prefix"][5]["commands"][0], "Dispatch()");
    assert_eq!(report["assumptions"]["query"]["history"], "monitorEvents");
    assert_eq!(report["assumptions"]["query"]["max_steps"], 8);

    let report = output(
        command(Path::new(env!("CARGO_MANIFEST_DIR"))).args([
            "assurance",
            "manifest",
            TEMPORAL,
            "--machine",
            "check",
            "--trigger",
            "absent",
            "--goal",
            "delivered",
            "--max-depth",
            "2",
            "--max-steps",
            "30",
        ]),
        1,
    );
    assert_eq!(report["status"], "unavailable");
    assert!(
        report["setup_error"]
            .as_str()
            .unwrap()
            .contains("no local machine definition 'absent'")
    );
    assert!(report.get("evidence").is_none());
}

#[test]
fn bounded_observations_and_negative_witnesses_are_not_proofs() {
    let strong = example(&[
        "manifest",
        RECEIPTS,
        "--only",
        "strong",
        "--account",
        "account:owner",
    ]);
    assert_eq!(strong["schema"], "tessera.assurance-manifest");
    assert_eq!(strong["version"], 1);
    assert_eq!(strong["subject"]["definition"], "strong");
    assert_eq!(strong["subject"]["edition"], "1");
    assert_eq!(strong["evidence"]["proof"]["status"], "unsupported");
    let adequacy = &strong["assumptions"]["adequacy"];
    assert_eq!(adequacy["status"], "no_findings_in_bounds");
    assert_eq!(adequacy["bounds"]["max_inputs"], 128);
    assert_eq!(adequacy["inputs_exhaustive"], false);
    assert_eq!(
        strong["evidence"]["adequacy"]["counts"]["implementation_ok"],
        5
    );
    assert_eq!(
        strong["evidence"]["adequacy"]["counts"]["implementation_err"],
        5
    );
    assert!(
        obligations(&strong)
            .iter()
            .any(|item| item["kind"] == "specification_adequacy")
    );

    let weak = example(&[
        "manifest",
        RECEIPTS,
        "--only",
        "weak",
        "--account",
        "account:owner",
    ]);
    let assumptions = example(&[
        "assumptions",
        RECEIPTS,
        "--only",
        "weak",
        "--account",
        "account:owner",
    ]);
    assert_eq!(assumptions["schema"], "tessera.assumptions");
    assert!(assumptions.get("evidence").is_none());
    for key in [
        "snapshot",
        "subject",
        "assumptions",
        "unresolved_obligations",
    ] {
        assert_eq!(weak[key], assumptions[key]);
    }
    assert_eq!(weak["snapshot"], strong["snapshot"]);
    let adequacy = &weak["assumptions"]["adequacy"];
    assert_eq!(adequacy["status"], "findings");
    let account = adequacy["findings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|finding| finding["finding"] == "unrelated_account")
        .unwrap();
    let witness =
        &weak["evidence"]["adequacy"]["findings"][account["index"].as_u64().unwrap() as usize];
    assert_eq!(witness["kind"], "unrelated_account");
    assert_eq!(witness["evidence"], "witness");
    assert_ne!(
        witness["witness"]["input"][0],
        witness["witness"]["other_account_input"][0]
    );
}

#[test]
fn finite_conflicts_and_search_exhaustion_stay_distinct() {
    let closed = example(&["manifest", RECEIPTS, "--only", "closed"]);
    assert_eq!(
        closed["evidence"]["adequacy"]["findings"][0]["kind"],
        "conflicting_requirements"
    );
    assert_eq!(
        closed["evidence"]["adequacy"]["findings"][0]["evidence"],
        "exhaustive_finite"
    );
    assert_eq!(
        closed["assumptions"]["source_clauses"][0]["kind"],
        "requires"
    );
    assert_eq!(closed["assumptions"]["source_clauses"][0]["line"], 25);
    assert_eq!(
        closed["assumptions"]["specification_authority"],
        "not_checked"
    );

    let beyond = example(&["assumptions", RECEIPTS, "--only", "beyondSamples"]);
    assert_eq!(beyond["assumptions"]["adequacy"]["status"], "inconclusive");
    assert!(obligations(&beyond).iter().any(|item| {
        item["status"] == "inconclusive" && item["finding"]["evidence"] == "bounded_absence"
    }));
}

#[test]
fn provider_review_does_not_bind_a_provider_or_exercise_a_runtime_check() {
    let denied = example(&["manifest", RECEIPTS, "--only", "authority"]);
    let authority = &denied["assumptions"]["adequacy"];
    assert_eq!(authority["required_authority"], json!(["io.stdout"]));
    assert_eq!(authority["execution_grants"], json!([]));
    assert_eq!(authority["findings"][0]["finding"], "authority_gap");
    assert_eq!(authority["findings"][0]["evidence"], "static_requirement");
    assert_eq!(denied["evidence"]["adequacy"]["counts"]["inputs"], 0);
    let provider = &denied["assumptions"]["external_providers"][0];
    assert_eq!(provider["definition"], "printOrFail");
    assert_eq!(provider["status"], "unbound");
    assert!(provider["implementation_version"].is_null());

    let allowed = example(&[
        "assumptions",
        RECEIPTS,
        "--only",
        "authority",
        "--allow",
        "io.stdout",
    ]);
    assert_eq!(allowed["assumptions"]["adequacy"]["status"], "inconclusive");
    assert_eq!(allowed["assumptions"]["adequacy"]["findings"], json!([]));
    assert_eq!(
        allowed["assumptions"]["adequacy"]["execution_grants"],
        json!([])
    );
    assert!(
        obligations(&allowed)
            .iter()
            .any(|item| item["kind"] == "external_provider")
    );

    let checked = example(&["manifest", RECEIPTS, "--only", "checked"]);
    let evidence = &checked["evidence"]["adequacy"];
    assert_eq!(evidence["counts"]["implementation_failures"], 1);
    let failure = evidence["findings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|finding| finding["kind"] == "failure_bypasses_guarantees")
        .unwrap();
    assert_eq!(failure["witness"]["failure"]["class"], "arithmetic");
}

#[test]
fn missing_bodies_reports_and_checker_are_machine_readable() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("main.tes"), "use pending (f)\nmain(xs) ← f(xs)\n").unwrap();
    fs::write(root.join("pending.tes"), "pub f(xs) ← ?\n").unwrap();
    let pending = query(root, &["manifest", "main.tes"]);
    assert_eq!(pending["assumptions"]["proof"]["status"], "conditional");
    assert!(
        obligations(&pending)
            .iter()
            .any(|item| item["definition"] == "pending.tes::f")
    );
    let missing = output(
        command(root).args(["assurance", "manifest", "absent.tes"]),
        1,
    );
    assert_eq!(missing["status"], "unavailable");
    assert!(missing["setup_error"].is_string());

    let args = ["assurance", "manifest", CONTRACT, "--require-proof"];
    let repo = Path::new(env!("CARGO_MANIFEST_DIR"));
    let missing = output(command(repo).args(args).arg(root.join("absent.json")), 0);
    assert_eq!(missing["assumptions"]["proof"]["status"], "missing");
    fs::write(root.join("invalid.json"), "{}").unwrap();
    let invalid = output(command(repo).args(args).arg(root.join("invalid.json")), 0);
    assert_eq!(invalid["assumptions"]["proof"]["status"], "invalid");
    let unchecked = output(
        command(repo)
            .env("TESSERA_LEAN", root.join("absent-lean"))
            .args(["assurance", "assumptions", CONTRACT, "--prove"]),
        0,
    );
    assert_eq!(unchecked["assumptions"]["proof"]["status"], "unconfirmed");
    let applications = unchecked["assumptions"]["proof"]["applications"]
        .as_object()
        .unwrap();
    assert!(applications.values().any(|claim| {
        claim["status"] == "unconfirmed"
            && claim["entry_assumptions"] == json!(["AtLeast(3)", "Positive"])
    }));
}

#[test]
#[ignore = "requires Lean 4.36.0"]
fn fresh_proofs_and_ci_receipts_share_real_application_identity() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let main = "use left (first)\nuse right (second)\n\
        main(xs) ← ⟨left: first(xs) ∥ right: second(xs)⟩\n\
        test \"independent\"\n  assert 1 = 1\n";
    fs::write(root.join("main.tes"), main).unwrap();
    fs::write(
        root.join("left.tes"),
        "pub first(xs) ← xs → sort → take 3\n",
    )
    .unwrap();
    fs::write(
        root.join("right.tes"),
        "pub second(xs) ← xs → sort → take 3\n",
    )
    .unwrap();
    let fresh = query(root, &["manifest", "main.tes", "--prove"]);
    let ci = output(
        command(root).args(["test", "--ci", "main.tes", "--prove"]),
        0,
    );
    assert_eq!(fresh["evidence"]["proof"], ci["proof"]);
    let applications = fresh["assumptions"]["proof"]["applications"]
        .as_object()
        .unwrap();
    assert_eq!(applications.len(), 2);
    assert!(
        applications
            .values()
            .all(|item| item["provenance"] == "local_checker")
    );
    fs::write(root.join("ci.json"), ci.to_string()).unwrap();

    let args = ["assumptions", "main.tes", "--require-proof", "ci.json"];
    let from_ci = query(root, &args);
    assert_eq!(from_ci["assumptions"]["proof"]["status"], "confirmed");
    assert_eq!(
        from_ci["assumptions"]["proof"]["prior_report"]["version"],
        2
    );
    assert!(
        from_ci["assumptions"]["proof"]["applications"]
            .as_object()
            .unwrap()
            .values()
            .all(|item| item["provenance"] == "trusted_ci_report")
    );

    fs::write(
        root.join("left.tes"),
        "pub first(xs) ← xs → reverse → sort → take 3\n",
    )
    .unwrap();
    let stale = query(root, &args);
    assert_eq!(stale["assumptions"]["proof"]["status"], "stale");
    assert_ne!(stale["snapshot"], from_ci["snapshot"]);
    assert_eq!(
        obligations(&stale)
            .iter()
            .filter(|item| item["kind"] == "proof_application")
            .count(),
        1
    );
    let reused = query(root, &["manifest", "main.tes", "--reuse-proof", "ci.json"]);
    assert_eq!(reused["evidence"]["proof"]["status"], "confirmed");
    assert_eq!(reused["evidence"]["proof"]["reused"], 1);
    assert_eq!(reused["evidence"]["proof"]["checked"], 1);
    let applications = reused["assumptions"]["proof"]["applications"]
        .as_object()
        .unwrap();
    assert!(
        applications
            .values()
            .any(|item| item["provenance"] == "local_checker")
    );
    assert!(
        applications
            .values()
            .any(|item| item["provenance"] == "trusted_ci_report")
    );
}
