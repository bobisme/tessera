use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

fn cli(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_tessera"))
        .current_dir(root)
        .args(args)
        .output()
        .unwrap()
}

fn success(output: Output) -> String {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn rejected(output: Output, why: &str) {
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success() && error.contains(why), "{error}");
    assert!(output.stdout.is_empty());
}

fn put(root: &Path, file: &str, source: &str) {
    let path = root.join(file);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, source).unwrap();
}

#[test]
fn package_patch_is_reviewable_and_checks_docs_and_native_tests() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let manifest = "[package] # keep this\nname = 'app'\nversion = '1.0.0'\n\n[dependencies]\ndep = { path = '../dep' }\n";
    let library = "pub use dep (total)\n";
    let dependency = "pub total(xs)←sum(xs)\n";
    let main = "use dep (total)\r\nmain(xs)←total(xs)";
    let tests = "use package (total)\ntest total\n   [2, 3] ⇒ 5\n";
    put(root, "app/tessera.toml", manifest);
    put(root, "app/src/lib.tes", library);
    put(root, "app/src/main.tes", main);
    put(root, "app/src/unused.tes", "\n\nunused(xs) ← xs\n");
    put(root, "app/tests/checks.tes", tests);
    put(
        root,
        "dep/tessera.toml",
        "package = { name = 'dep', version = '9.0.0' }\n",
    );
    put(
        root,
        "dep/src/lib.tes",
        &format!(
            "## ```tes\n## use package (total)\n## test \"sum\"\n##   assert total([2, 3]) = 5\n## ```\n{dependency}"
        ),
    );

    let args = ["migrate", "app", "--to", "1"];
    let preview = cli(root, &args);
    let diagnostics = String::from_utf8_lossy(&preview.stderr);
    assert!(
        diagnostics.contains("1 native tests, 1 documentation examples passed"),
        "{diagnostics}"
    );
    let patch = success(preview);
    assert!(
        patch.contains("Tessera edition migration: 1 -> 1"),
        "{patch}"
    );
    for path in [
        "src/main.tes",
        "src/unused.tes",
        "tests/checks.tes",
        "tessera.toml",
    ] {
        assert!(
            patch.contains(&format!("--- a/{path}\n+++ b/{path}\n")),
            "{patch}"
        );
    }
    assert!(
        patch.contains("+edition = \"1\"") && !patch.contains("dep/src/"),
        "{patch}"
    );
    assert_eq!(patch, success(cli(root, &args)));
    put(root, "edition.patch", &patch);
    let verify = ["migrate", "app", "--to", "1", "--verify", "edition.patch"];
    assert!(success(cli(root, &verify)).is_empty());
    let dep_file = root.join("dep/src/lib.tes");
    let dep_source = fs::read_to_string(&dep_file).unwrap();
    fs::write(&dep_file, format!("# dependency edited\n{dep_source}")).unwrap();
    rejected(cli(root, &verify), "stale or modified migration patch");
    fs::write(&dep_file, dep_source).unwrap();
    assert_eq!(
        fs::read_to_string(root.join("app/tessera.toml")).unwrap(),
        manifest
    );
    assert_eq!(
        fs::read_to_string(root.join("app/src/main.tes")).unwrap(),
        main
    );
    assert_eq!(
        fs::read_to_string(root.join("app/tests/checks.tes")).unwrap(),
        tests
    );
    assert!(!root.join("app/tessera.lock").exists());

    let git_apply = || {
        Command::new("git")
            .current_dir(root.join("app"))
            .args(["apply", "../edition.patch"])
            .output()
            .unwrap()
    };
    success(git_apply());
    assert_eq!(
        fs::read_to_string(root.join("app/src/main.tes")).unwrap(),
        "use dep (total)\nmain(xs) ← total(xs)\n"
    );
    assert!(
        fs::read_to_string(root.join("app/tessera.toml"))
            .unwrap()
            .contains("[package] # keep this")
    );
    let normalized = success(cli(root, &args));
    assert!(!normalized.contains("\n--- "));
    rejected(cli(root, &verify), "stale or modified migration patch");
}

#[test]
fn rejects_stale_patches_and_failures_without_overwriting() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let path = root.join("sample.tes");
    let source = "## ```tes\n## test \"example\"\n##   assert true\n## ```\npub value(xs)←xs\ntest \"native\"\n  assert true\n";
    put(root, "sample.tes", source);
    let args = ["migrate", "sample.tes", "--to", "1"];
    let verify = [
        "migrate",
        "sample.tes",
        "--to",
        "1",
        "--verify",
        "edition.patch",
    ];
    let patch = success(cli(root, &args));
    let old_toolchain = patch
        .lines()
        .find(|line| line.starts_with("Toolchain: "))
        .unwrap();
    put(
        root,
        "edition.patch",
        &patch.replace(old_toolchain, "Toolchain: different-build"),
    );
    rejected(cli(root, &verify), "stale or modified migration patch");

    put(root, "edition.patch", &patch);
    put(root, "sample.tes", &format!("# concurrent edit\n{source}"));
    rejected(cli(root, &verify), "stale or modified migration patch");
    assert_eq!(
        fs::read_to_string(root.join("edition.patch")).unwrap(),
        patch
    );

    for (input, why) in [
        (
            source.replace("##   assert true", "##   assert false"),
            "documentation examples failed",
        ),
        (
            source.replace("\n  assert true", "\n  assert false"),
            "native tests did not all pass",
        ),
        (
            source.replace("pub value(xs)←xs", "pub value(xs)←(xs"),
            "file left unchanged",
        ),
    ] {
        put(root, "sample.tes", &input);
        rejected(cli(root, &args), why);
        assert_eq!(fs::read_to_string(&path).unwrap(), input);
    }
    rejected(
        cli(root, &["migrate", "sample.tes", "--to", "2"]),
        "unsupported edition '2'",
    );
}

#[test]
fn rejects_ambiguous_inventory_and_an_edit_during_validation() {
    use tessera::modules::migration::Migration;

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    put(
        root,
        "tessera.toml",
        "package.name = 'sample'\npackage.version = '1.0.0'\n",
    );
    put(root, "src/lib.tes", "pub value(xs)←xs");
    let migration = Migration::prepare(root, "1").unwrap();
    let result = migration.validate(|_| {
        put(
            root,
            "src/lib.tes",
            "# edited during checks\npub value(xs)←xs",
        );
        Ok(())
    });
    assert!(matches!(result, Err(error) if error.contains("became stale during validation")));
    assert_eq!(
        fs::read_to_string(root.join("src/lib.tes")).unwrap(),
        "# edited during checks\npub value(xs)←xs"
    );

    put(root, "src/common.tes", "pub value(xs)←xs");
    put(root, "src/common/mod.tes", "pub value(xs) ← xs\n");
    rejected(
        cli(root, &["migrate", ".", "--to", "1"]),
        "ambiguous module",
    );
    assert_eq!(
        fs::read_to_string(root.join("src/common.tes")).unwrap(),
        "pub value(xs)←xs"
    );
}

#[test]
#[ignore = "requires Lean 4.36.0"]
fn applicable_proofs_are_checked_on_the_candidate() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    put(root, "sample.tes", "main(xs)←xs→sort→take(2)\n");
    let output = cli(root, &["migrate", "sample.tes", "--to", "1"]);
    let diagnostics = String::from_utf8_lossy(&output.stderr);
    assert!(
        diagnostics.contains("1 applicable proof site(s) checked"),
        "{diagnostics}"
    );
    assert!(success(output).contains("+main(xs) ← xs → sort → take 2"));
}
