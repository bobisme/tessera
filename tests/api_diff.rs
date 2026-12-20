use serde_json::Value;
use std::{fs, path::Path, process::Command};

fn package(root: &Path, name: &str, version: &str, deps: &str, source: &str) {
    let dir = root.join(name);
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(
        dir.join("tessera.toml"),
        format!("[package]\nname='{name}'\nversion='{version}'\n[dependencies]\n{deps}\n"),
    )
    .unwrap();
    fs::write(dir.join("src/lib.tes"), source).unwrap();
}

fn diff(root: &Path, args: &[&str]) -> Vec<Value> {
    let out = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .current_dir(root)
        .arg("api-diff")
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(!report.to_string().contains(root.to_str().unwrap()));
    report["changes"].as_array().unwrap().clone()
}

#[test]
fn ignores_version_labels_docs_and_formatting_but_checks_expanded_types() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let source = "pub type Pair ← ⟨x: F32 ∥ y: F32⟩\npub identity(p) : Pair → Pair ← p\n";
    package(root, "old", "1.0.0", "", source);
    package(
        root,
        "new",
        "2.0.0",
        "",
        &format!("## A pair.\n{}", source.replace("x: ", "x:  ")),
    );
    assert!(diff(root, &["old", "new"]).is_empty());
    package(
        root,
        "new",
        "1.0.0",
        "",
        &source.replace("x: F32 ∥ y: F32", "y: Real ∥ x: Real"),
    );
    let changes = diff(root, &["old", "new"]);
    for name in ["Pair", "identity"] {
        for aspect in ["field_order", "precision", "signature"] {
            assert!(
                changes
                    .iter()
                    .any(|c| c["name"] == name && c["aspect"] == aspect),
                "{changes:?}"
            );
        }
    }
}

#[test]
fn finds_wildcard_collision_and_renamed_call_at_consumer_source() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    package(root, "old", "1.0.0", "", "pub total(xs) ← sum xs\n");
    package(root, "new", "1.0.0", "", "pub local(xs) ← length xs\n");
    package(
        root,
        "app",
        "1.0.0",
        "dep={path='../old'}",
        "use dep (*)\nuse dep (total as measure)\nlocal(xs) ← measure xs\n",
    );
    let changes = diff(root, &["old", "new", "--consumer", "app"]);
    assert_eq!(changes.len(), 2);
    assert_eq!(changes[0]["risk"], "potentially_breaking");
    assert_eq!(changes[0]["sites"][0]["kind"], "wildcard_collision");
    assert_eq!(changes[0]["sites"][0]["line"], 1);
    assert_eq!(changes[1]["aspect"], "removed");
    assert!(
        changes[1]["sites"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["line"] == 3 && s["kind"] == "reference")
    );
}

#[test]
fn tracks_promises_and_authority_without_claiming_proof() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let old = "pub f(xs)\n  spec\n    requires length xs > 0\n    ensures result nondecreasing\n  ← sort xs\npub emit(x) ← x\n";
    let new = "use std.io (print)\npub f(xs)\n  spec\n    ensures result nondecreasing\n    ensures result permutation-of xs\n  ← sort xs\npub emit(x) ← print(x)\n";
    package(root, "old", "1.0.0", "", old);
    package(root, "new", "1.0.0", "", new);
    let changes = diff(root, &["old", "new"]);
    for aspect in ["requires", "ensures"] {
        assert!(
            changes
                .iter()
                .any(|c| c["aspect"] == aspect && c["evidence_required"] == true),
            "{changes:?}"
        );
    }
    assert!(
        changes
            .iter()
            .any(|c| c["aspect"] == "effects" && c["risk"] == "potentially_breaking")
    );
}
