use serde_json::Value;
use std::{collections::BTreeMap, fs, path::Path, process::Command};
use tessera::modules::semantic_diff;

fn run(old: &Path, new: &Path) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_tessera"))
        .arg("semantic-diff")
        .args([old, new])
        .output()
        .unwrap()
}

fn review(old: &Path, new: &Path) -> Value {
    let out = run(old, new);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}

fn rows<'a>(value: &'a Value, field: &str) -> &'a [Value] {
    value[field].as_array().unwrap()
}

fn change<'a>(report: &'a Value, name: &str) -> &'a Value {
    rows(report, "definitions")
        .iter()
        .find(|row| row["after"]["name"] == name || row["before"]["name"] == name)
        .unwrap_or_else(|| panic!("missing {name}: {report}"))
}

fn has(row: &Value, aspect: &str) -> bool {
    rows(row, "aspects").iter().any(|fact| fact == aspect)
}

fn package(path: &Path, text: &str) {
    fs::create_dir_all(path.join("src")).unwrap();
    fs::write(
        path.join("tessera.toml"),
        "[package]\nname='review'\nversion='1.0.0'\n",
    )
    .unwrap();
    fs::write(path.join("src/lib.tes"), text).unwrap();
}

#[test]
fn generic_variant_parameters_and_payloads_affect_the_declaration() {
    let root = tempfile::tempdir().unwrap();
    let old = root.path().join("old");
    let new = root.path().join("new");
    package(&old, "pub opaque type Money[currency] ← Cents(Int)\n");
    for source in [
        "pub opaque type Money[currency,ledger] ← Cents(Int)\n",
        "pub opaque type Money[currency] ← Cents(String)\n",
    ] {
        package(&new, source);
        assert!(has(
            change(&review(&old, &new), "Money"),
            "declaration_changed"
        ));
    }
}

#[test]
fn compares_renames_effects_schemas_plans_and_transitive_callers() {
    let fixtures = Path::new("tests/fixtures/semantic-diff");
    let report = review(&fixtures.join("before"), &fixtures.join("after"));
    assert_ne!(report["before"], report["after"]);
    assert_eq!(report["suspension"], "static_possible");
    assert_eq!(rows(&report, "renames").len(), 1);
    let rename = &report["renames"][0];
    assert_eq!(rename["before"]["name"], "count");
    assert_eq!(rename["after"]["name"], "tally");
    assert_eq!(rename["before"]["package"], serde_json::json!(["calc"]));
    assert!(has(change(&report, "tally"), "rename_candidate"));
    assert!(!has(change(&report, "tally"), "declaration_changed"));
    assert_eq!(report["retargeted_exports"][0]["name"], "itemCount");
    assert!(has(change(&report, "useCount"), "dependency_changed"));
    for name in ["summarize", "useSummary"] {
        let caller = change(&report, name);
        assert!(has(caller, "dependency_changed"));
        assert!(!has(caller, "declaration_changed"));
    }
    assert_eq!(
        change(&report, "useSummary")["new"]["dependencies"][0]["target"]["name"],
        "summarize"
    );
    let score = change(&report, "score");
    for aspect in ["declaration_changed", "contracts_changed", "plan_changed"] {
        assert!(has(score, aspect), "{score}");
    }
    assert_eq!(score["new"]["plan"]["status"], "available");
    assert_eq!(
        score["new"]["facts"]["contracts"]["declared"][0],
        "requires length xs > 0"
    );
    let row = change(&report, "Row");
    assert!(has(row, "schema_changed"));
    assert_eq!(row["old"]["facts"]["schema"]["version"], 1);
    assert_eq!(row["new"]["facts"]["schema"]["version"], 2);
    assert!(has(change(&report, "out"), "capabilities_changed"));
    assert!(has(change(&report, "out"), "suspension_changed"));
    assert_eq!(
        change(&report, "out")["new"]["plan"]["frontend"],
        "ordered_scalar"
    );
    assert_eq!(
        report["authority"][0]["package"],
        serde_json::json!(["calc"])
    );
    assert_eq!(
        report["authority"][0]["changed_fields"],
        serde_json::json!(["stdout"])
    );
    assert!(rows(&report["evidence"], "recheck").iter().any(|entry| {
        entry["before"]["name"] == "useSummary"
            && rows(entry, "reasons")
                .iter()
                .any(|reason| reason == "dependency_changed")
    }));
    assert!(!report.to_string().contains(env!("CARGO_MANIFEST_DIR")));
}

