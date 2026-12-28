#![cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
#[allow(dead_code)]
#[path = "../examples/native-runtime-distribution.rs"]
mod distribution;
#[path = "../src/native_runtime_package.rs"]
mod package;
use package::{Identity, Requirement, Spec};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    os::unix::fs::symlink,
    path::Path,
    process::Command,
};

fn identity() -> Identity {
    Identity {
        target: "x86_64-unknown-linux-gnu".into(),
        features: BTreeSet::from(["cpu".into()]),
        // A test token, not a proposal for the production ABI.
        abi: "test-only-unratified".into(),
        toolchain: "test-distribution-build".into(),
    }
}
fn spec() -> Spec {
    Spec {
        identity: identity(),
        components: BTreeMap::from([("driver".into(), "driver.o".into())]),
        component_requirements: BTreeMap::new(),
        component_dependencies: BTreeMap::new(),
        tools: BTreeMap::new(),
    }
}
fn required() -> Requirement {
    Requirement {
        identity: identity(),
        components: BTreeSet::from(["driver".into()]),
        available_system_requirements: BTreeSet::new(),
        tools: BTreeMap::new(),
    }
}
fn elf() -> Vec<u8> {
    let mut data = vec![0u8; 64];
    data[..7].copy_from_slice(b"\x7fELF\x02\x01\x01");
    data[16] = 1;
    data[18] = 62;
    data
}
fn stage(root: &Path) {
    fs::write(root.join("driver.o"), elf()).unwrap();
    package::create(root, spec()).unwrap();
}

#[test]
fn rejects_identity_and_component_mismatches() {
    let dir = tempfile::tempdir().unwrap();
    stage(dir.path());
    package::verify(dir.path(), &required()).unwrap();
    for (field, want) in [
        ("target", "unsupported runtime target"),
        ("features", "features mismatch"),
        ("abi", "ABI version mismatch"),
        ("toolchain", "toolchain identity mismatch"),
        ("component", "required runtime component"),
    ] {
        let mut req = required();
        match field {
            "target" => req.identity.target = "aarch64-unknown-linux-gnu".into(),
            "features" => {
                req.identity.features.insert("unicode".into());
            }
            "abi" => req.identity.abi = "different".into(),
            "toolchain" => req.identity.toolchain = "different".into(),
            _ => {
                req.components.insert("unicode".into());
            }
        }
        let error = package::verify(dir.path(), &req).unwrap_err();
        assert!(error.contains(want), "{field}: {error}");
    }
}

#[test]
fn rejects_missing_corrupt_and_unsafe_files_and_manifest() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    assert!(
        package::verify(root, &required())
            .unwrap_err()
            .contains("manifest")
    );
    assert!(
        package::create(root, spec())
            .unwrap_err()
            .contains("missing")
    );
    assert!(!root.join("runtime-manifest.json").exists());
    fs::write(root.join("driver.o"), b"").unwrap();
    assert!(package::create(root, spec()).unwrap_err().contains("empty"));
    assert!(!root.join("runtime-manifest.json").exists());
    stage(root);
    assert!(
        package::create(root, spec())
            .unwrap_err()
            .contains("cannot create")
    );
    let mut damaged = elf();
    damaged[63] = 1;
    fs::write(root.join("driver.o"), damaged).unwrap();
    assert!(
        package::verify(root, &required())
            .unwrap_err()
            .contains("corrupted")
    );
    fs::remove_file(root.join("driver.o")).unwrap();
    assert!(
        package::verify(root, &required())
            .unwrap_err()
            .contains("missing")
    );
    symlink("/dev/null", root.join("driver.o")).unwrap();
    assert!(
        package::verify(root, &required())
            .unwrap_err()
            .contains("symlink")
    );
    fs::write(root.join("runtime-manifest.json"), "{").unwrap();
    assert!(
        package::verify(root, &required())
            .unwrap_err()
            .contains("invalid runtime manifest")
    );
    let mut bad = spec();
    bad.components.insert("driver".into(), "../driver.o".into());
    assert!(
        package::create(root, bad)
            .unwrap_err()
            .contains("single .o filename")
    );
}

