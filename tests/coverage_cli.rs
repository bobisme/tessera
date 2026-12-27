use serde_json::{Value, json};
use std::{
    fmt::Write as _,
    fs,
    path::Path,
    process::{Command, Output},
};

fn cli(root: &Path, args: &[&str], success: bool) -> Output {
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
    output
}

fn report(root: &Path, args: &[&str], success: bool) -> Value {
    serde_json::from_slice(&cli(root, args, success).stdout).unwrap()
}

fn git(root: &Path, args: &[&str]) {
    let output = Command::new("git")
        .current_dir(root)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn baseline(root: &Path) {
    git(root, &["init", "-q"]);
    git(root, &["add", "."]);
    git(
        root,
        &[
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "user.name=Test",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "baseline",
        ],
    );
}

#[test]
fn suggests_only_newly_reached_take_boundaries_for_review() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let source = include_str!("../examples/day1.tes");
    fs::write(root.join("day1.tes"), source).unwrap();
    fs::write(root.join("below.txt"), "1 1 2\n").unwrap();
    fs::write(root.join("equal.txt"), "1 2 3\n").unwrap();
    let args = [
        "coverage",
        "--suggest",
        "day1.tes",
        "--input",
        "below.txt",
        "--input",
        "equal.txt",
        "--public-inputs",
        "--json",
    ];
    let suggestion = report(root, &args, true);
    assert_eq!(suggestion["review_required"], true);
    assert_eq!(suggestion["baseline_cases"], 2);
    assert_eq!(
        suggestion["suggestions"],
        json!([{
            "input": [1, 2, 3, 4],
            "adds": [
                {"slot": 3, "take": 3, "length": "above"},
                {"slot": 6, "take": 3, "length": "above"}
            ],
            "failure_class": null
        }])
    );
    assert_eq!(
        suggestion["remaining"],
        json!([{"slot": 6, "take": 3, "length": "below"}])
    );
    assert_eq!(report(root, &args, true), suggestion);
    assert_eq!(fs::read_dir(root).unwrap().count(), 3);
    assert_eq!(fs::read_to_string(root.join("day1.tes")).unwrap(), source);
    let withheld = cli(
        root,
        &["coverage", "--suggest", "day1.tes", "--json"],
        false,
    );
    assert!(String::from_utf8_lossy(&withheld.stderr).contains("--public-inputs"));
    assert!(withheld.stdout.is_empty());
}

#[test]
fn thresholds_use_exact_fractions_and_distinguish_empty_from_missing() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let mut source = String::new();
    for n in 0..10 {
        writeln!(source, "site{n}(x) ← x + {n}").unwrap();
    }
    let no_tests = source.clone();
    let file = root.join("suite.tes");
    source.push_str("\ntest \"exercised\"\n");
    for n in 0..8 {
        writeln!(source, "  assert site{n}(1) = {}", n + 1).unwrap();
    }
    fs::write(&file, &source).unwrap();
    let args = [
        "test",
        "--coverage",
        "suite.tes",
        "--json",
        "--fail-under",
        "90",
    ];
    let below = report(root, &args, false);
    assert_eq!(below["schema"], "tessera.test-coverage/1");
    assert_eq!(
        below["summary"]["lines"],
        json!({"raw": 10, "eligible":10, "reached":8})
    );
    assert_eq!(below["gate"]["status"], "below_threshold");
    assert_eq!(below["complete"], true);

    source.push_str("  assert site8(1) = 9\n");
    fs::write(&file, &source).unwrap();
    let passed = report(root, &args, true);
    assert_eq!(passed["summary"]["lines"]["reached"], 9);
    assert_eq!(passed["gate"]["status"], "passed");
    let mut stricter = args;
    stricter[5] = "90.01";
    assert_eq!(
        report(root, &stricter, false)["gate"]["status"],
        "below_threshold"
    );
    baseline(root);

    let diff = [
        "coverage",
        "--diff",
        "HEAD",
        "suite.tes",
        "--json",
        "--fail-under",
        "90",
    ];
    let empty = report(root, &diff, true);
    assert_eq!(
        empty["summary"]["lines"],
        json!({"raw":0, "eligible":0, "reached":0})
    );
    assert_eq!(empty["gate"]["status"], "not_applicable");

    fs::write(&file, no_tests).unwrap();
    let missing = report(root, &diff, false);
    assert_eq!(missing["summary"]["lines"]["eligible"], 0);
    assert_eq!(missing["gate"]["status"], "missing_evidence");
    assert_eq!(missing["executions"]["value"], "0");
}

#[test]
fn observes_native_rows_property_draws_and_checked_stops_without_replay() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::write(
        root.join("suite.tes"),
        include_str!("fixtures/coverage/native.tes"),
    )
    .unwrap();
    let args = ["test", "--coverage", "suite.tes", "--json"];
    let observed = report(root, &args, true);
    assert_eq!(observed, report(root, &args, true));
    assert_eq!(observed["executions"]["value"], "103");
    assert_eq!(observed["tests"]["passed"], 4);
    assert_eq!(observed["target"], "cpu_native_test_graph");
    let sites = observed["sites"].as_array().unwrap();
    let site = |name, line, kind| {
        sites
            .iter()
            .find(|s| s["definition"] == name && s["line"] == line && s["kind"] == kind)
            .unwrap()
    };
    assert_eq!(site("keep", 1, "function")["hits"]["value"], "101");
    assert_eq!(site("keep", 3, "requires")["hits"]["value"], "102");
    assert_eq!(
        site("keep", 3, "requires")["checked_failures"]["precondition"]["value"],
        "1"
    );
    assert_eq!(site("keep", 4, "ensures")["hits"]["value"], "101");
    assert_eq!(site("keep", 5, "line")["hits"]["value"], "101");
    assert_eq!(
        site("prefix", 8, "line")["checked_failures"]["bounds"]["value"],
        "1"
    );
    assert_eq!(site("prefix", 9, "line")["hits"]["value"], "0");
    assert!(site("unimplemented", 11, "line")["exclusion"].is_string());
    assert!(site("scalar", 12, "line")["hits"].is_null());
    assert!(!observed.to_string().contains(root.to_str().unwrap()));
}