#[test]
fn names_a_weaker_specification_and_a_weaker_function_behind_it() {
    let root = tempfile::tempdir().unwrap();
    let old = root.path().join("old");
    let new = root.path().join("new");
    let source = "positive(value: Int) → Bool ← value ≥ 0\n\
        valid(value: Int) → Bool ← positive(value)\n\
        pub guarded(value: Int) → Int\n  spec\n    requires value ≥ 0\n    \
        ensures valid(result)\n  ← value\n";
    package(&old, source);
    for (strong, weak, reason) in [
        ("value\n", "value + 0\n", None),
        (
            "ensures valid(result)",
            "ensures result = result",
            Some("protected_specification_changed"),
        ),
        (
            "Bool ← value ≥ 0",
            "Bool ← value = value",
            Some("protected_dependency_changed"),
        ),
    ] {
        let edited = source.replace(strong, weak);
        assert_ne!(edited, source);
        package(&new, &edited);
        let report = review(&old, &new);
        let changes = rows(&report, "specification_changes");
        assert_eq!(changes.is_empty(), reason.is_none(), "{report:#}");
        if let Some(reason) = reason {
            assert_eq!(changes[0]["definition"]["name"], "guarded");
            assert_eq!(changes[0]["reason"], reason);
        }
    }
}

#[test]
fn compares_inferred_requirements_and_graph_sharing() {
    let dir = tempfile::tempdir().unwrap();
    let old = dir.path().join("old");
    let new = dir.path().join("new");
    package(&old, "pub measure(xs) ← length(xs)\n");
    package(&new, "pub measure(xs) ← sum(xs) ÷ length(xs)\n");
    let report = review(&old, &new);
    let measure = change(&report, "measure");
    assert!(has(measure, "contracts_changed") && has(measure, "plan_changed"));
    assert_eq!(
        measure["new"]["facts"]["contracts"]["inferred_requirements"],
        serde_json::json!(["input length > 0"])
    );
    assert_eq!(
        measure["old"]["plan"]["shared_slots"],
        serde_json::json!([])
    );
    assert_eq!(
        measure["new"]["plan"]["shared_slots"],
        serde_json::json!([0])
    );
    assert!(!rows(&measure["new"]["plan"], "checked_failure_candidates").is_empty());
}

#[test]
fn unresolved_candidate_fails_and_missing_implementations_remain_unknown() {
    let dir = tempfile::tempdir().unwrap();
    let old = dir.path().join("old");
    let new = dir.path().join("new");
    package(&old, "helper(xs) ← sum(xs)\npub total(xs) ← helper(xs)\n");
    package(&new, "helper(xs) ← ?\npub total(xs) ← helper(xs)\n");
    let report = review(&old, &new);
    let total = change(&report, "total");
    assert_eq!(total["old"]["plan"]["status"], "available");
    assert_eq!(total["new"]["plan"]["reason"], "missing_implementation");
    assert!(rows(&report["diagnostics"], "before").is_empty());
    assert!(rows(&report["diagnostics"], "after").iter().any(|row| {
        row["class"] == "missing_implementation"
            && row["site"]["line"] == 1
            && row["definition"]["name"] == "total"
    }));
    package(&new, "pub total(xs) ← absent(xs)\n");
    let out = run(&old, &new);
    assert!(!out.status.success());
    assert!(out.stdout.is_empty());
    let error = String::from_utf8_lossy(&out.stderr);
    assert!(
        error.contains("after snapshot:") && error.contains("absent"),
        "{error}"
    );
}

