#![cfg(all(target_os = "linux", target_env = "gnu", target_arch = "x86_64"))]

use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    fs,
    io::Write,
    path::Path,
    process::{Command, Output, Stdio},
};
use tessera::{composite::NativePlan, modules::Project};

#[path = "support/clean_cpu.rs"]
mod clean_cpu;

fn cli(root: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_tessera"));
    command.current_dir(root).args(args);
    command
}

fn run(command: &mut Command, input: &str) -> Output {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

fn success(output: Output) -> String {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn inventory(root: &Path, source: &str, name: &str) -> Value {
    let output = cli(
        root,
        &["build", source, "-o", name, "--dependency-inventory"],
    )
    .output()
    .unwrap();
    serde_json::from_str(&success(output)).unwrap()
}

fn generated_rust(source: &Path) -> String {
    let linked = Project::load(source).unwrap().link().unwrap();
    linked
        .composite_program()
        .unwrap()
        .linked_rust_for(NativePlan::Auto, &linked)
        .unwrap()
}

#[test]
fn numerical_elf_uses_only_selected_components_and_runs_after_sources_are_removed() {
    numerical_cases(false);
}

#[test]
#[ignore = "release gate: requires bubblewrap and unprivileged Linux namespaces"]
fn clean_cpu_namespace() {
    numerical_cases(true);
}

fn numerical_cases(isolated: bool) {
    let build = tempfile::tempdir().unwrap();
    let root = build.path();
    fs::write(
        root.join("main.tes"),
        include_str!("fixtures/native-deployment/numerical.tes"),
    )
    .unwrap();
    let report = inventory(root, "main.tes", "app");
    assert_eq!(report["version"], 1);
    assert_eq!(report["target"], "cpu");
    assert_eq!(report["artifact"], "app");
    assert_eq!(report["external_services"], json!([]));
    assert_eq!(report["storage"], json!([]));
    assert_eq!(
        report["runtime_components"],
        json!(["checked_stdio", "vector_driver"])
    );
    let code = generated_rust(&root.join("main.tes"));
    assert!(!code.contains("fn histogram("));

    let cases = [
        ("1 2 3 400", None),
        ("1 2", Some("bounds")),
        ("9223372036854775807 1 1", Some("arithmetic")),
    ]
    .map(|(input, expected_failure)| {
        let reference = run(&mut cli(root, &["run", "main.tes", "--json"]), input);
        (input, reference, expected_failure)
    });
    let deploy = tempfile::tempdir().unwrap();
    let deployed_binary = deploy.path().join("app");
    fs::rename(root.join("app"), &deployed_binary).unwrap();
    build.close().unwrap();

    let headers = success(
        Command::new("readelf")
            .env("LC_ALL", "C")
            .args(["-W", "-l", "-d", "-s", "--demangle"])
            .arg(&deployed_binary)
            .output()
            .unwrap(),
    );
    let libraries: BTreeSet<&str> = report["system_libraries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|name| name.as_str().unwrap())
        .collect();
    assert!(libraries.contains("libc.so.6"));
    let expected = BTreeSet::from([
        "ld-linux-x86-64.so.2",
        "libc.so.6",
        "libgcc_s.so.1",
        "libm.so.6",
    ]);
    assert!(libraries.is_subset(&expected), "{libraries:?}");
    let needed: BTreeSet<_> = headers
        .lines()
        .filter(|line| line.contains("(NEEDED)"))
        .map(|line| line.split_once('[').unwrap().1.strip_suffix(']').unwrap())
        .collect();
    assert_eq!(libraries, needed);
    let loader = report["elf_interpreter"].as_str().unwrap();
    assert!(headers.contains(&format!("[Requesting program interpreter: {loader}]")));
    assert!(!headers.contains("tessera::"));
    assert!(!headers.contains("(RUNPATH)") && !headers.contains("(RPATH)"));

    if isolated {
        let mut incomplete = report.clone();
        incomplete["system_libraries"]
            .as_array_mut()
            .unwrap()
            .retain(|lib| lib != "libc.so.6");
        let denied = clean_cpu::command(&deployed_binary, &incomplete)
            .output()
            .unwrap();
        assert!(!denied.status.success());
        assert!(
            String::from_utf8_lossy(&denied.stderr).contains("libc.so.6"),
            "{denied:?}"
        );
    }
    for (input, reference, expected_failure) in cases {
        let mut command = if isolated {
            clean_cpu::command(&deployed_binary, &report)
        } else {
            let mut cmd = Command::new(&deployed_binary);
            cmd.current_dir(deploy.path()).env_clear().env("PATH", "");
            cmd
        };
        let native = run(command.arg("--json"), input);
        assert_eq!(native.status.code(), reference.status.code(), "{native:?}");
        assert_eq!(native.stdout, reference.stdout, "{input}");
        if let Some(class) = expected_failure {
            assert!(!native.status.success(), "{input}");
            let native: Value = serde_json::from_slice(&native.stderr).unwrap();
            let reference: Value = serde_json::from_slice(&reference.stderr).unwrap();
            assert_eq!(native["class"], class, "{input}");
            for field in ["class", "operation", "declaration", "counts"] {
                assert_eq!(native[field], reference[field], "{input}: {field}");
            }
        } else {
            assert!(native.status.success(), "{native:?}");
        }
    }
    assert_eq!(fs::read_dir(deploy.path()).unwrap().count(), 1);
}

#[test]
fn reachability_changes_the_selected_runtime_components() {
    let build = tempfile::tempdir().unwrap();
    let root = build.path();
    for (file, source) in [
        ("ordering.tes", include_str!("../examples/day1.tes")),
        (
            "bridge.tes",
            include_str!("fixtures/application/text-array.tes"),
        ),
        ("gradient.tes", include_str!("../examples/gradient.tes")),
    ] {
        fs::write(root.join(file), source).unwrap();
    }
    let report = inventory(root, "ordering.tes", "ordered");
    assert!(
        report["runtime_components"]
            .as_array()
            .unwrap()
            .contains(&json!("vector_ordering"))
    );
    let code = generated_rust(&root.join("ordering.tes"));
    assert!(code.contains("fn histogram("));
    assert_eq!(
        success(run(
            &mut Command::new(root.join("ordered")),
            "5 5 2 3 3 3 1 7"
        ))
        .trim(),
        "⟨most: 30, least: 14⟩"
    );

    let report = inventory(root, "bridge.tes", "bridge");
    assert_eq!(
        report["runtime_components"],
        json!([
            "array_bridge",
            "array_kernels",
            "array_view",
            "checked_stdio",
            "scalar_driver",
            "scalar_text_input",
            "scalar_values"
        ])
    );
    let report = inventory(root, "gradient.tes", "gradient");
    assert_eq!(
        report["runtime_components"],
        json!([
            "array_driver",
            "array_kernels",
            "array_reverse_mode",
            "array_view",
            "checked_stdio"
        ])
    );
}

#[test]
fn unsupported_entries_and_targets_publish_neither_binary_nor_inventory() {
    let build = tempfile::tempdir().unwrap();
    let root = build.path();
    fs::write(
        root.join("effects.tes"),
        include_str!("fixtures/application/host-array.tes"),
    )
    .unwrap();
    for (target, operation) in [("cpu", "readText"), ("cuda", "build")] {
        let output = cli(
            root,
            &[
                "build",
                "effects.tes",
                "-o",
                "app",
                "--target",
                target,
                "--dependency-inventory",
                "--json",
            ],
        )
        .output()
        .unwrap();
        assert!(!output.status.success(), "{output:?}");
        assert!(output.stdout.is_empty());
        assert!(!root.join("app").exists());
        let failure: Value = serde_json::from_slice(&output.stderr).unwrap();
        assert_eq!(failure["class"], "unsupported_target");
        assert_eq!(failure["operation"], operation);
    }
}
