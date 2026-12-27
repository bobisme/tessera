use serde_json::Value;
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

fn fixture(root: &Path) {
    for (path, text) in [
        (
            "tessera.toml",
            include_str!("fixtures/native-integration/tessera.toml"),
        ),
        (
            "grants.toml",
            include_str!("fixtures/native-integration/grants.toml"),
        ),
        (
            "host.txt",
            include_str!("fixtures/native-integration/host.txt"),
        ),
        (
            "src/lib.tes",
            include_str!("fixtures/native-integration/src/lib.tes"),
        ),
        (
            "tessera.permissions.toml",
            include_str!("fixtures/native-integration/tessera.permissions.toml"),
        ),
        (
            "worker/tessera.toml",
            include_str!("fixtures/native-integration/worker/tessera.toml"),
        ),
        (
            "worker/src/lib.tes",
            include_str!("fixtures/native-integration/worker/src/lib.tes"),
        ),
        (
            "tests/integration/effects.tes",
            include_str!("fixtures/native-integration/tests/integration/effects.tes"),
        ),
    ] {
        let file = root.join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    }
}

fn test(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_tessera"))
        .current_dir(root)
        .arg("test")
        .args(args)
        .output()
        .unwrap()
}

fn report(output: Output, code: i32) -> Value {
    assert_eq!(
        output.status.code(),
        Some(code),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    assert!(output.stderr.is_empty(), "{output:?}");
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn unsupported_integration_cases_cannot_pass_the_suite() {
    let dir = tempfile::tempdir().unwrap();
    fixture(dir.path());
    fs::write(
        dir.path().join("tests/integration/property.tes"),
        "property \"unsupported\"\n  for xs : Vec Int n, k : Int\n    assert k = k\n",
    )
    .unwrap();
    let args = ["--integration", "--grants", "grants.toml", "--json"];
    let result = report(test(dir.path(), &args), 1);
    assert_eq!(result["passed"], 5);
    assert_eq!(result["unsupported"], 1);
}

#[test]
fn integration_keeps_a_classified_signature() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fixture(root);
    fs::write(
        root.join("tests/integration/classified.tes"),
        r#"use std.io (tryPrint)
disclose(x: Secret String) → Result Unit IOError ← tryPrint(x)

test "classified helper"
  assert isOk(disclose("synthetic-fixture-value"))
"#,
    )
    .unwrap();
    let args = ["--integration", "--grants", "grants.toml", "--json"];
    let result = report(test(root, &args), 1);
    assert_eq!(result["passed"], 5);
    assert_eq!(result["failed"], 1);
    assert!(result["cases"].as_array().unwrap().iter().any(|case| {
        case["status"] == "failed"
            && case["detail"]
                .as_str()
                .is_some_and(|detail| detail.contains("Secret"))
    }));
    assert!(!result.to_string().contains("synthetic-fixture-value"));
}

#[test]
fn integration_uses_isolated_virtual_providers_and_is_separate_from_pure_suites() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fixture(root);

    let unit = report(test(root, &["--json"]), 0);
    assert_eq!(unit["suite"], "unit");
    assert_eq!(unit["passed"], 1);
    let list = report(test(root, &["--integration", "--list", "--json"]), 0);
    let cases = list.as_array().unwrap();
    assert_eq!(cases.len(), 5);
    assert_eq!(cases[0]["module"], "tests/integration/effects");
    assert_eq!(cases[4]["row"]["value"], "seed fixture");

    let args = ["--integration", "--grants", "grants.toml", "--json"];
    let integration = report(test(root, &args), 0);
    assert_eq!(integration["suite"], "integration");
    assert_eq!(integration["passed"], 5);
    assert_eq!(integration["cases"][0]["id"], cases[0]);
    assert_eq!(integration, report(test(root, &args), 0));
    assert!(!root.join("seed").exists());
    assert!(!root.join("scratch").exists());

    fs::write(root.join("tests/integration/broken.tes"), "not a module\n").unwrap();
    assert_eq!(unit, report(test(root, &["--json"]), 0));
    let ci = report(test(root, &["--ci", "--json"]), 0);
    assert_eq!(ci["tests"], unit);
    let coverage = report(test(root, &["--coverage", "--json"]), 0);
    assert_eq!(coverage["tests"]["cases"], unit["cases"]);
    let mutation = report(test(root, &["--mutate", "--json"]), 0);
    assert_eq!(mutation["suite"], "mutation");
    assert_eq!(mutation["baseline_cases"], 1);
    assert!(!test(root, &args).status.success());
}

