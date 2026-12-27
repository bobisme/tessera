use serde_json::Value;
use std::{fs, path::Path, process::Command};

fn put(root: &Path, file: &str, text: &str) {
    let path = root.join(file);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn ci(root: &Path, args: &[&str], expected_code: i32) -> Value {
    ci_with(
        &mut Command::new(env!("CARGO_BIN_EXE_tessera")),
        root,
        args,
        expected_code,
    )
}

fn ci_with(command: &mut Command, root: &Path, args: &[&str], expected_code: i32) -> Value {
    let output = command
        .current_dir(root)
        .args(["test", "--ci", "--json"])
        .args(args)
        .output()
        .unwrap();
    assert_eq!(
        output.status.code(),
        Some(expected_code),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn bounded_runtime_pass_leaves_required_proof_missing() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    put(
        root,
        "main.tes",
        r#"main(xs) ← xs → sort → take(3)

test "example"
  assert main([3,4,2,1]) = [1,2,3]

property "generated"
  for xs : Vec Int n, k : Int
    requires 0 ≤ k ≤ n
    assert length(xs) = n
"#,
    );
    let args = ["main.tes", "--seed", "73"];
    let baseline = ci(root, &args, 0);
    assert_eq!(baseline, ci(root, &args, 0));
    assert_eq!(baseline["schema"], "tessera.ci-evidence");
    assert_eq!(baseline["version"], 2);
    assert_eq!(baseline["target"], "cpu_unoptimized_native_graph");
    assert_eq!(baseline["outcome"], "passed");
    assert_eq!(baseline["snapshot"]["module"], "main.tes");
    assert_eq!(baseline["tests"]["passed"], 2);
    assert_eq!(baseline["bounds"]["property"]["seed"], 73);
    assert_eq!(baseline["bounds"]["property"]["max_length"], 16);
    assert_eq!(baseline["tests"]["cases"][1]["trials"]["valid"], 100);
    assert_eq!(baseline["entry_analysis"]["status"], "conditional");
    assert!(
        !baseline["entry_analysis"]["runtime_conditions"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(baseline["proof"]["status"], "not_requested");
    assert!(
        !baseline["unresolved_obligations"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(!baseline["proof"]["boundary"].as_str().unwrap().is_empty());
    assert!(!baseline["numerical_policy"].as_str().unwrap().is_empty());

    let required = ["main.tes", "--seed", "73", "--require-proof", "proof.json"];
    let missing = ci(root, &required, 1);
    assert_eq!(missing["outcome"], "failed");
    assert_eq!(missing["test_status"], "passed");
    assert_eq!(missing["tests"], baseline["tests"]);
    assert_eq!(missing["proof"]["status"], "missing");
    put(root, "proof.json", &baseline.to_string());
    assert_eq!(ci(root, &required, 1)["proof"]["status"], "missing");
    put(root, "proof.json", "{}");
    assert_eq!(ci(root, &required, 1)["proof"]["status"], "invalid");
}

#[test]
fn unsupported_and_conditional_evidence_stay_separate() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    put(
        root,
        "main.tes",
        r#"use pending (dependency)
main(xs) ← dependency(xs)

test "independent"
  assert 1 = 1
"#,
    );
    put(root, "pending.tes", "pub dependency(xs) ← ?\n");
    let report = ci(root, &["main.tes", "--prove"], 1);
    assert_eq!(report["test_status"], "passed");
    assert_eq!(report["entry_analysis"]["status"], "conditional");
    assert_eq!(
        report["entry_analysis"]["missing_implementations"][0],
        "pending.tes::dependency"
    );
    assert_eq!(report["proof"]["status"], "conditional");
    assert_eq!(
        report["unresolved_obligations"][0],
        "implement pending.tes::dependency"
    );

    put(
        root,
        "matrix.tes",
        "main(a: Matrix Int m k,b: Matrix Int k n) → Matrix Int m n\n  ← a @ b\n\
         test \"independent\"\n  assert 1 = 1\n",
    );
    let report = ci(root, &["matrix.tes", "--prove"], 1);
    assert_eq!(report["test_status"], "passed", "{report}");
    assert_eq!(report["proof"]["status"], "unsupported");

    put(
        root,
        "unsupported.tes",
        "property \"unknown generator\"\n  for x : Vec Int n\n    assert x = x\n",
    );
    let report = ci(root, &["unsupported.tes"], 1);
    assert_eq!(report["test_status"], "unsupported");
    assert_eq!(report["tests"]["unsupported"], 1);
    assert_eq!(report["proof"]["status"], "missing");
    let report = ci(root, &["absent.tes"], 1);
    assert!(report["snapshot"].is_null());
    assert!(report["tests"].is_null());
    assert!(report["setup_error"].is_string());
}

#[test]
fn nominal_provider_entries_report_unsupported_proofs_without_claiming_missing_bodies() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    put(
        root,
        "main.tes",
        "use std.fs (readText)\ntype Text ← Text(String)\n\
         main(path: String) → Text ← Text(readText(path))\n\
         test \"independent\"\n  assert 1 = 1\n",
    );
    let report = ci(root, &["main.tes", "--prove"], 1);
    assert_eq!(report["tests"]["passed"], 1);
    assert_eq!(report["proof"]["status"], "unsupported", "{report}");
    assert!(report["entry_analysis"].is_null(), "{report}");
}

#[test]
#[ignore = "requires Lean 4.36.0"]
fn a_transitive_edit_invalidates_a_confirmed_proof_even_when_claims_stay_the_same() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    put(
        root,
        "main.tes",
        "use helper (values)\nmain(xs) ← values(xs) → sort → take(3)\n\
         test \"same sorted prefix\"\n  assert main([4,3,1,2]) = [1,2,3]\n",
    );
    put(
        root,
        "helper.tes",
        "use leaf (copy)\npub values(xs) ← copy(xs)\n",
    );
    put(root, "leaf.tes", "pub copy(xs) ← xs\n");
    let confirmed = ci(root, &["main.tes", "--prove"], 0);
    assert_eq!(confirmed["proof"]["status"], "confirmed");
    assert!(
        !confirmed["proof"]["receipts"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    put(root, "proof.json", &confirmed.to_string());
    let args = ["main.tes", "--require-proof", "proof.json"];
    assert_eq!(ci(root, &args, 0)["proof"]["status"], "confirmed");

    let mut incomplete = confirmed.clone();
    incomplete["proof"]["receipts"] = Value::Array(vec![]);
    put(root, "proof.json", &incomplete.to_string());
    assert_eq!(ci(root, &args, 1)["proof"]["status"], "invalid");
    put(root, "proof.json", &confirmed.to_string());

    put(root, "leaf.tes", "pub copy(xs) ← reverse(xs)\n");
    let stale = ci(root, &args, 1);
    assert_eq!(stale["test_status"], "passed");
    assert_eq!(stale["proof"]["status"], "stale");
    assert_eq!(stale["proof"]["receipts"], serde_json::json!([]));
    assert_eq!(
        stale["proof"]["obligations"],
        confirmed["proof"]["obligations"]
    );
    assert_ne!(stale["snapshot"]["source"], confirmed["snapshot"]["source"]);
    assert_eq!(
        ci(root, &["main.tes", "--prove"], 0)["proof"]["status"],
        "confirmed"
    );
}

#[test]
#[ignore = "requires Lean 4.36.0"]
fn independent_applications_reuse_the_same_theorem_selectively() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let entry = "use left (first)\nuse right (second)\n\
        main(xs) ← ⟨left: first(xs) ∥ right: second(xs)⟩\n";
    let passing = "test \"runs on every invocation\"\n  assert 1 = 1\n";
    put(root, "main.tes", &format!("{entry}\n{passing}"));
    put(
        root,
        "left.tes",
        "use leaf (values)\npub first(xs) ← values(xs) → sort → take(3)\n",
    );
    put(root, "right.tes", "pub second(xs) ← xs → sort → take(3)\n");
    put(
        root,
        "leaf.tes",
        "pub values(xs) ← reverse(xs)\nspare(xs) ← xs\n",
    );
    let initial = ci(root, &["main.tes", "--prove"], 0);
    assert_eq!(initial["proof"]["obligations"].as_array().unwrap().len(), 1);
    assert_eq!(
        initial["proof"]["applications"].as_object().unwrap().len(),
        2
    );
    assert_eq!(initial["proof"]["checked"], 2);
    put(root, "proof.json", &initial.to_string());
    let require = ["main.tes", "--require-proof", "proof.json"];

    // Move the relevant declaration, change its formatting and edit another
    // declaration in the same loaded module. Tests must still run.
    put(
        root,
        "leaf.tes",
        "spare(xs) ← sort(xs)\n\npub values(xs) ← reverse(xs)\n",
    );
    put(
        root,
        "main.tes",
        &format!("{entry}\n{}", passing.replace("1 = 1", "1 = 2")),
    );
    let failed = ci(root, &require, 1);
    assert_eq!(failed["test_status"], "failed");
    assert_eq!(failed["proof"]["status"], "confirmed");
    assert_eq!(failed["proof"]["reused"], 2);
    assert_eq!(failed["proof"]["checked"], 0);
    assert_ne!(failed["snapshot"], initial["snapshot"]);

    put(root, "main.tes", &format!("{entry}\n{passing}"));
    put(
        root,
        "leaf.tes",
        "pub values(xs) ← xs → reverse → reverse\n",
    );
    let stale = ci(root, &require, 1);
    assert_eq!(stale["test_status"], "passed");
    assert_eq!(stale["proof"]["status"], "stale");
    assert_eq!(
        stale["proof"]["obligations"],
        initial["proof"]["obligations"]
    );
    assert_eq!(stale["proof"]["receipts"].as_array().unwrap().len(), 1);
    assert_eq!(stale["proof"]["reused"], 1);
    assert_eq!(stale["proof"]["checked"], 0);

    let updates = ci(root, &["main.tes", "--reuse-proof", "proof.json"], 0);
    assert_eq!(updates["proof"]["status"], "confirmed");
    assert_eq!(updates["proof"]["reused"], 1);
    assert_eq!(updates["proof"]["checked"], 1);
    assert!(
        updates["proof"]["receipts"]
            .as_array()
            .unwrap()
            .contains(&stale["proof"]["receipts"][0])
    );
    put(root, "proof.json", &updates.to_string());
    assert_eq!(ci(root, &require, 0)["proof"]["reused"], 2);

    // Rebinding the import to byte-identical code changes the resolved dependency.
    put(
        root,
        "other.tes",
        "pub values(xs) ← xs → reverse → reverse\n",
    );
    put(
        root,
        "left.tes",
        "use other (values)\npub first(xs) ← values(xs) → sort → take(3)\n",
    );
    let rebound = ci(root, &require, 1);
    assert_eq!(rebound["proof"]["status"], "stale");
    assert_eq!(rebound["proof"]["reused"], 1);
}

#[test]
#[ignore = "requires Lean 4.36.0"]
fn rejecting_altered_assumptions_and_admission_policy() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let source = r#"main(xs)
  spec
    requires xs length ≥ 3
  ← xs → sort → take(3)

test "independent"
  assert 1 = 1
"#;
    put(root, "main.tes", source);
    let initial = ci(root, &["main.tes", "--prove"], 0);
    let require = ["main.tes", "--require-proof", "proof.json"];
    for (field, status) in [
        ("/proof/scope/policy", "stale"),
        ("/proof/boundary", "stale"),
        ("/numerical_policy", "stale"),
        ("/runtime_assumptions/0", "stale"),
        ("/proof/receipts/0/application", "invalid"),
        ("/proof/receipts/0/checker", "invalid"),
    ] {
        let mut altered = initial.clone();
        *altered.pointer_mut(field).unwrap() = "changed".into();
        put(root, "proof.json", &altered.to_string());
        let report = ci(root, &require, 1);
        assert_eq!(report["proof"]["status"], status, "{field}: {report}");
        assert_eq!(report["proof"]["receipts"], serde_json::json!([]));
    }
    let mut altered = initial.clone();
    altered["proof"]["receipts"][0]["axioms"] = serde_json::json!(["sorryAx"]);
    put(root, "proof.json", &altered.to_string());
    assert_eq!(ci(root, &require, 1)["proof"]["status"], "invalid");
    put(root, "proof.json", &initial.to_string());

    put(
        root,
        "main.tes",
        &source.replace("length ≥ 3", "length ≥ 4"),
    );
    let changed = ci(root, &require, 1);
    assert_eq!(changed["proof"]["status"], "stale");
    assert_eq!(changed["proof"]["reused"], 0);
    assert_eq!(
        changed["proof"]["obligations"],
        initial["proof"]["obligations"]
    );
    let old = initial["proof"]["applications"]
        .as_object()
        .unwrap()
        .values()
        .next()
        .unwrap();
    let new = changed["proof"]["applications"]
        .as_object()
        .unwrap()
        .values()
        .next()
        .unwrap();
    assert_eq!(old["dependencies"], new["dependencies"]);
    assert_ne!(old["entry_assumptions"], new["entry_assumptions"]);
}

#[cfg(unix)]
#[test]
#[ignore = "requires Lean 4.36.0"]
fn replacing_the_checker_with_the_same_reported_version_is_stale() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    put(
        root,
        "main.tes",
        "main(xs) ← xs → sort → take(3)\n\
        test \"independent\"\n  assert 1 = 1\n",
    );
    let initial = ci(root, &["main.tes", "--prove"], 0);
    put(root, "proof.json", &initial.to_string());
    put(
        root,
        "lean",
        "#!/bin/sh\nexec mise x lean@4.36.0 -- lean \"$@\"\n",
    );
    let wrapper = root.join("lean");
    fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o700)).unwrap();
    let report = ci_with(
        Command::new(env!("CARGO_BIN_EXE_tessera")).env("TESSERA_LEAN", wrapper),
        root,
        &["main.tes", "--require-proof", "proof.json"],
        1,
    );
    assert_eq!(report["proof"]["status"], "stale", "{report}");
    assert_eq!(report["proof"]["reused"], 0);
}