#[test]
fn changed_implementation_or_ambiguous_matches_are_not_renames() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a");
    let b = dir.path().join("b");
    package(
        &a,
        "pub older(xs) ← length(xs)\npub prior(xs) ← sum(xs)\npub first(xs) ← sum(xs)\n",
    );
    package(&b, "pub newer(xs) ← reverse(xs)\npub next(xs) ← sum(xs)\n");
    let report = review(&a, &b);
    assert!(rows(&report, "renames").is_empty());
    assert!(has(change(&report, "older"), "removed"));
    assert!(has(change(&report, "newer"), "added"));
}

#[test]
fn compares_staged_buffers_and_detects_stale_snapshots_without_writes() {
    let dir = tempfile::tempdir().unwrap();
    let original = "pub tally(xs) ← length(xs)\n";
    package(dir.path(), original);
    let path = dir.path().join("src/lib.tes").canonicalize().unwrap();
    let old = semantic_diff::load(dir.path()).unwrap();
    let staged = semantic_diff::load_with_overlays(
        dir.path(),
        BTreeMap::from([(path.clone(), "pub tally(xs) ← sum(xs)\n".into())]),
    )
    .unwrap();
    let compared = semantic_diff::compare(&old, &staged).unwrap();
    assert_ne!(compared.before, compared.after);
    assert_eq!(fs::read_to_string(&path).unwrap(), original);
    assert!(
        semantic_diff::load_with_overlays(
            dir.path(),
            BTreeMap::from([(path.with_file_name("new.tes"), original.into())]),
        )
        .unwrap_err()
        .contains("outside the resolved review scope")
    );
    assert_eq!(
        compared.before,
        semantic_diff::SnapshotId::of(&semantic_diff::load(dir.path()).unwrap()).unwrap()
    );
    fs::write(&path, "## Count the entries.\npub tally(xs) ← length(xs)\n").unwrap();
    let fresh = semantic_diff::load(dir.path()).unwrap();
    let trivia = semantic_diff::compare(&old, &fresh).unwrap();
    assert_ne!(compared.before, trivia.after);
    assert!(trivia.definitions.is_empty());
    assert!(trivia.interface.changes.is_empty());
    assert!(trivia.evidence.snapshot_changed);
    assert_eq!(
        trivia.evidence.recheck[0].reasons,
        ["source_provenance_changed"]
    );
}

/// (bn-x8x8z)
#[test]
fn shows_what_a_package_is_allowed_now() {
    let tmp = tempfile::tempdir().unwrap();
    let versions = ["before", "after"].map(|version| tmp.path().join(version));
    for version in &versions {
        package(&version.join("low"), "pub same(n: Int) → Int ← n\n");
        let app = version.join("app");
        package(
            &app,
            "use low as low\npub main(n: Int) → Int ← low.same(n)\n",
        );
        let manifest = app.join("tessera.toml");
        let text = std::fs::read_to_string(&manifest).unwrap();
        std::fs::write(
            manifest,
            text + "\n[dependencies]\nlow = { path = \"../low\" }\n",
        )
        .unwrap();
    }
    let [before, after] = versions.map(|version| version.join("app"));
    let allow = |app: &Path, uses: &str| {
        let text = format!("[low]\nuses = [{uses}]\n");
        std::fs::write(app.join("tessera.permissions.toml"), text).unwrap();
    };
    let nothing = review(&before, &after);
    assert_eq!(nothing["permissions"], serde_json::json!([]));
    allow(&after, "");
    // An empty entry allows as much as none.
    assert_eq!(
        review(&before, &after)["before"],
        review(&before, &after)["after"]
    );
    allow(&before, "\"stdout\", \"time\"");
    allow(&after, "\"time\", \"net\"");
    let report = review(&before, &after);
    assert_ne!(report["before"], report["after"]);
    assert_ne!(report["before"], nothing["before"]);
    assert_eq!(report["evidence"]["snapshot_changed"], true);
    assert_eq!(
        report["permissions"],
        serde_json::json!([{"package": [], "dependency": "low", "added": ["net"], "removed": ["stdout"]}])
    );
    // It changes what is refused, not what the code does.
    assert_eq!(report["definitions"], serde_json::json!([]));
}
