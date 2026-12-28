#![cfg(all(target_os = "linux", target_env = "gnu", target_arch = "x86_64"))]

#[path = "support/builds.rs"]
mod builds;

use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Output, Stdio},
};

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

fn failure(output: Output) -> Value {
    assert!(!output.status.success());
    assert!(output.stdout.is_empty(), "{output:?}");
    serde_json::from_slice(&output.stderr).unwrap_or_else(|_| panic!("{output:?}"))
}

fn inventory(root: &Path, backend: &str) -> Value {
    let report: Value = serde_json::from_str(&success(
        cli(
            root,
            &[
                "build",
                "--backend",
                backend,
                "main.tes",
                "-o",
                backend,
                "--dependency-inventory",
            ],
        )
        .output()
        .unwrap(),
    ))
    .unwrap();
    assert_eq!(report["external_services"], json!([]));
    assert_eq!(report["storage"], json!([]));
    for library in report["system_libraries"].as_array().unwrap() {
        assert!(
            matches!(
                library.as_str().unwrap(),
                "libc.so.6" | "libm.so.6" | "libgcc_s.so.1" | "ld-linux-x86-64.so.2"
            ),
            "{library}"
        );
    }
    report
}

fn deployed(root: &Path, backend: &str, report: &Value, isolated: bool) -> Command {
    let app = root.join(backend);
    if isolated {
        clean_cpu::command(&app, report)
    } else {
        let mut command = Command::new(app);
        command.current_dir(root).env_clear().env("PATH", "");
        command
    }
}

#[test]
fn heterogeneous_native_matches_interpreter() {
    for backend in builds::backends() {
        heterogeneous_cases(backend, false);
    }
}

const BATCH: &str = include_str!("fixtures/heterogeneous-products/tuple-batch.tes");
const HIDDEN: &str = "main(data: (Matrix F32 n d, Matrix F32 n e, Vec Int d, Vec Int e)) → Matrix F32 n d ← data.1\n";

fn heterogeneous_cases(backend: &str, isolated: bool) {
    let fixtures = [
        (
            BATCH,
            vec![
                (
                    include_str!("fixtures/heterogeneous-products/full.json"),
                    None,
                ),
                (
                    include_str!("fixtures/heterogeneous-products/empty.json"),
                    None,
                ),
                (
                    include_str!("fixtures/heterogeneous-products/bad-extent.json"),
                    Some("precondition"),
                ),
                (
                    r#"[{"ids":[1],"samples":[[[3.5e38,1]],[true]],"labels":["oak"]}]"#,
                    Some("precondition"),
                ),
                (
                    r#"[{"ids":[1],"samples":[[[1,2]],[1]],"labels":["oak"]}]"#,
                    Some("precondition"),
                ),
            ],
        ),
        (
            HIDDEN,
            vec![
                ("[[[],[],[1,2],[1,2,3]]]", Some("postcondition")),
                ("[[[],[],[1,2],[1,2]]]", None),
                ("[[[[1,2],[3]],[[1],[2]],[1,2],[1]]]", Some("precondition")),
            ],
        ),
    ];
    for (source, cases) in fixtures {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("main.tes"), source).unwrap();
        let references = cases
            .into_iter()
            .map(|(input, class)| {
                (
                    input,
                    class,
                    run(&mut cli(root, &["run", "main.tes", "--json"]), input),
                )
            })
            .collect::<Vec<_>>();
        let report = inventory(root, backend);
        if backend == "rust" {
            let components = report["runtime_components"].as_array().unwrap();
            assert!(components.contains(&json!("scalar_symbolic_extents")));
        }
        fs::remove_file(root.join("main.tes")).unwrap();
        for (input, class, reference) in references {
            let native = run(
                deployed(root, backend, &report, isolated).arg("--json"),
                input,
            );
            if let Some(class) = class {
                let native = failure(native);
                let reference = failure(reference);
                assert_eq!(native["class"], class);
                for key in ["class", "operation", "message", "declaration"] {
                    assert_eq!(
                        native[key], reference[key],
                        "{key}: {native} vs {reference}"
                    );
                }
            } else {
                assert_eq!(success(native), success(reference));
            }
        }
    }
}

#[test]
#[ignore = "release gate: requires bubblewrap and unprivileged Linux namespaces"]
fn heterogeneous_apps_in_clean_cpu_namespace() {
    heterogeneous_cases("rust", true);
    ordered_batch("rust", true);
}

#[test]
fn ordered_batch_checks_extents_before_publishing_stdout() {
    for backend in builds::backends() {
        ordered_batch(backend, false);
    }
}

fn ordered_batch(backend: &str, isolated: bool) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(
        root.join("main.tes"),
        include_str!("fixtures/heterogeneous-products/batch.tes"),
    )
    .unwrap();
    let report = inventory(root, backend);
    if backend == "rust" {
        let components = report["runtime_components"].as_array().unwrap();
        for component in ["scalar_symbolic_extents", "process_stdout"] {
            assert!(components.contains(&json!(component)));
        }
    }
    let cases = [
        (
            include_str!("fixtures/heterogeneous-products/full.json"),
            true,
        ),
        (
            include_str!("fixtures/heterogeneous-products/bad-extent.json"),
            false,
        ),
    ]
    .map(|(input, valid)| {
        let reference = run(
            &mut cli(root, &["run", "main.tes", "--stdout", "--json"]),
            input,
        );
        (input, valid, reference)
    });
    fs::remove_file(root.join("main.tes")).unwrap();
    for (input, valid, reference) in cases {
        let native = run(
            deployed(root, backend, &report, isolated).args(["--stdout", "--json"]),
            input,
        );
        if valid {
            let actual = success(native);
            assert!(actual.contains("accepted batch"));
            assert_eq!(actual, success(reference));
        } else {
            let actual = failure(native);
            let expected = failure(reference);
            assert_eq!(actual["class"], "precondition");
            for key in ["class", "operation", "message", "declaration"] {
                assert_eq!(actual[key], expected[key], "{key}");
            }
        }
    }
}
