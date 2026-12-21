use ed25519_dalek::{Signer, SigningKey};
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

const REF: &str = "refs/tessera/review/change";
const POLICY_REF: &str = "refs/tessera/policy/change";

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
        "app/src/specification.tes",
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

fn key(role: u8) -> SigningKey {
    SigningKey::from_bytes(&[role; 32])
}

fn public(key: &SigningKey) -> String {
    blake3::Hash::from_bytes(key.verifying_key().to_bytes())
        .to_hex()
        .to_string()
}

fn install_policy(root: &Path, base: &str, approver: &SigningKey, owner: &SigningKey) -> String {
    let policy = json!({
        "schema": "tessera.review-policy.v1",
        "reference": REF,
        "package": "app",
        "specification": base,
        "owner": public(&key(1)),
        "author": public(&key(2)),
        "approver": public(approver),
    });
    let bytes = serde_json::to_vec(&policy).unwrap();
    let mut entries = String::new();
    for (name, bytes) in [
        ("policy.json", bytes.clone()),
        ("policy.sig", owner.sign(&bytes).to_bytes().to_vec()),
    ] {
        let path = format!(".git/{name}");
        fs::write(root.join(&path), bytes).unwrap();
        let blob = git(root, &["hash-object", "-w", &path]);
        entries.push_str(&format!("100644 blob {blob}\t{name}\n"));
    }
    let mut child = Command::new("git")
        .current_dir(root)
        .arg("mktree")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(entries.as_bytes())
        .unwrap();
    let result = child.wait_with_output().unwrap();
    assert!(result.status.success());
    let tree = String::from_utf8(result.stdout).unwrap();
    let commit = git(
        root,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@localhost",
            "commit-tree",
            tree.trim(),
            "-p",
            base,
            "-m",
            "fixture policy",
        ],
    );
    git(root, &["update-ref", POLICY_REF, &commit]);
    commit
}

fn sign(root: &Path, name: &str, staged: &Value, role: &str, key: &SigningKey) {
    let message = staged["assurance"]["signing"][role].as_str().unwrap();
    fs::write(root.join(name), key.sign(message.as_bytes()).to_bytes()).unwrap();
}

