use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

fn cli(root: &Path, args: &[&str], success: bool) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .current_dir(root)
        .args(args)
        .output()
        .unwrap();
    assert_eq!(
        output.status.success(),
        success,
        "{args:?}: {}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    if !success && output.stdout.is_empty() {
        String::from_utf8(output.stderr).unwrap()
    } else {
        String::from_utf8(output.stdout).unwrap()
    }
}

const CHECKS: &str = "\
property \"dependent index\"
  for values : Vec Int size, count : Int
    requires 0 ≤ count ≤ length(values)
    assert length(values) = size
    assert count ≤ size

property \"bounded rejection\"
  for xs : Vec Int n, k : Int
    requires 0 ≤ k ≤ n
    requires n > 0
    assert k ≤ n

property \"no valid inputs\"
  for xs : Vec Int n, k : Int
    requires n < 0
    assert false

property \"too few valid inputs\"
  for xs : Vec Int n, k : Int
    requires n = 0
    assert k = k

property \"a checked requirement failure\"
  for xs : Vec Int n, k : Int
    requires 1 ÷ n > 0
    assert false
";

#[test]
fn native_properties_count_constructed_and_rejected_draws() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("checks.tes"), CHECKS).unwrap();
    let args = ["test", "checks.tes", "--json", "--seed", "123"];
    let output = cli(root, &args, false);
    assert_eq!(cli(root, &args, false), output);
    let report: Value = serde_json::from_str(&output).unwrap();
    assert_eq!(report["passed"], 2, "{report}");
    assert_eq!(report["failed"], 0);
    assert_eq!(report["inconclusive"], 3);
    let cases = report["cases"].as_array().unwrap();
    assert_eq!(
        cases[0]["trials"],
        json!({"draws":100,"valid":100,"rejected":0})
    );
    assert_eq!(cases[1]["trials"]["valid"], 100);
    assert!(cases[1]["trials"]["rejected"].as_u64().unwrap() > 0);
    assert_eq!(cases[2]["status"], "inconclusive");
    assert_eq!(
        cases[2]["trials"],
        json!({"draws":256,"valid":0,"rejected":256})
    );
    assert_eq!(cases[3]["status"], "inconclusive");
    assert_eq!(cases[3]["trials"]["rejected"], 256);
    let valid = cases[3]["trials"]["valid"].as_u64().unwrap();
    assert!((1..100).contains(&valid));
    assert_eq!(cases[3]["trials"]["draws"], 256 + valid);
    assert_eq!(cases[4]["status"], "inconclusive");
    assert_eq!(
        cases[4]["trials"],
        json!({"draws":1,"valid":0,"rejected":0})
    );
}

const FAILURE: &str = "\
property \"same failing assertion after shrink\"
  for xs : Vec Int n, k : Int
    requires 0 ≤ k ≤ length xs
    requires 1 < boundedSum(xs) ≤ 8
    assert k ≠ 0
    assert k < n
";

#[test]
fn public_cases_jointly_shrink_and_replay_only_the_same_failure() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir(root.join("src")).unwrap();
    fs::create_dir(root.join("tests")).unwrap();
    fs::write(
        root.join("tessera.toml"),
        "[package]\nname = 'sums'\nversion = '1.0.0'\n",
    )
    .unwrap();
    let helper = "pub boundedSum(xs) ← sum(xs)\n";
    fs::write(root.join("src/lib.tes"), helper).unwrap();
    fs::write(
        root.join("tests/property.tes"),
        format!("use package (boundedSum)\n{FAILURE}"),
    )
    .unwrap();

    let normal = cli(root, &["test", "--json"], false);
    assert!(normal.contains("property assertion failed"), "{normal}");
    assert!(!normal.contains("actual"));
    assert!(!normal.contains("\"input\""));
    assert!(cli(root, &["case", "property", "."], false).contains("--public"));
    let original = cli(
        root,
        &["case", "property", ".", "--public", "--seed", "123"],
        true,
    );
    assert!(!original.contains(root.to_str().unwrap()));
    let case: Value = serde_json::from_str(&original).unwrap();
    assert_eq!(case["entry"]["module"], "tests/property");
    assert_eq!(
        case["generator"],
        json!({"version":"dependent-int-vector/1","seed":123})
    );
    assert_eq!(case["provenance"], json!({"kind":"original","draw":6}));
    assert_eq!(case["input"], json!({"n":2,"xs":[2,2],"k":2}));
    assert_eq!(case["expected_failure"]["kind"], "assertion");
    fs::write(root.join("original.json"), &original).unwrap();
    let minimized = cli(
        root,
        &["case", "shrink", ".", "original.json", "--public"],
        true,
    );
    let mut reduced: Value = serde_json::from_str(&minimized).unwrap();
    assert_eq!(reduced["input"], json!({"n":1,"xs":[2],"k":1}));
    assert_eq!(reduced["provenance"]["original_input"], case["input"]);
    assert_eq!(reduced["expected_failure"], case["expected_failure"]);
    fs::write(root.join("minimized.json"), &minimized).unwrap();
    let replay = ["case", "replay", ".", "minimized.json", "--public"];
    assert!(cli(root, &replay, true).contains("original and minimized"));
    assert!(cli(root, &replay[..4], false).contains("--public"));

    // k=0 satisfies requires, but fails an earlier assertion.
    reduced["input"]["k"] = json!(0);
    fs::write(root.join("minimized.json"), reduced.to_string()).unwrap();
    assert!(cli(root, &replay, false).contains("minimized property failure did not reproduce"));
    reduced["input"]["xs"] = json!([1]);
    fs::write(root.join("minimized.json"), reduced.to_string()).unwrap();
    assert!(cli(root, &replay, false).contains("minimized property failure did not reproduce"));
    reduced["classification"] = json!("private");
    fs::write(root.join("minimized.json"), reduced.to_string()).unwrap();
    assert!(cli(root, &replay, false).contains("invalid public property case schema"));
    fs::write(root.join("minimized.json"), &minimized).unwrap();
    fs::write(
        root.join("src/lib.tes"),
        format!("{helper}# source changed\n"),
    )
    .unwrap();
    assert!(cli(root, &replay, false).contains("source snapshot does not match"));
}