#[test]
fn reports_structural_ambiguous_unmatched_and_removed_sites_with_local_exports() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let file = root.join("suite.tes");
    let source = "\
stable(x) ← x + 1
removed(x) ← x
items(x) ← [
  x,
  x,
  5
  ]
test \"items\"
  assert items(3) = [3, 3, 5]
";
    fs::write(&file, source).unwrap();
    baseline(root);
    let after = source
        .replace("removed(x) ← x", "added(x) ← x * 2")
        .replace("  5\n", "  6\n")
        .replace("[3, 3, 5]", "[3, 3, 6]");
    fs::write(&file, format!("# move all source coordinates\n{after}")).unwrap();
    let args = [
        "coverage",
        "--diff",
        "HEAD",
        "suite.tes",
        "--json",
        "--html",
        "coverage.html",
        "--lcov",
        "coverage.info",
    ];
    let output = cli(root, &args, true);
    let observed: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("LCOV: Only selected eligible source lines")
    );
    let sites = observed["sites"].as_array().unwrap();
    let status = |line| {
        sites
            .iter()
            .find(|s| s["line"] == line && s["kind"] == "line")
            .unwrap()["baseline"]["status"]
            .as_str()
            .unwrap()
    };
    assert_eq!(status(2), "structural");
    assert_eq!(status(3), "unmatched");
    assert_eq!(status(5), "ambiguous");
    assert_eq!(status(6), "ambiguous");
    assert_eq!(status(7), "unmatched");
    assert!(
        observed["baseline"]["removed"]
            .as_array()
            .unwrap()
            .iter()
            .any(|site| site["definition"] == "removed")
    );
    let html = fs::read_to_string(root.join("coverage.html")).unwrap();
    assert!(html.contains("baseline ambiguous"));
    assert!(html.contains("removed suite.tes:2 removed"));
    assert!(html.contains("LCOV: Only selected eligible source lines"));
    let lcov = fs::read_to_string(root.join("coverage.info")).unwrap();
    assert!(
        lcov.contains(
            "\nSF:suite.tes\nDA:3,0\nDA:5,1\nDA:6,1\nDA:7,1\nLF:4\nLH:3\nend_of_record\n"
        ),
        "{lcov}"
    );
    assert!(!lcov.contains(&format!("{}", root.display())));
    let gate = report(
        root,
        &[
            "coverage",
            "--diff",
            "HEAD",
            "suite.tes",
            "--json",
            "--fail-under",
            "90",
        ],
        false,
    );
    assert_eq!(
        gate["summary"]["lines"],
        json!({"raw":4, "eligible":4, "reached":3})
    );
    assert_eq!(gate["gate"]["status"], "below_threshold");
    cli(root, &args, false);
    assert_eq!(
        fs::read_to_string(root.join("coverage.info")).unwrap(),
        lcov
    );
}

#[test]
fn diff_counts_dependency_drift_and_reports_deleted_modules() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::create_dir(root.join("src")).unwrap();
    fs::write(
        root.join("tessera.toml"),
        "[package]\nname = 'demo'\nversion = '1.0.0'\n",
    )
    .unwrap();
    fs::write(
        root.join("src/lib.tes"),
        "use self.ops (step)\nanswer(x) ← step(x)\ntest \"answer\"\n  assert answer(3) = 4\n",
    )
    .unwrap();
    fs::write(root.join("src/ops.tes"), "pub step(x) ← x + 1\n").unwrap();
    fs::write(root.join("src/old.tes"), "old(x) ← x\n").unwrap();
    baseline(root);
    fs::write(root.join("src/ops.tes"), "pub step(x) ← 1 + x\n").unwrap();
    fs::remove_file(root.join("src/old.tes")).unwrap();
    let observed = report(
        root,
        &["coverage", "--diff", "HEAD", "--json", "--fail-under", "90"],
        true,
    );
    let sites = observed["sites"].as_array().unwrap();
    assert_eq!(
        observed["summary"]["lines"],
        json!({"raw":2, "eligible":2, "reached":2})
    );
    assert!(sites.iter().any(|site| site["definition"] == "answer"
        && site["kind"] == "line"
        && site["baseline"]["status"] == "candidate"
        && site["hits"]["value"] == "1"));
    assert!(
        observed["baseline"]["removed"]
            .as_array()
            .unwrap()
            .iter()
            .any(|site| site["file"] == "src/old.tes")
    );
}

#[test]
fn an_unreadable_baseline_fails_the_gate_even_with_full_current_coverage() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let file = root.join("suite.tes");
    fs::write(&file, b"\xff").unwrap();
    baseline(root);
    fs::write(
        &file,
        "helper(x) ← x\ntest \"helper\"\n  assert helper(1) = 1\n",
    )
    .unwrap();
    let observed = report(
        root,
        &[
            "coverage",
            "--diff",
            "HEAD",
            "suite.tes",
            "--json",
            "--fail-under",
            "90",
        ],
        false,
    );
    assert_eq!(observed["summary"]["lines"]["reached"], 1);
    assert_eq!(observed["gate"]["status"], "missing_evidence");
    assert_eq!(
        observed["baseline"]["unavailable_files"],
        json!(["suite.tes"])
    );
}
