use serde_json::Value;
use std::{fs, path::Path, process::Command};

fn put(root: &Path, file: &str, text: &str) {
    let path = root.join(file);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn ci(root: &Path, args: &[&str], expected_code: i32) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_tessera"))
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
        r#"main(xs) ← xs → sort → take 3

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
    assert_eq!(baseline["version"], 1);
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
main(xs) ← dependency xs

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
        "main(a,b) : Matrix Int m k × Matrix Int k n → Matrix Int m n\n  ← a @ b\n\
         test \"independent\"\n  assert 1 = 1\n",
    );
    let report = ci(root, &["matrix.tes", "--prove"], 1);
    assert_eq!(report["test_status"], "passed", "{report}");
    assert_eq!(report["proof"]["status"], "unsupported");

    put(
        root,
        "unsupported.tes",
        "property \"unknown generator\"\n  for x : Int\n    assert x = x\n",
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
         main(path) : String → Text ← Text(readText(path))\n\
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
        "use helper (values)\nmain(xs) ← values(xs) → sort → take 3\n\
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

    put(root, "leaf.tes", "pub copy(xs) ← reverse xs\n");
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
