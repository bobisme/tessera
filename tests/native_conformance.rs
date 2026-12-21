#![cfg(all(
    feature = "native-cranelift",
    target_os = "linux",
    target_arch = "x86_64",
    target_env = "gnu"
))]

#[path = "../examples/native-runtime-distribution.rs"]
#[allow(dead_code)]
mod distribution;

use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

const TESSERA: &str = env!("CARGO_BIN_EXE_tessera");
const FIXTURES: &str = include_str!("fixtures/native_conformance.json");

fn output(mut command: Command, input: &str) -> Output {
    let mut child = command
        .env("CUDA_VISIBLE_DEVICES", "")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    if let Err(error) = child.stdin.take().unwrap().write_all(input.as_bytes()) {
        assert_eq!(error.kind(), std::io::ErrorKind::BrokenPipe);
    }
    child.wait_with_output().unwrap()
}

fn success(output: &Output, label: &str) {
    assert!(
        output.status.success(),
        "{label}: {}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn version(tool: &str, args: &[&str]) -> String {
    let output = Command::new(tool).args(args).output().unwrap_or_else(|e| {
        panic!("{tool} required for both-emitter conformance: {e}");
    });
    success(&output, tool);
    String::from_utf8(output.stdout).unwrap()
}

fn invoke(program: &Path, prefix: &[&str], args: &[String], input: &str) -> Output {
    let mut command = Command::new(program);
    command.args(prefix).args(args).arg("--json");
    output(command, input)
}

fn compare(reference: &Output, actual: &Output, label: &str) -> Option<String> {
    let same_stderr = if !reference.status.success() && !actual.status.success() {
        let a: Option<serde_json::Value> = serde_json::from_slice(&reference.stderr).ok();
        let b: Option<serde_json::Value> = serde_json::from_slice(&actual.stderr).ok();
        a.is_some() && a == b
    } else {
        reference.stderr == actual.stderr
    };
    if reference.status.code() == actual.status.code()
        && reference.stdout == actual.stdout
        && same_stderr
    {
        None
    } else {
        Some(format!(
            "{label}: reference ({:?}, {:?}, {}) target ({:?}, {:?}, {})",
            reference.status.code(),
            String::from_utf8_lossy(&reference.stdout),
            String::from_utf8_lossy(&reference.stderr),
            actual.status.code(),
            String::from_utf8_lossy(&actual.stdout),
            String::from_utf8_lossy(&actual.stderr)
        ))
    }
}

fn build(source: &Path, output_path: &Path, backend: &str, runtime: &Path, requirement: &Path) {
    let mut command = Command::new(TESSERA);
    command.arg("build").arg(source).arg("-o").arg(output_path);
    if backend != "rust" {
        command
            .args(["--backend", backend, "--runtime-dir"])
            .arg(runtime)
            .arg("--runtime-requirement")
            .arg(requirement);
    }
    success(
        &output(command, ""),
        &format!("build {backend}: {}", source.display()),
    );
}

#[test]
fn four_way_native_conformance() {
    let mut discrepancies = Vec::new();
    let fixtures: serde_json::Value = serde_json::from_str(FIXTURES).unwrap();
    let tools = serde_json::json!({
        "schema": 1,
        "rustc": version("rustc", &["-vV"]),
        "cargo": version("cargo", &["--version"]),
        "cc": version("cc", &["--version"]),
        "clang_23": version("clang-23", &["--version"]),
        "target": version("clang-23", &["-dumpmachine"]),
        "cranelift": "0.122.0 (Cargo.lock)",
        "fixture_schema": fixtures["version"],
    });
    eprintln!("native conformance tools: {tools}");
    if let Some(path) = std::env::var_os("TESSERA_CONFORMANCE_TOOL_RECORD") {
        fs::write(path, serde_json::to_vec_pretty(&tools).unwrap()).unwrap();
    }
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let runtime = root.join("runtime");
    fs::create_dir(&runtime).unwrap();
    let core = Path::new(env!("CARGO_MANIFEST_DIR")).join("runtime/native_cpu/package_core_v1.c");
    let requirement = root.join("requirement.json");
    fs::write(
        &requirement,
        distribution::build(&runtime, &core, "cc").unwrap(),
    )
    .unwrap();
    for fixture in fixtures["programs"].as_array().unwrap() {
        let name = fixture["name"].as_str().unwrap();
        let source = root.join(format!("{name}.tes"));
        fs::write(&source, fixture["source"].as_str().unwrap()).unwrap();
        let executables: Vec<PathBuf> = ["rust", "cranelift", "llvm"]
            .iter()
            .map(|backend| {
                let exe = root.join(format!("{name}-{backend}"));
                build(&source, &exe, backend, &runtime, &requirement);
                exe
            })
            .collect();
        let mut cases = fixture["cases"].as_array().unwrap().clone();
        // Stable LCG, seed and shape are part of the CI fixture contract.
        let mut state = 734u64;
        for _ in 0..12 {
            let (width, args) = match name {
                "scalar" => (2, vec![]),
                "vector" => (7, vec![]),
                "array" => (4, vec!["--dims", "n=3"]),
                "matrix" => (8, vec!["--dims", "m=2,k=2,n=2"]),
                _ => panic!("unknown generated fixture {name}"),
            };
            let input = (0..width)
                .map(|_| {
                    state = state
                        .wrapping_mul(6364136223846793005)
                        .wrapping_add(1442695040888963407);
                    ((state >> 32) % 41) as i64 - 20
                })
                .map(|n| n.to_string())
                .collect::<Vec<_>>()
                .join(" ");
            cases.push(serde_json::json!({"args": args, "input": input}));
        }
        for (index, case) in cases.iter().enumerate() {
            let args = case["args"]
                .as_array()
                .unwrap()
                .iter()
                .map(|s| s.as_str().unwrap().to_owned())
                .collect::<Vec<_>>();
            let input = case["input"].as_str().unwrap();
            let expected = invoke(
                Path::new(TESSERA),
                &["run", source.to_str().unwrap()],
                &args,
                input,
            );
            if let Some(failure) = case["failure"].as_bool() {
                assert_eq!(
                    !expected.status.success(),
                    failure,
                    "{name} row {index}: interpreter outcome"
                );
            } else if index < fixture["cases"].as_array().unwrap().len() {
                success(&expected, &format!("{name} row {index}: interpreter"));
            }
            for (backend, exe) in ["stock-rust", "cranelift", "llvm"]
                .into_iter()
                .zip(&executables)
            {
                let actual = invoke(exe, &[], &args, input);
                if backend == "stock-rust" && !case["stock_diagnostic"].is_null() {
                    assert_eq!(
                        expected.status.code(),
                        actual.status.code(),
                        "{name} row {index}"
                    );
                    assert_eq!(expected.stdout, actual.stdout, "{name} row {index}");
                    let mut recorded = case["stock_diagnostic"].clone();
                    recorded["declaration"]["file"] = source.to_str().unwrap().into();
                    let got: serde_json::Value = serde_json::from_slice(&actual.stderr).unwrap();
                    assert_eq!(
                        got, recorded,
                        "{name} row {index}: recorded stock disagreement changed"
                    );
                    assert!(
                        compare(&expected, &actual, name).is_some(),
                        "{name} row {index}: remove resolved stock exception"
                    );
                    continue;
                }
                if let Some(mismatch) = compare(
                    &expected,
                    &actual,
                    &format!("{name} row {index} {backend} input={input:?}"),
                ) {
                    discrepancies.push(mismatch);
                }
            }
        }
    }
    for row in fixtures["unsupported"].as_array().unwrap() {
        let name = row["name"].as_str().unwrap();
        let file = root.join(format!("unsupported-{name}.tes"));
        fs::write(&file, row["source"].as_str().unwrap()).unwrap();
        if name == "to-byte" {
            let interpreted = invoke(
                Path::new(TESSERA),
                &["run", file.to_str().unwrap()],
                &[],
                "7",
            );
            success(&interpreted, "toByte interpreter control");
        }
        for backend in ["cranelift", "llvm"] {
            let exe = root.join(format!("unsupported-{name}-{backend}"));
            let mut command = Command::new(TESSERA);
            command
                .arg("build")
                .arg(&file)
                .arg("-o")
                .arg(&exe)
                .args(["--backend", backend, "--runtime-dir"])
                .arg(&runtime)
                .arg("--runtime-requirement")
                .arg(&requirement)
                .arg("--json");
            let rejected = output(command, "");
            assert!(
                !rejected.status.success() && !exe.exists(),
                "{name} {backend}"
            );
            let diagnostic: serde_json::Value = serde_json::from_slice(&rejected.stderr).unwrap();
            assert!(
                diagnostic
                    .to_string()
                    .contains(row["reason"].as_str().unwrap()),
                "{name} {backend}: {diagnostic}"
            );
        }
    }
    assert!(discrepancies.is_empty(), "{}", discrepancies.join("\n"));
}