#[test]
fn verifies_all_components_and_rejects_invalid_manifest_schema() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("driver.o"), elf()).unwrap();
    fs::write(root.join("unicode.o"), elf()).unwrap();
    let mut staged = spec();
    staged
        .components
        .insert("unicode".into(), "unicode.o".into());
    staged
        .component_dependencies
        .insert("unicode".into(), BTreeSet::from(["driver".into()]));
    package::create(root, staged).unwrap();
    package::verify(root, &required()).unwrap();
    let mut incomplete = required();
    incomplete.components = BTreeSet::from(["unicode".into()]);
    assert!(
        package::verify(root, &incomplete)
            .unwrap_err()
            .contains("requires selected component")
    );
    // Corruption in an unrequested component still fails the package check.
    let mut damaged = elf();
    damaged[63] = 1;
    fs::write(root.join("unicode.o"), damaged).unwrap();
    assert!(
        package::verify(root, &required())
            .unwrap_err()
            .contains("unicode")
    );
    let path = root.join("runtime-manifest.json");
    let mut manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    manifest["schema"] = 99.into();
    fs::write(path, serde_json::to_vec(&manifest).unwrap()).unwrap();
    assert!(
        package::verify(root, &required())
            .unwrap_err()
            .contains("unsupported runtime manifest schema")
    );
}

#[test]
fn builds_v1_distribution_and_checks_architecture_and_system_requirements() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("runtime/native_cpu/package_core_v1.c");
    // The launchers do not matter here, so they need no build from scratch.
    let json = distribution::build_shared(root, &source, "cc").unwrap();
    let mut req: Requirement = serde_json::from_str(&json).unwrap();
    assert_eq!(req.identity.abi, "tessera-native-cpu-v1.0");
    assert!(req.identity.toolchain.contains(env!("TESSERA_BUILD_ID")));
    package::verify(root, &req).unwrap();
    req.available_system_requirements.clear();
    assert!(
        package::verify(root, &req)
            .unwrap_err()
            .contains("system requirement")
    );
    let object = root.join("cpu-core-v1.o");
    let symbols = Command::new("nm")
        .args(["-g", "--defined-only"])
        .arg(&object)
        .output()
        .unwrap();
    let symbols = String::from_utf8(symbols.stdout).unwrap();
    assert!(symbols.contains("nc_negotiate_v1") && symbols.contains("nc_validate_dense_v1"));
    let undefined = Command::new("nm").arg("-u").arg(&object).output().unwrap();
    assert!(
        undefined.status.success() && undefined.stdout.is_empty(),
        "{undefined:?}"
    );
    let mut bytes = fs::read(&object).unwrap();
    bytes[18] = 183; // AArch64, not the declared x86-64 target.
    fs::write(&object, bytes).unwrap();
    req.available_system_requirements
        .insert("x86_64-linux-gnu-sysv".into());
    assert!(
        package::verify(root, &req)
            .unwrap_err()
            .contains("x86-64 ELF")
    );
}

#[test]
#[ignore = "release gate: requires bubblewrap and unprivileged Linux namespaces"]
fn precompiled_v1_runtime_links_and_runs_in_clean_cpu_namespace() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("runtime/native_cpu/package_core_v1.c");
    let requirement: Requirement =
        serde_json::from_str(&distribution::build(root, &source, "cc").unwrap()).unwrap();
    package::verify(root, &requirement).unwrap();
    fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/native_cpu_package_consumer.c"),
        root.join("consumer.c"),
    )
    .unwrap();
    let header = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/native_cpu_abi/native_call_v1.h");
    if header.exists() {
        fs::copy(header, root.join("native_call_v1.h")).unwrap();
    } else {
        // The persistent workspace predates ratification; do not advance it.
        let output = Command::new("git")
            .args([
                "show",
                "37aad4c0dca6:tests/fixtures/native_cpu_abi/native_call_v1.h",
            ])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        fs::write(root.join("native_call_v1.h"), output.stdout).unwrap();
    }
    // Only staged inputs and the system C toolchain are mounted. The host
    // Rust launcher is masked, the home directory is absent, and --unshare-all
    // creates a private network namespace. Runtime source is not mounted.
    let output = Command::new("bwrap")
        .args(["--die-with-parent", "--unshare-all", "--ro-bind", "/usr", "/usr",
               "--symlink", "usr/bin", "/bin", "--symlink", "usr/lib", "/lib",
               "--symlink", "usr/lib64", "/lib64", "--dev", "/dev",
               "--ro-bind", "/dev/null", "/usr/bin/rustup",
               "--bind"])
        .arg(root).arg("/work")
        .args(["--chdir", "/work", "--clearenv", "--setenv", "PATH", "/usr/bin:/bin",
               "/usr/bin/sh", "-c",
               "test ! -x /usr/bin/rustc && test ! -x /usr/bin/cargo && gcc consumer.c cpu-core-v1.o -o consumer && ./consumer"])
        .output().expect("clean CPU test requires bubblewrap");
    assert!(output.status.success(), "namespace test: {output:?}");
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        "native CPU runtime v1 ok\n"
    );
    assert!(!root.join("package_core_v1.c").exists());
}