#[test]
fn replay_checks_dependency_bindings_even_when_all_files_are_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for name in ["app", "left", "right"] {
        let package = root.join(name);
        fs::create_dir_all(package.join("src")).unwrap();
        fs::write(
            package.join("tessera.toml"),
            format!("[package]\nname='{name}'\nversion='1.0.0'\n"),
        )
        .unwrap();
        fs::write(package.join("src/lib.tes"), "pub size(xs) ← length(xs)\n").unwrap();
    }
    let app = root.join("app");
    fs::write(app.join("src/lib.tes"), "use a as first\nuse b as second\nproperty \"both\"\n  for xs : Vec Int n, k : Int\n    assert first.size(xs) ≠ second.size(xs)\n").unwrap();
    let bind = |a: &str, b: &str| {
        fs::write(app.join("tessera.toml"),format!("[package]\nname='app'\nversion='1.0.0'\n[dependencies]\na={{path='../{a}'}}\nb={{path='../{b}'}}\n")).unwrap()
    };
    bind("left", "right");
    let case = cli(&app, &["case", "property", ".", "--public"], true);
    fs::write(app.join("case.json"), case).unwrap();
    let replay = ["case", "replay", ".", "case.json", "--public"];
    cli(&app, &replay, true);
    bind("right", "left");
    assert!(cli(&app, &replay, false).contains("source snapshot does not match"));
}

#[test]
fn seeded_draws_after_boundary_cases_are_versioned_and_replayable() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(
        root.join("sampler.tes"),
        "property \"sample\"\n  for xs : Vec Int n, k : Int\n    requires 0 ≤ k ≤ n\n    requires 3 ≤ n ≤ 15\n    assert false\n",
    )
    .unwrap();
    let sample = |seed| {
        let record = cli(
            root,
            &[
                "case",
                "property",
                "sampler.tes",
                "--public",
                "--seed",
                seed,
            ],
            true,
        );
        serde_json::from_str::<Value>(&record).unwrap()
    };
    let mut first = sample("123");
    assert_eq!(first, sample("123"));
    assert_ne!(first["input"], sample("18446744073709551615")["input"]);
    assert_eq!(
        first["provenance"],
        json!({"kind":"original","draw":10}),
        "{first}"
    );
    assert_eq!(
        first["input"],
        json!({"n":4,"xs":[-3,-1,2554568545464571127_i64,-2],"k":2}),
        "{first}"
    );
    let case = root.join("sampler.json");
    fs::write(&case, first.to_string()).unwrap();
    let replay = ["case", "replay", "sampler.tes", "sampler.json", "--public"];
    assert!(cli(root, &replay, true).contains("original input"));
    first["generator"]["seed"] = json!(124);
    fs::write(&case, first.to_string()).unwrap();
    assert!(cli(root, &replay, false).contains("does not match its generator draw"));
    first["generator"]["version"] = json!("dependent-int-vector/99");
    fs::write(&case, first.to_string()).unwrap();
    assert!(cli(root, &replay, false).contains("invalid public property case schema"));
}

#[test]
fn checked_failures_replay_at_the_original_operation_site() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(
        root.join("checked.tes"),
        "divide(n) ← 1 ÷ n\nproperty \"checked\"\n  for xs : Vec Int n, k : Int\n    assert divide(n) = 0\n",
    )
    .unwrap();
    let report = cli(root, &["test", "checked.tes", "--json"], false);
    let report: Value = serde_json::from_str(&report).unwrap();
    let failure = &report["cases"][0]["failure"];
    assert_eq!(failure["class"], "arithmetic");
    assert_eq!(
        failure["message"],
        "checked operation failed in property trial"
    );
    let record = cli(root, &["case", "property", "checked.tes", "--public"], true);
    let mut case: Value = serde_json::from_str(&record).unwrap();
    assert_eq!(case["expected_failure"]["class"], "arithmetic", "{case}");
    assert!(
        case["expected_failure"]["declaration"].is_object(),
        "{case}"
    );
    assert!(case["expected_failure"]["call"].is_object(), "{case}");
    fs::write(root.join("checked.json"), record).unwrap();
    let replay = ["case", "replay", "checked.tes", "checked.json", "--public"];
    assert!(cli(root, &replay, true).contains("original input"));
    case["expected_failure"]["call"]["start"] = json!(0);
    fs::write(root.join("checked.json"), case.to_string()).unwrap();
    assert!(cli(root, &replay, false).contains("original property failure did not reproduce"));
}
