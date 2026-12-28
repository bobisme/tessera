use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

fn command(root: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_tessera"))
        .current_dir(root)
        .args(["case", "repair"])
        .args(args)
        .output()
        .unwrap()
}

fn fixture_dir() -> &'static Path {
    Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/repair"
    ))
}

fn report(root: &Path, args: &[&str], passed: bool) -> Value {
    let output = command(root, args);
    assert!(
        output.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report = serde_json::from_slice::<Value>(&output.stdout).unwrap();
    assert_eq!(output.status.success(), passed, "{report:#}");
    assert_eq!(report["schema_version"], 1);
    report
}

#[test]
fn shrinks_only_inputs_that_keep_the_failure_and_are_valid_for_the_oracle() {
    let report = report(
        fixture_dir(),
        &[
            "numbers-broken.tes",
            "numbers-candidate.tes",
            "numbers-reference.tes",
            "numbers.json",
            "--public",
        ],
        true,
    );
    assert_eq!(report["verdict"], "passed");
    assert_eq!(report["checked_failure_fixtures"], 1);
    assert_ne!(report["baseline_snapshot"], report["candidate_snapshot"]);
    let witness = &report["fixtures"][0];
    let original = &witness["original"];
    let minimized = &witness["minimized"];
    assert_eq!(
        minimized["input"]["values"],
        json!([i64::MAX, 1, -1]),
        "removing -1 retains overflow but makes the reference fail too"
    );
    assert_eq!(original["baseline"]["failure"]["class"], "arithmetic");
    assert_eq!(
        original["baseline"]["failure"]["declaration"],
        minimized["baseline"]["failure"]["declaration"]
    );
    assert_eq!(minimized["candidate"], minimized["reference"]);
    assert!(report["fixtures"][1].get("minimized").is_none());
}

#[test]
fn shrinks_histories_without_switching_to_the_same_class_at_another_source_site() {
    let checked = report(
        fixture_dir(),
        &[
            "history-broken.tes",
            "history-candidate.tes",
            "history-reference.tes",
            "history.json",
            "--public",
        ],
        true,
    );
    assert_eq!(checked["checked_failure_fixtures"], 2);
    let first = &checked["fixtures"][0];
    let second = &checked["fixtures"][1];
    assert_eq!(first["minimized"]["input"]["events"], json!([1, 2]));
    assert_eq!(second["minimized"]["input"]["events"], json!([2]));
    let failure = |trial: &Value| trial["baseline"]["failure"].clone();
    assert_eq!(failure(&first["original"]), failure(&first["minimized"]));
    assert_eq!(failure(&second["original"]), failure(&second["minimized"]));
    let authorized = failure(&first["minimized"]);
    let pending = failure(&second["minimized"]);
    assert_eq!(authorized["class"], pending["class"]);
    assert_eq!(authorized["operation"], pending["operation"]);
    assert_ne!(authorized["declaration"], pending["declaration"]);

    let denied = report(
        fixture_dir(),
        &[
            "history-broken.tes",
            "history-broken.tes",
            "history-reference.tes",
            "history.json",
            "--public",
        ],
        false,
    );
    assert_eq!(denied["verdict"], "failed");
    for index in [0, 1] {
        let fixture = &denied["fixtures"][index];
        assert_eq!(fixture["original"]["verdict"], "failed");
        assert_eq!(fixture["minimized"]["candidate"]["status"], "failed");
    }
    assert_eq!(denied["fixtures"][2]["original"]["verdict"], "passed");
}

#[test]
fn refuses_provider_and_secret_entries_before_reporting_inputs() {
    let root = tempfile::tempdir().unwrap();
    fs::write(
        root.path().join("secret.tes"),
        "main(xs: Seq (Secret String)) → Int ← 1\n",
    )
    .unwrap();
    fs::write(
        root.path().join("effect.tes"),
        "use std.io (print)\nmain(xs: Seq Int) → Result Unit IOError ← print(\"effect\")\n",
    )
    .unwrap();
    let reference = fixture_dir().join("history-reference.tes");
    let fixtures = fixture_dir().join("history.json");
    let mut args = [
        reference.to_str().unwrap(),
        "secret.tes",
        reference.to_str().unwrap(),
        fixtures.to_str().unwrap(),
        "--public",
    ];
    for (candidate, reason) in [
        ("secret.tes", "cannot disclose Secret"),
        ("effect.tes", "provider operations are unsupported"),
    ] {
        args[1] = candidate;
        let output = command(root.path(), &args);
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        let error = String::from_utf8(output.stderr).unwrap();
        assert!(error.contains(reason), "{error}");
    }
    let output = command(root.path(), &args[..4]);
    assert!(!output.status.success());
    assert!(
        String::from_utf8(output.stderr)
            .unwrap()
            .contains("--public")
    );
}

#[test]
fn cannot_pass_when_the_reference_fails() {
    let checked = report(
        fixture_dir(),
        &[
            "numbers-broken.tes",
            "numbers-candidate.tes",
            "numbers-broken.tes",
            "numbers.json",
            "--public",
        ],
        false,
    );
    assert_eq!(checked["verdict"], "inconclusive");
    assert_eq!(checked["checked_failure_fixtures"], 0);
    assert_eq!(
        checked["fixtures"][0]["original"]["reference"]["failure"]["class"],
        "arithmetic"
    );
}

#[test]
fn a_candidate_that_fixes_only_the_reduction_still_fails() {
    let root = tempfile::tempdir().unwrap();
    fs::write(
        root.path().join("partial.tes"),
        "main(xs: Vec I64 n) → ⟨total: I64⟩ ← ⟨total: xs → take(3) → reverse → sum⟩\n",
    )
    .unwrap();
    let fixtures = fixture_dir();
    let file = |name| fixtures.join(name).to_str().unwrap().to_owned();
    let checked = report(
        root.path(),
        &[
            &file("numbers-broken.tes"),
            "partial.tes",
            &file("numbers-reference.tes"),
            &file("numbers.json"),
            "--public",
        ],
        false,
    );
    assert_eq!(checked["verdict"], "failed");
    assert_eq!(checked["fixtures"][0]["original"]["verdict"], "failed");
    assert_eq!(checked["fixtures"][0]["minimized"]["verdict"], "passed");
    assert_eq!(checked["fixtures"][1]["original"]["verdict"], "passed");
}

#[test]
fn reports_the_dependency_declaration_and_package_call() {
    let root = tempfile::tempdir().unwrap();
    for (package, manifest, module, source) in [
        (
            "app",
            "[package]\nname='app'\nversion='0.1.0'\n[dependencies]\nreadings={path='../readings'}\n",
            "main.tes",
            "use readings (total)\nmain(xs: Vec I64 n) → ⟨total: I64⟩ ← ⟨total: total(xs)⟩\n",
        ),
        (
            "readings",
            "[package]\nname='readings'\nversion='0.1.0'\n",
            "lib.tes",
            "pub total(xs: Vec I64 n) → I64 ← xs → scanSum → reverse → take(1) → sum\n",
        ),
    ] {
        let dir = root.path().join(package);
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::write(dir.join("tessera.toml"), manifest).unwrap();
        fs::write(dir.join("src").join(module), source).unwrap();
    }
    let fixtures = fixture_dir();
    let file = |name| fixtures.join(name).to_str().unwrap().to_owned();
    let checked = report(
        root.path(),
        &[
            "app",
            &file("numbers-candidate.tes"),
            &file("numbers-reference.tes"),
            &file("numbers.json"),
            "--public",
        ],
        true,
    );
    let failure = &checked["fixtures"][0]["minimized"]["baseline"]["failure"];
    assert!(
        failure["declaration"]["file"]
            .as_str()
            .unwrap()
            .ends_with("/readings/src/lib.tes")
    );
    assert!(
        failure["call"]["file"]
            .as_str()
            .unwrap()
            .ends_with("/app/src/main.tes")
    );
}

#[test]
fn runs_real_vectors_with_the_declared_f32_arithmetic() {
    let root = tempfile::tempdir().unwrap();
    for (path, calculation) in [
        ("broken.tes", "(sum xs) × 0.5"),
        ("candidate.tes", "sum (xs × 0.5)"),
        ("reference.tes", "sum (xs / 2)"),
    ] {
        fs::write(
            root.path().join(path),
            format!("total(xs: Vec F32 n) → F32\n  ← {calculation}\n"),
        )
        .unwrap();
    }
    fs::write(
        root.path().join("real.json"),
        r#"[{"name":"F32 overflow","input":{"kind":"f64_vector","values":[0,3e38,3e38]}}]"#,
    )
    .unwrap();
    let checked = report(
        root.path(),
        &[
            "broken.tes",
            "candidate.tes",
            "reference.tes",
            "real.json",
            "--public",
        ],
        true,
    );
    let witness = &checked["fixtures"][0]["minimized"];
    assert_eq!(witness["input"]["values"], json!([3e38, 3e38]));
    assert_eq!(witness["baseline"]["failure"]["class"], "arithmetic");
}

#[test]
fn generates_nearby_bounds_and_reports_failed_candidates_without_applying_edits() {
    let root = tempfile::tempdir().unwrap();
    let broken = fixture_dir().join("quota-broken.tes");
    let baseline = fs::read_to_string(broken).unwrap();
    let path = root.path().join("original.tes");
    fs::write(&path, &baseline).unwrap();
    let files = fixture_dir();
    let reference = files.join("quota-reference.tes");
    let inputs = files.join("quota.json");
    let args = [
        "--generate",
        "original.tes",
        reference.to_str().unwrap(),
        inputs.to_str().unwrap(),
        "--public",
    ];
    let generated = report(root.path(), &args, true);
    let proposals = generated["candidates"].as_array().unwrap();
    assert_eq!(proposals.len(), 2, "{generated:#}");
    let repaired = &proposals[0];
    assert_eq!(repaired["edit"]["before"], "3");
    assert_eq!(repaired["edit"]["replacement"], "2");
    assert_eq!(repaired["cause"]["class"], "bounds");
    assert_eq!(repaired["check"]["report"]["verdict"], "passed");
    let rejected = &proposals[1];
    assert_eq!(rejected["edit"]["replacement"], "4");
    let rejected = &rejected["check"]["report"];
    assert_eq!(rejected["verdict"], "failed");
    assert_eq!(
        rejected["fixtures"][0]["original"]["candidate"]["failure"]["class"],
        "bounds"
    );
    assert_eq!(
        rejected["fixtures"][1]["original"]["candidate"]["status"],
        "returned"
    );
    assert_eq!(rejected["fixtures"][1]["original"]["verdict"], "failed");
    assert_eq!(fs::read_to_string(path).unwrap(), baseline);
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
}

#[test]
fn generates_operator_repairs_in_package_overlays_and_rechecks_reduced_histories() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    fs::create_dir(dir.join("src")).unwrap();
    fs::write(
        dir.join("tessera.toml"),
        "[package]\nname='history'\nversion='0.1.0'\n",
    )
    .unwrap();
    let source = "advance(state, event) ← state + event\nmain(events: Seq I64) → I64 ← fold(advance, 1, events)\n";
    let entry = dir.join("src/main.tes");
    fs::write(&entry, source).unwrap();
    let reference = tempfile::tempdir().unwrap();
    let reference_entry = reference.path().join("reference.tes");
    fs::write(
        &reference_entry,
        "main(events: Seq I64) → I64 ← fold(update, 1, events)\nupdate(state, event) ← state - event\n",
    )
    .unwrap();
    fs::write(
        dir.join("events.json"),
        r#"[{"name":"overflow","input":{"kind":"event_history","events":[0,9223372036854775807,0]}}]"#,
    )
    .unwrap();
    let generated = report(
        dir,
        &[
            "--generate",
            ".",
            reference_entry.to_str().unwrap(),
            "events.json",
            "--public",
        ],
        true,
    );
    let candidates = generated["candidates"].as_array().unwrap();
    assert_eq!(candidates.len(), 2, "{generated:#}");
    assert_eq!(candidates[0]["edit"]["before"], "+");
    assert_eq!(candidates[0]["edit"]["replacement"], "-");
    let trials = &candidates[0]["check"]["report"]["fixtures"][0];
    assert_eq!(trials["original"]["verdict"], "passed");
    assert_eq!(trials["minimized"]["verdict"], "passed");
    assert_eq!(trials["minimized"]["input"]["events"], json!([i64::MAX]));
    assert_eq!(candidates[1]["check"]["report"]["verdict"], "failed");
    assert_eq!(fs::read_to_string(entry).unwrap(), source);
}