fn denied(output: Output, message: &str) {
    assert!(!output.status.success());
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(error.contains(message), "{error}");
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
fn refuses_unprovisioned_duplicate_and_forged_authority() {
    let repo = repository();
    let root = repo.path();
    let base = git(root, &["rev-parse", REF]);
    denied(
        review(root, "pass.diff", &["--approve", "approval-label"]),
        "requires both --attest and --approve signatures",
    );
    let attestations = ["--attest", "author.sig", "--approve", "approval.sig"];
    denied(
        review(root, "pass.diff", &attestations),
        "no protected review policy",
    );
    install_policy(root, &base, &key(2), &key(1));
    denied(
        review(root, "pass.diff", &attestations),
        "requires distinct",
    );
    install_policy(root, &base, &key(3), &key(2));
    denied(
        review(root, "pass.diff", &attestations),
        "invalid specification owner signature",
    );
    assert_eq!(git(root, &["rev-parse", REF]), base);
}

#[test]
#[ignore = "requires Lean 4.36.0"]
fn rejects_weakened_guarantees_even_when_checks_pass() {
    let repo = repository();
    let root = repo.path();
    let base = git(root, &["rev-parse", REF]);
    install_policy(root, &base, &key(3), &key(1));
    for (patch, reason) in [
        ("weaken-contract.diff", "protected_specification_changed"),
        ("weaken-predicate.diff", "protected_dependency_changed"),
    ] {
        let rejected = report(review(root, patch, &[]), false);
        assert_eq!(rejected["ci"]["outcome"], "passed");
        assert_eq!(
            rejected["policy_failures"],
            json!(["protected specification changed"])
        );
        assert_eq!(
            rejected["semantic_diff"]["specification_changes"][0]["reason"],
            reason
        );
        assert!(rejected["assurance"]["signing"].is_null());
        assert_eq!(git(root, &["rev-parse", REF]), base);
    }

    // Moving the publication ref outside review does not substitute a new
    // specification for the one the owner approved.
    let spec = root.join("app/src/specification.tes");
    let source = fs::read_to_string(&spec).unwrap();
    fs::write(
        &spec,
        source.replace("ensures valid(result)", "ensures result = result"),
    )
    .unwrap();
    commit(root);
    let weakened = git(root, &["rev-parse", "HEAD"]);
    git(root, &["update-ref", REF, &weakened, &base]);
    let rejected = report(review(root, "pass.diff", &[]), false);
    assert_eq!(rejected["ci"]["outcome"], "passed");
    assert_eq!(
        rejected["semantic_diff"]["specification_changes"],
        json!([])
    );
    assert_eq!(
        rejected["assurance"]["policy_specification_changes"][0]["reason"],
        "protected_specification_changed"
    );
    assert_eq!(git(root, &["rev-parse", REF]), weakened);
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
    let policy = install_policy(root, &before, &key(3), &key(1));
    let objects = git(root, &["count-objects"]);
    fs::write(root.join("app/src/message.tes"), "dirty checkout bytes").unwrap();
    let staged = report(review(root, "pass.diff", &[]), true);
    assert_eq!(staged["schema"], "tessera.source-review");
    assert_eq!(staged["assurance"]["policy"]["commit"], policy);
    assert_eq!(staged["assurance"]["policy"]["specification"], before);
    assert_eq!(staged["assurance"]["author_verified"], false);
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
    sign(root, "author.sig", &staged, "author", &key(2));
    sign(root, "approval.sig", &staged, "approval", &key(3));
    let attestations = ["--attest", "author.sig", "--approve", "approval.sig"];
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
    denied(
        review(root, "pass.diff", &attestations),
        "stale author attestation",
    );
    assert_eq!(git(root, &["rev-parse", REF]), changed);

    // Use a fresh approval for the new base.
    let fresh = report(review(root, "pass.diff", &[]), true);
    sign(root, "author.sig", &fresh, "author", &key(2));
    sign(root, "approval.sig", &fresh, "approval", &key(3));
    denied(
        review(root, "fail-sim.diff", &attestations),
        "stale author attestation",
    );
    sign(root, "self.sig", &fresh, "approval", &key(2));
    denied(
        review(
            root,
            "pass.diff",
            &["--attest", "author.sig", "--approve", "self.sig"],
        ),
        "invalid or stale approval attestation",
    );
    denied(
        review(
            root,
            "pass.diff",
            &["--attest", "approval.sig", "--approve", "approval.sig"],
        ),
        "invalid or stale author attestation",
    );
    let authored = report(review(root, "pass.diff", &["--attest", "author.sig"]), true);
    assert_eq!(authored["assurance"]["author_verified"], true);
    assert_eq!(authored["assurance"]["approval_verified"], false);
    assert!(authored["published"].is_null());
    install_policy(root, &before, &key(4), &key(1));
    denied(
        review(root, "pass.diff", &attestations),
        "stale author attestation",
    );
    assert_eq!(git(root, &["rev-parse", REF]), changed);
    let fresh = report(review(root, "pass.diff", &[]), true);
    sign(root, "author.sig", &fresh, "author", &key(2));
    sign(root, "approval.sig", &fresh, "approval", &key(4));
    let published = report(review(root, "pass.diff", &attestations), true);
    assert_eq!(published["assurance"]["author_verified"], true);
    assert_eq!(published["assurance"]["approval_verified"], true);
    assert_eq!(published["published"], git(root, &["rev-parse", REF]));
    let message = git(root, &["show", "-s", "--format=%B", REF]);
    let review_id = published["assurance"]["review_id"].as_str().unwrap();
    let policy_commit = published["assurance"]["policy"]["commit"].as_str().unwrap();
    assert!(message.contains(&format!("Tessera-Review: {review_id}")));
    assert!(message.contains(&format!("Tessera-Review-Policy: {policy_commit}")));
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
    install_policy(root, &base, &key(3), &key(1));
    let tests = report(review(root, "fail-test.diff", &[]), false);
    assert_eq!(tests["ci"]["test_status"], "failed");
    assert!(tests["assurance"]["signing"].is_null());
    let sim = report(review(root, "fail-sim.diff", &[]), false);
    assert_eq!(sim["ci"]["outcome"], "passed");
    assert_eq!(
        sim["simulations"][0]["evidence"]["cases"][0]["trials"][0]["status"],
        "failed"
    );
    assert!(sim["assurance"]["signing"].is_null());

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
    assert!(stale["assurance"]["signing"].is_null());
    let rechecked = report(
        review(root, "pass.diff", &["--reuse-proof", "prior.json"]),
        true,
    );
    assert_eq!(rechecked["ci"]["proof"]["status"], "confirmed");
    assert!(rechecked["assurance"]["signing"].is_null());
    assert!(rechecked["ci"]["proof"]["checked"].as_u64().unwrap() > 0);
    denied(
        review(
            root,
            "pass.diff",
            &[
                "--reuse-proof",
                "prior.json",
                "--attest",
                "author.sig",
                "--approve",
                "approval.sig",
            ],
        ),
        "requires locally checked proofs",
    );
    assert_eq!(git(root, &["rev-parse", REF]), base);
}
