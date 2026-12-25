use std::{
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

use serde_json::Value;
use tessera::FailureClass;

#[path = "support/differential.rs"]
mod differential;
use differential::{Case, Failure, PROGRAMS, TreeDifference, case, cases};

include!("support/typed.rs");

const CLI: &str = env!("CARGO_BIN_EXE_tessera");

fn build(source: &str, target: &str, work: &Path) -> Result<PathBuf, Output> {
    let path = work.join(target);
    let output = Command::new(CLI)
        .args([
            "build",
            "--backend",
            "rust",
            source,
            "--json",
            "--target",
            target,
            "-o",
        ])
        .arg(&path)
        .output()
        .unwrap();
    if output.status.success() {
        Ok(path)
    } else {
        Err(output)
    }
}

fn run(exe: &Path, command: &[&str], case: &Case) -> Output {
    let mut child = Command::new(exe)
        .args(command)
        .args(["--dims", &case.dims])
        .env_remove("TESSERA_GPU_TF32")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(case.input.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

fn failure_document(output: &Output) -> Value {
    serde_json::from_slice(&output.stderr).unwrap_or_else(|error| {
        panic!("missing structured Tessera diagnostic: {error}\n{output:?}")
    })
}

fn result<'a>(
    output: &'a Output,
    failure: Option<Failure>,
    context: &str,
    typed: bool,
) -> Option<&'a str> {
    let stdout = std::str::from_utf8(&output.stdout).unwrap().trim_end();
    match failure {
        None => {
            assert!(output.status.success(), "{context}: {output:?}");
            assert!(!stdout.is_empty(), "{context}: missing result");
            Some(stdout)
        }
        Some(failure) => {
            assert_eq!(output.status.code(), Some(1), "{context}: {output:?}");
            assert!(
                stdout.is_empty(),
                "{context}: unexpected partial result {stdout:?}"
            );
            if typed {
                let diagnostic = failure_document(output);
                assert_eq!(
                    diagnostic["class"],
                    failure.class.as_str(),
                    "{context}: {diagnostic}"
                );
                assert_eq!(
                    diagnostic["operation"], failure.operation,
                    "{context}: {diagnostic}"
                );
            }
            None
        }
    }
}

#[test]
fn cpu_agrees_with_interpreter() {
    for program in &PROGRAMS {
        let work = tempfile::tempdir().unwrap();
        let cpu = build(program.source, "cpu", work.path()).unwrap();
        for case in cases(program) {
            let context = case.context(program.source, "cpu");
            let reference = run(
                Path::new(CLI),
                &["run", program.source, "-", "--json"],
                &case,
            );
            let native = run(&cpu, &["--json"], &case);
            assert_eq!(
                result(&native, case.failure, &context, true),
                result(&reference, case.failure, &context, true),
                "{context}",
            );
        }
    }
}

#[test]
fn native_views_preserve_sharing_and_typed_bounds_at_execution_boundaries() {
    let source = "window(x) : Vec Int k → Vec Int 2 ← x → sliceAxis 0 1 3
pin(y) : Vec Int 2 → Vec Int 2 ← y
f(x,y) : Vec Int n × Vec Int m → ⟨a: Vec Int 2 ∥ b: Vec Int 2 ∥ checked: Vec Int 2⟩ ←
  a ← window(x)
  b ← window(x) → compact
  checked ← pin(y)
  ⟨a: a ∥ b: b ∥ checked: checked⟩
";
    let program = parse_typed(source).unwrap();
    assert!(program.explain().contains("CPU forward shares call"));
    let generated = program.rust().unwrap();
    assert_eq!(generated.matches(".slice_path(0,1,3,").count(), 1);
    let outputs = program
        .int_output_views(&[1, 2, 3, 4, 5], "n=3,m=2")
        .unwrap();
    assert_eq!(outputs[0].view.backing(), [1, 2, 3]);
    assert_eq!(outputs[1].view.backing(), [2, 3]);
    assert!(!outputs[0].view.shares_storage(&outputs[1].view));

    let work = tempfile::tempdir().unwrap();
    let entry = work.path().join("views.tes");
    std::fs::write(&entry, source).unwrap();
    let entry = entry.to_str().unwrap();
    let cpu = build(entry, "cpu", work.path()).unwrap();
    for (dims, input, expected_error) in [
        ("n=3,m=2", "1 2 3 4 5", None),
        ("n=2,m=1", "1 2 3", Some("sliceAxis")),
        ("n=3,m=1", "1 2 3 4", Some("array_call_shape")),
    ] {
        let case = case(0, "strided result", dims, input);
        let reference = run(Path::new(CLI), &["run", entry, "-", "--json"], &case);
        let native = run(&cpu, &["--json"], &case);
        if let Some(operation) = expected_error {
            let expected = Failure {
                class: FailureClass::Bounds,
                operation,
            };
            assert!(result(&reference, Some(expected), dims, true).is_none());
            assert!(result(&native, Some(expected), dims, true).is_none());
            let mut native = failure_document(&native);
            let mut reference = failure_document(&reference);
            let native_message = native.as_object_mut().unwrap().remove("message").unwrap();
            let cli_message = reference
                .as_object_mut()
                .unwrap()
                .remove("message")
                .unwrap();
            // Linked CLI diagnostics add human-readable paths and notes.
            assert!(
                cli_message
                    .as_str()
                    .unwrap()
                    .contains(native_message.as_str().unwrap()),
                "{dims}: {cli_message} vs {native_message}"
            );
            assert_eq!(native, reference, "{dims}");
        } else {
            assert_eq!(
                result(&native, None, dims, true),
                result(&reference, None, dims, true)
            );
        }
    }
}

fn tokens(text: &str) -> Vec<String> {
    let mut separated = String::new();
    for ch in text.chars() {
        if "⟨⟩[]:,".contains(ch) {
            separated.extend([' ', ch, ' ']);
        } else {
            separated.push(ch);
        }
    }
    separated.split_whitespace().map(str::to_owned).collect()
}

fn compare_tree(actual: &str, expected: &str, context: &str) {
    let actual = tokens(actual);
    let expected = tokens(expected);
    assert_eq!(actual.len(), expected.len(), "{context}");
    for (a, b) in actual.iter().zip(&expected) {
        if let (Ok(a), Ok(b)) = (a.parse::<f64>(), b.parse::<f64>()) {
            assert!(
                a.is_finite() && b.is_finite() && (a - b).abs() <= 2e-6 + 2e-6 * b.abs(),
                "{context}: {a} vs {b}"
            );
        } else {
            assert_eq!(a, b, "{context}");
        }
    }
}

#[test]
#[ignore = "optional: requires NVIDIA driver and sm_70 or later; run with --ignored --nocapture"]
fn gpu_agrees_under_documented_policy() {
    for target in ["cuda", "cuda-tree"] {
        for program in &PROGRAMS {
            let work = tempfile::tempdir().unwrap();
            let gpu = match build(program.source, target, work.path()) {
                Ok(gpu) => gpu,
                Err(output) => {
                    let failure = failure_document(&output);
                    assert!(!program.gpu, "{} {target}: {failure}", program.source);
                    assert_eq!(failure["class"], "unsupported_target", "{output:?}");
                    eprintln!(
                        "unsupported: {} {target}: {}",
                        program.source, failure["message"]
                    );
                    continue;
                }
            };
            for case in cases(program) {
                let context = case.context(program.source, target);
                let device = run(&gpu, &[], &case);
                let stderr = String::from_utf8_lossy(&device.stderr);
                if stderr.contains("cannot load libcuda.so.1")
                    || stderr.contains("cuInit failed (status 100)")
                    || stderr.contains("cuDeviceGet failed (status 100)")
                {
                    eprintln!("hardware unavailable: {context}: {stderr}");
                    return;
                }
                let reference = run(
                    Path::new(CLI),
                    &["run", program.source, "-", "--json"],
                    &case,
                );
                let expected = result(&reference, case.failure, &context, true);
                if target == "cuda" {
                    assert_eq!(
                        result(&device, case.failure, &context, false),
                        expected,
                        "{context}"
                    );
                    continue;
                }
                match case.tree_difference {
                    Some(TreeDifference::Cancellation) => {
                        let actual = result(&device, None, &context, false).unwrap();
                        assert_eq!(expected, Some("⟨result: 1⟩"), "{context}");
                        assert_eq!(actual, "⟨result: 0⟩", "{context}");
                        eprintln!("expected approximation: {context}: 1 → 0");
                    }
                    Some(TreeDifference::AvoidsOrderedOverflow) => {
                        let actual = result(&device, None, &context, false).unwrap();
                        assert_eq!(expected, None, "{context}");
                        compare_tree(actual, "⟨result: 3e38⟩", &context);
                        eprintln!(
                            "checked outcome difference: {context}: arithmetic failure → return"
                        );
                    }
                    None => {
                        let actual = result(&device, case.failure, &context, false);
                        if let (Some(actual), Some(expected)) = (actual, expected) {
                            compare_tree(actual, expected, &context);
                        }
                    }
                }
            }
            eprintln!("compared: {} {target}", program.source);
        }
    }
}