#[test]
#[ignore = "requires Lean 4.36.0"]
fn a_helper_contract_binds_its_local_assumptions() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    put(
        root,
        "main.tes",
        r#"use helper (bounded)
main(xs)
  spec
    requires xs length ≥ 20
  ← bounded(xs)

test "independent"
  assert 1 = 1
"#,
    );
    let helper = r#"pub bounded(xs)
  spec
    requires xs length ≥ 17
    ensures result length = 17
    ensures result smallest-of xs
    ensures result nondecreasing
  ← xs → sort → take(17)
"#;
    put(root, "helper.tes", helper);
    let initial = ci(root, &["main.tes", "--prove"], 0);
    assert_eq!(initial["proof"]["checked"], 1);
    assert_eq!(
        initial["proof"]["receipts"][0]["rule"],
        "StableTop.selection_contract"
    );
    put(root, "proof.json", &initial.to_string());
    let require = ["main.tes", "--require-proof", "proof.json"];
    assert_eq!(ci(root, &require, 0)["proof"]["reused"], 1);

    // Change both the helper's local quota and hypothesis. Lean's theorem
    // quantifies over the quota, so the printed statement stays the same.
    put(root, "helper.tes", &helper.replace("17", "18"));
    let changed = ci(root, &require, 1);
    assert_eq!(changed["proof"]["status"], "stale");
    assert_eq!(
        changed["proof"]["obligations"],
        initial["proof"]["obligations"]
    );
}
