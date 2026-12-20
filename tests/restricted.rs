use std::{fs, path::Path, process::Command};

fn launcher() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_tessera"));
    command.arg("run-restricted");
    command
}

const SUPPORTED: bool = cfg!(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64",
    target_env = "gnu"
));

fn failure(source: &Path, input: &Path) -> serde_json::Value {
    let out = launcher()
        .args([source, input])
        .arg("--json")
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(out.stdout.is_empty());
    serde_json::from_slice(&out.stderr).unwrap()
}

#[test]
fn runs_a_standalone_scalar_or_fails_closed_on_an_unsupported_platform() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("main.tes");
    let input = dir.path().join("input.json");
    if !SUPPORTED {
        assert_eq!(failure(&source, &input)["class"], "unsupported_target");
        return;
    }
    fs::write(&source, "main(x) : Int → Int ← x + 1\n").unwrap();
    fs::write(&input, "41").unwrap();
    let out = launcher()
        .args([&source, &input])
        .env("TESSERA_TEST_PARENT_AUTHORITY", "unavailable to the worker")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8(out.stdout).unwrap().trim(),
        "⟨result: 42⟩"
    );
}

#[test]
fn denied_host_access_and_unapproved_imports_do_not_touch_local_files() {
    if !SUPPORTED {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("main.tes");
    let input = dir.path().join("input.json");
    let protected = dir.path().join("protected");
    let destination = dir.path().join("destination");
    fs::write(&protected, "fixture data").unwrap();
    fs::write(&source, include_str!("fixtures/restricted/read.tes")).unwrap();
    for (enabled, expected) in [(false, "true"), (true, "false")] {
        fs::write(&input, serde_json::json!([enabled, protected]).to_string()).unwrap();
        let out = launcher().args([&source, &input]).output().unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(
            String::from_utf8(out.stdout).unwrap().trim(),
            format!("⟨result: {expected}⟩")
        );
    }
    fs::write(
        &source,
        "use std.fs (writeText)\nmain(path) : String → Unit ← writeText(path, \"denied\")\n",
    )
    .unwrap();
    fs::write(&input, serde_json::json!([protected]).to_string()).unwrap();
    assert_eq!(failure(&source, &input)["class"], "host_operation");
    assert_eq!(fs::read_to_string(&protected).unwrap(), "fixture data");

    fs::write(
        &source,
        "use std.fs (rename)\nmain(from, to) : String × String → Unit ← rename(from, to)\n",
    )
    .unwrap();
    fs::write(
        &input,
        serde_json::json!([protected, destination]).to_string(),
    )
    .unwrap();
    let error = failure(&source, &input);
    assert_eq!(error["class"], "host_operation", "{error}");
    assert_eq!(error["operation"], "rename", "{error}");
    assert!(
        error["message"].as_str().unwrap().contains("Denied"),
        "{error}"
    );
    assert_eq!(fs::read_to_string(&protected).unwrap(), "fixture data");
    assert!(!destination.exists());

    fs::write(
        &source,
        "use std.io (printOrFail as print)\nmain(text) : String → Unit ← print(text)\n",
    )
    .unwrap();
    fs::write(&input, r#"["not granted"]"#).unwrap();
    assert_eq!(failure(&source, &input)["class"], "host_operation");

    fs::write(dir.path().join("helper.tes"), "pub addOne(x) ← x + 1\n").unwrap();
    fs::write(
        &source,
        "use helper (addOne)\nmain(x) : Int → Int ← addOne(x)\n",
    )
    .unwrap();
    let error = failure(&source, &dir.path().join("missing.json"));
    assert!(
        error["message"]
            .as_str()
            .unwrap()
            .contains("only embedded std")
    );
}

#[test]
fn restricted_mode_rejects_host_output_flags() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("main.tes");
    let input = dir.path().join("input");
    let trace = dir.path().join("trace.json");
    for flags in [
        &["--stdout"][..],
        &["--trace-history"],
        &["--trace-out", trace.to_str().unwrap()],
    ] {
        let out = launcher()
            .args([&source, &input])
            .args(flags)
            .output()
            .unwrap();
        assert!(!out.status.success());
        assert!(out.stdout.is_empty());
        assert!(String::from_utf8(out.stderr).unwrap().contains("usage:"));
        assert!(!trace.exists());
    }
}

#[test]
fn byte_quotas_fail_without_partial_results() {
    if !SUPPORTED {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("main.tes");
    let input = dir.path().join("input.json");
    fs::write(&source, " ".repeat(65_537)).unwrap();
    assert_eq!(failure(&source, &input)["class"], "resource_limit");

    fs::write(&source, "main(x) : String → String ← x\n").unwrap();
    fs::write(&input, " ".repeat(65_537)).unwrap();
    assert_eq!(failure(&source, &input)["class"], "resource_limit");

    fs::write(
        &source,
        "main(x) : String → (String, String, String, String, String) ← (x, x, x, x, x)\n",
    )
    .unwrap();
    fs::write(&input, serde_json::json!(["a".repeat(60_000)]).to_string()).unwrap();
    let error = failure(&source, &input);
    assert_eq!(error["class"], "resource_limit", "{error}");
    assert!(error["message"].as_str().unwrap().contains("result"));
}

#[test]
fn native_or_unimplemented_code_cannot_run() {
    if !SUPPORTED {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("main.tes");
    let input = dir.path().join("input.json");
    fs::write(
        &source,
        "declareNative(x) ← ?\nmain(x) : Int → Int ← declareNative(x)\n",
    )
    .unwrap();
    let error = failure(&source, &input);
    assert!(
        error["message"]
            .as_str()
            .unwrap()
            .contains("no implementation"),
        "{error}"
    );

    fs::write(&source, "main(x) : Vec Int n → Vec Int n ← reverse(x)\n").unwrap();
    assert_eq!(failure(&source, &input)["class"], "diagnostic");
}