#[test]
fn integration_and_grant_options_do_not_compose_with_other_modes() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fixture(root);
    for mode in ["--ci", "--doc", "--spec", "--mutate", "--coverage"] {
        for args in [
            vec![mode, "--integration", "--grants", "missing.toml"],
            vec!["--integration", "--list", mode],
            vec![mode, "--grants", "missing.toml"],
        ] {
            let output = test(root, &args);
            assert!(!output.status.success(), "{args:?}: {output:?}");
            assert!(output.stdout.is_empty(), "{args:?}: {output:?}");
            assert!(
                String::from_utf8_lossy(&output.stderr).contains("usage:"),
                "{args:?}: {output:?}"
            );
        }
    }
    for options in [
        &["--list", "--grants", "missing.toml"][..],
        &["--seed", "0", "--grants", "missing.toml"],
        &["--prove", "--grants", "missing.toml"],
        &["--require-proof", "proof.json", "--grants", "missing.toml"],
    ] {
        let mut args = vec!["--integration"];
        args.extend_from_slice(options);
        let output = test(root, &args);
        assert!(!output.status.success(), "{args:?}: {output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("usage:"),
            "{args:?}: {output:?}"
        );
    }
}

#[test]
fn grants_are_explicit_and_files_do_not_authorize_reads() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fixture(root);
    for (args, expected) in [
        (vec!["--integration", "absent"], "requires --grants FILE"),
        (
            vec!["--integration", "--grants", "missing.toml"],
            "missing.toml",
        ),
        (vec!["--grants", "grants.toml"], "usage:"),
        (
            vec!["--integration", "--ci", "--grants", "grants.toml"],
            "usage:",
        ),
    ] {
        let output = test(root, &args);
        assert!(!output.status.success());
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(expected),
            "{output:?}"
        );
    }
    let args = ["--integration", "--grants", "deny.toml", "--json"];
    fs::write(root.join("deny.toml"), "[files]\nseed = 'original'\n").unwrap();
    let output = test(root, &args);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("missing field `grants`"));

    fs::write(
        root.join("deny.toml"),
        "[grants]\n[files]\nseed = 'original'\n",
    )
    .unwrap();
    let denied = report(test(root, &args), 1);
    let failure = &denied["cases"][1]["failure"];
    assert_eq!(failure["class"], "host_operation");
    assert_eq!(failure["operation"], "readText");
    assert_eq!(failure["message"], "readText: Denied");
    assert_eq!(
        failure["declaration"]["file"],
        "tests/integration/effects.tes"
    );

    let config = fs::read_to_string(root.join("grants.toml")).unwrap();
    fs::write(
        root.join("deny.toml"),
        config.replace("stdout = true\n", ""),
    )
    .unwrap();
    let no_stdout = report(test(root, &args), 1);
    assert_eq!(no_stdout["failed"], 1);
    assert_eq!(no_stdout["cases"][0]["failure"]["operation"], "assert");
    assert_eq!(no_stdout["passed"], 4);
}

#[test]
fn failed_assertions_stop_the_current_case_and_table_rows_compare_whole_expressions() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fixture(root);
    fs::write(
        root.join("tests/integration/effects.tes"),
        r#"use std.fs (readText)
identity(flag) ← flag

test "stop before an ungranted call"
  assert false
  _ ← readText("ungranted")

test identity
  false ⇒ false or true
  true ⇒ false or true
"#,
    )
    .unwrap();
    let outcome = report(
        test(
            root,
            &["--integration", "--grants", "grants.toml", "--json"],
        ),
        1,
    );
    assert_eq!(outcome["failed"], 2);
    assert_eq!(outcome["passed"], 1);
    let expected = [
        "assertion was false",
        "assertion was false: left false, right true",
    ];
    for (case, message) in outcome["cases"].as_array().unwrap().iter().zip(expected) {
        assert_eq!(case["failure"]["operation"], "assert");
        assert_eq!(case["failure"]["message"], message);
    }
}
