#![cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_env = "gnu",
    feature = "native-cranelift"
))]

#[path = "../examples/native-runtime-distribution.rs"]
#[allow(dead_code)]
mod distribution;

use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

fn build(
    source: &Path,
    destination: &Path,
    backend: &str,
    runtime: &Path,
    requirement: &Path,
    path: &std::ffi::OsStr,
    flags: &[&str],
) -> Output {
    Command::new(env!("CARGO_BIN_EXE_tessera"))
        .arg("build")
        .arg(source)
        .arg("-o")
        .arg(destination)
        .args(["--json", "--backend", backend, "--runtime-dir"])
        .arg(runtime)
        .arg("--runtime-requirement")
        .arg(requirement)
        .args(flags)
        .env("PATH", path)
        .env(
            "TESSERA_WORKFLOW_RUST_MARKER",
            requirement.parent().unwrap().join("rust-invoked"),
        )
        .env("CUDA_VISIBLE_DEVICES", "")
        .output()
        .unwrap()
}

fn rejected(output: Output, destination: &Path) -> serde_json::Value {
    assert!(!output.status.success(), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    assert!(!destination.exists(), "published {}", destination.display());
    let failure: serde_json::Value =
        serde_json::from_slice(&output.stderr).expect("structured refusal");
    assert_ne!(failure["class"], "host_abort", "{failure}");
    failure
}

#[test]
fn native_emitters_refuse_workflow_profiles() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let shim = root.join("no-rust");
    fs::create_dir(&shim).unwrap();
    for tool in ["rustc", "cargo"] {
        let executable = shim.join(tool);
        fs::write(
            &executable,
            "#!/bin/sh\nprintf invoked >> \"$TESSERA_WORKFLOW_RUST_MARKER\"\nexit 125\n",
        )
        .unwrap();
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let path = std::env::join_paths(
        std::iter::once(shim).chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    let runtime = root.join("runtime");
    fs::create_dir(&runtime).unwrap();
    let requirement = root.join("requirement.json");
    let core = Path::new(env!("CARGO_MANIFEST_DIR")).join("runtime/native_cpu/package_core_v1.c");
    fs::write(
        &requirement,
        distribution::build_shared(&runtime, &core, "cc").unwrap(),
    )
    .unwrap();
    let pure = root.join("pure.tes");
    fs::write(&pure, "main(x) : Int → Int ← x + 1\n").unwrap();
    let source = |name: &str| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(name);
    let schedule = source("tests/fixtures/native-simulation/schedule.tes");
    let failure = source("tests/fixtures/native-simulation/failure.tes");
    let timers = source("tests/fixtures/durable/timers.tes");
    let axis = source("tests/fixtures/backends/axis-failure-index.tes");

    for backend in distribution::llvm_helper::backends() {
        let positive = root.join(format!("{backend}-pure"));
        let output = build(
            &pure,
            &positive,
            backend,
            &runtime,
            &requirement,
            &path,
            &["--dependency-inventory"],
        );
        assert!(output.status.success(), "{backend}: {output:?}");
        let inventory: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(inventory["backend"], backend);
        assert_eq!(inventory["profile"], "production");
        assert_eq!(inventory["storage"], serde_json::json!([]));
        let libraries = inventory["system_libraries"].to_string().to_lowercase();
        assert!(!libraries.contains("libsqlite") && !libraries.contains("libpq"));
        let mut child = Command::new(&positive)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        use std::io::Write;
        child.stdin.take().unwrap().write_all(b"7\n").unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success());
        assert_eq!(
            String::from_utf8(output.stdout).unwrap().trim(),
            "⟨result: 8⟩"
        );
        let axis_exe = root.join(format!("{backend}-axis"));
        let output = build(
            &axis,
            &axis_exe,
            backend,
            &runtime,
            &requirement,
            &path,
            &[],
        );
        assert!(output.status.success(), "{backend}: {output:?}");

        for (index, (input, flags)) in [
            (&pure, &["--profile", "simulation"][..]),
            (&axis, &["--profile", "simulation"][..]),
            (&axis, &["--profile", "replay"][..]),
            (&schedule, &["--profile", "simulation"][..]),
            (&failure, &["--profile", "replay"][..]),
            (&pure, &["--profile", "replay"][..]),
            (
                &timers,
                &[
                    "--profile",
                    "durable",
                    "--workflow",
                    "orders",
                    "--schema-version",
                    "1",
                ][..],
            ),
            (
                &pure,
                &[
                    "--profile",
                    "durable",
                    "--workflow",
                    "orders",
                    "--schema-version",
                    "1",
                ][..],
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let dest = root.join(format!("{backend}-profile-{index}"));
            let error = rejected(
                build(input, &dest, backend, &runtime, &requirement, &path, flags),
                &dest,
            );
            assert_eq!(error["class"], "unsupported_target", "{error}");
            assert!(
                error["message"]
                    .as_str()
                    .unwrap()
                    .contains("requires a production CPU build"),
                "{error}"
            );
        }
        let files = &["read", "atomic_replace"][..];
        for (index, (input, access)) in [(&schedule, files), (&failure, files), (&timers, &[])]
            .into_iter()
            .enumerate()
        {
            let dest = root.join(format!("{backend}-effects-{index}"));
            let output = build(
                input,
                &dest,
                backend,
                &runtime,
                &requirement,
                &path,
                &["--profile", "production", "--dependency-inventory"],
            );
            assert!(output.status.success(), "{backend}: {output:?}");
            let inventory: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(inventory["launcher"], "native-provider-v1");
            let storage = inventory["storage"].as_array().unwrap();
            assert_eq!(storage.len(), usize::from(!access.is_empty()));
            for directory in storage {
                assert_eq!(directory["access"], serde_json::json!(access));
            }
            assert!(!inventory["host_effects"].as_array().unwrap().is_empty());
        }
        let existing = root.join(format!("{backend}-existing"));
        fs::write(&existing, b"existing artifact").unwrap();
        let refusal = build(
            &timers,
            &existing,
            backend,
            &runtime,
            &requirement,
            &path,
            &[
                "--profile",
                "durable",
                "--workflow",
                "orders",
                "--schema-version",
                "1",
            ],
        );
        assert!(!refusal.status.success() && refusal.stdout.is_empty());
        assert_eq!(fs::read(&existing).unwrap(), b"existing artifact");

        let dest = root.join(format!("{backend}-missing-runtime"));
        let error = rejected(
            build(
                &pure,
                &dest,
                backend,
                &root.join("missing"),
                &requirement,
                &path,
                &[],
            ),
            &dest,
        );
        assert!(
            error["message"]
                .as_str()
                .unwrap()
                .contains("runtime manifest"),
            "{error}"
        );
        let bad = root.join(format!("{backend}-bad-requirement.json"));
        let mut value: serde_json::Value =
            serde_json::from_slice(&fs::read(&requirement).unwrap()).unwrap();
        value["identity"]["abi"] = serde_json::json!("invalid");
        fs::write(&bad, serde_json::to_vec(&value).unwrap()).unwrap();
        let dest = root.join(format!("{backend}-bad-runtime"));
        let error = rejected(
            build(&pure, &dest, backend, &runtime, &bad, &path, &[]),
            &dest,
        );
        assert!(
            error["message"]
                .as_str()
                .unwrap()
                .contains("requirement is not for this Tessera build"),
            "{error}"
        );
        let missing_component = root.join(format!("{backend}-missing-component.json"));
        let mut value: serde_json::Value =
            serde_json::from_slice(&fs::read(&requirement).unwrap()).unwrap();
        value["components"] = serde_json::json!(["cpu-core-v1"]);
        fs::write(&missing_component, serde_json::to_vec(&value).unwrap()).unwrap();
        let dest = root.join(format!("{backend}-missing-component"));
        let error = rejected(
            build(
                &pure,
                &dest,
                backend,
                &runtime,
                &missing_component,
                &path,
                &[],
            ),
            &dest,
        );
        assert!(
            error["message"]
                .as_str()
                .unwrap()
                .contains("native runtime requirement must select"),
            "{error}"
        );
    }
    assert!(
        !root.join("rust-invoked").exists(),
        "native build attempted Rust or Cargo"
    );
}