#[test]
fn reports_an_unrepairable_failure_without_presenting_a_passing_candidate() {
    let generated = report(
        fixture_dir(),
        &[
            "--generate",
            "numbers-broken.tes",
            "numbers-reference.tes",
            "numbers.json",
            "--public",
        ],
        false,
    );
    assert_eq!(generated["verdict"], "inconclusive");
    assert_eq!(generated["candidates"], json!([]));
    let minimized = &generated["evidence"][0]["minimized"];
    assert_eq!(minimized["baseline"]["failure"]["operation"], "scanSum");
    assert_eq!(minimized["input"]["values"], json!([i64::MAX, 1, -1]));
}

#[test]
fn an_error_returned_by_any_entry_is_a_failure() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    for name in ["main", "size"] {
        let source = |long: &str| {
            format!(
                "{name}(events: Seq Int) → Result Int String ← if length(events) > 1 then {long} else Ok(length(events))\n"
            )
        };
        fs::write(dir.join("broken.tes"), source("Err(\"long\")")).unwrap();
        fs::write(dir.join("fixed.tes"), source("Ok(length(events))")).unwrap();
        fs::write(
            dir.join("events.json"),
            r#"[{"name":"three","input":{"kind":"event_history","events":[1,2,3]}}]"#,
        )
        .unwrap();
        let paths = [
            "broken.tes",
            "fixed.tes",
            "fixed.tes",
            "events.json",
            "--public",
        ];
        let checked = report(dir, &paths, true);
        assert_eq!(checked["checked_failure_fixtures"], 1, "{name}");
        let baseline = &checked["fixtures"][0]["original"]["baseline"];
        assert_eq!(baseline["failure"]["class"], "returned_error", "{name}");
        let minimized = &checked["fixtures"][0]["minimized"]["input"]["events"];
        assert_eq!(minimized.as_array().unwrap().len(), 2, "{name}");
    }
}

#[test]
fn generates_nearby_numeric_arguments_of_the_failing_operation() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    fs::write(
        dir.join("broken.tes"),
        "step(state, event) ← quotient(event, 0)\nmain(events: Seq Int) → Int ← fold(step, 0, events)\n",
    )
    .unwrap();
    fs::write(
        dir.join("reference.tes"),
        "step(state, event) ← event\nmain(events: Seq Int) → Int ← fold(step, 0, events)\n",
    )
    .unwrap();
    fs::write(
        dir.join("events.json"),
        r#"[{"name":"division","input":{"kind":"event_history","events":[5,9]}}]"#,
    )
    .unwrap();
    let generated = report(
        dir,
        &[
            "--generate",
            "broken.tes",
            "reference.tes",
            "events.json",
            "--public",
        ],
        true,
    );
    let candidates = generated["candidates"].as_array().unwrap();
    let numeric = candidates
        .iter()
        .find(|candidate| candidate["edit"]["before"] == "0")
        .expect("literal divisor candidate");
    assert_eq!(numeric["edit"]["replacement"], "1");
    assert_eq!(numeric["check"]["report"]["verdict"], "passed");
}
