use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

const REF: &str = "refs/tessera/review/change";

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/source-review")
}

fn git(root: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .current_dir(root)
        .args(["-c", "core.hooksPath=/dev/null"])
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{args:?}: {output:?}");
    String::from_utf8(output.stdout).unwrap().trim_end().into()
}

fn repository() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for file in [
        "app/tessera.toml",
        "app/src/main.tes",
        "app/src/values.tes",
        "app/src/message.tes",
        "app/src/scenarios.tes",
        "numbers/tessera.toml",
        "numbers/src/lib.tes",
    ] {
        let destination = root.join(file);
        fs::create_dir_all(destination.parent().unwrap()).unwrap();
        fs::copy(fixture().join("baseline").join(file), destination).unwrap();
    }
    git(root, &["init", "--quiet", "--template="]);
    git(root, &["add", "."]);
    commit(root);
    git(root, &["update-ref", REF, "HEAD"]);
    dir
}

fn commit(root: &Path) {
    git(
        root,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@localhost",
            "commit",
            "--quiet",
            "-am",
            "fixture",
        ],
    );
}

fn review(root: &Path, patch: &str, extra: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_tessera"))
        .current_dir(root)
        .arg("review")
        .arg(fixture().join(patch))
        .args(["--ref", REF, "--simulate", "--package", "app"])
        .args(extra)
        .output()
        .unwrap()
}

fn report(output: Output, success: bool) -> Value {
    assert_eq!(
        output.status.success(),
        success,
        "{}\n{}",
        String::from_utf8_lossy(&output.stderr),
        String::from_utf8_lossy(&output.stdout)
    );
    serde_json::from_slice(&output.stdout).unwrap_or_else(|error| panic!("{error}: {output:?}"))
}

#[test]
fn rejects_changes_to_native_checks_and_dependencies_outside_the_snapshot() {
    let repo = repository();
    let root = repo.path();
    let before = git(root, &["rev-parse", REF]);
    let rejected = review(root, "change-tests.diff", &[]);
    assert!(!rejected.status.success());
    assert!(String::from_utf8_lossy(&rejected.stderr).contains("changes native test"));
    let manifest = root.join("app/tessera.toml");
    let original = fs::read_to_string(&manifest).unwrap();
    fs::write(&manifest, original.replace("../numbers", "../../numbers")).unwrap();
    commit(root);
    git(root, &["update-ref", REF, "HEAD", &before]);
    let rejected = review(root, "pass.diff", &[]);
    assert!(!rejected.status.success());
    assert!(
        String::from_utf8_lossy(&rejected.stderr).contains("must stay inside the Git snapshot")
    );
    assert_eq!(
        git(root, &["rev-parse", REF]),
        git(root, &["rev-parse", "HEAD"])
    );
}

#[test]
#[ignore = "requires Lean 4.36.0"]
fn publishes_only_the_approved_tree_and_rejects_transitive_staleness() {
    let repo = repository();
    let root = repo.path();
    let before = git(root, &["rev-parse", REF]);
    let index_tree = git(root, &["write-tree"]);
    let objects = git(root, &["count-objects"]);
    fs::write(root.join("app/src/message.tes"), "dirty checkout bytes").unwrap();
    let staged = report(review(root, "pass.diff", &[]), true);
    assert_eq!(staged["schema"], "tessera.source-review");
    assert_eq!(staged["files"].as_array().unwrap().len(), 2);
    assert_ne!(
        staged["semantic_diff"]["before"],
        staged["semantic_diff"]["after"]
    );
    assert_eq!(staged["ci"]["test_status"], "passed");
    assert_eq!(staged["ci"]["proof"]["status"], "confirmed");
    assert_eq!(
        staged["simulations"][0]["evidence"]["cases"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert!(staged["published"].is_null());
    assert_eq!(git(root, &["count-objects"]), objects);
    assert_eq!(git(root, &["rev-parse", REF]), before);
    assert!(!root.join("review.out").exists());

    // A new commit that changes only a transitive source still voids approval.
    let approval = staged["approval"].as_str().unwrap();
    let dependency = root.join("numbers/src/lib.tes");
    fs::write(&dependency, "# changed provenance\npub copy(xs) ← xs\n").unwrap();
    git(root, &["add", "numbers"]);
    git(
        root,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@localhost",
            "commit",
            "-m",
            "dependency",
            "--",
            "numbers",
        ],
    );
    let changed = git(root, &["rev-parse", "HEAD"]);
    git(root, &["update-ref", REF, &changed, &before]);
    let rejected = review(root, "pass.diff", &["--approve", approval]);
    assert!(!rejected.status.success());
    assert!(String::from_utf8_lossy(&rejected.stderr).contains("stale approval"));
    assert_eq!(git(root, &["rev-parse", REF]), changed);

    // Use a fresh approval for the new base.
    let fresh = report(review(root, "pass.diff", &[]), true);
    let id = fresh["approval"].as_str().unwrap();
    let rejected = review(root, "fail-sim.diff", &["--approve", id]);
    assert!(!rejected.status.success());
    assert_eq!(git(root, &["rev-parse", REF]), changed);
    let published = report(review(root, "pass.diff", &["--approve", id]), true);
    assert_eq!(published["published"], git(root, &["rev-parse", REF]));
    assert_eq!(
        published["candidate_tree"],
        git(root, &["rev-parse", &format!("{REF}^{{tree}}")])
    );
    assert_eq!(git(root, &["rev-parse", &format!("{REF}^")]), changed);
    assert_ne!(git(root, &["write-tree"]), index_tree);
    assert_eq!(
        git(root, &["write-tree"]),
        git(root, &["rev-parse", "HEAD^{tree}"])
    );
    assert_eq!(
        fs::read_to_string(root.join("app/src/message.tes")).unwrap(),
        "dirty checkout bytes"
    );
    assert!(!root.join("review.out").exists());
}

#[test]
#[ignore = "requires Lean 4.36.0"]
fn failing_tests_simulations_and_stale_strict_proofs_never_yield_approval() {
    let repo = repository();
    let root = repo.path();
    let base = git(root, &["rev-parse", REF]);
    let tests = report(review(root, "fail-test.diff", &[]), false);
    assert_eq!(tests["ci"]["test_status"], "failed");
    assert!(tests["approval"].is_null());
    let sim = report(review(root, "fail-sim.diff", &[]), false);
    assert_eq!(sim["ci"]["outcome"], "passed");
    assert_eq!(
        sim["simulations"][0]["evidence"]["cases"][0]["trials"][0]["status"],
        "failed"
    );
    assert!(sim["approval"].is_null());

    fs::write(
        root.join("prior.json"),
        serde_json::to_vec(&sim["ci"]).unwrap(),
    )
    .unwrap();
    let stale = report(
        review(root, "pass.diff", &["--require-proof", "prior.json"]),
        false,
    );
    assert_eq!(stale["ci"]["proof"]["status"], "stale");
    assert!(stale["approval"].is_null());
    let rechecked = report(
        review(root, "pass.diff", &["--reuse-proof", "prior.json"]),
        true,
    );
    assert_eq!(rechecked["ci"]["proof"]["status"], "confirmed");
    assert!(rechecked["ci"]["proof"]["checked"].as_u64().unwrap() > 0);
    assert_eq!(git(root, &["rev-parse", REF]), base);
}
