#[path = "support/builds.rs"]
mod builds;

use std::{
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

use serde_json::Value;
use tessera::FailureClass;

#[path = "support/differential.rs"]
mod differential;
use differential::{Case, Failure, PROGRAMS, case, cases};

include!("support/typed.rs");

const CLI: &str = env!("CARGO_BIN_EXE_tessera");

fn build(source: &str, backend: &str, work: &Path) -> PathBuf {
    let path = work.join(backend);
    let output = Command::new(CLI)
        .args(["build", "--backend", backend, source, "--json", "-o"])
        .arg(&path)
        .output()
        .unwrap();
    assert!(output.status.success(), "{source} {backend}: {output:?}");
    path
}

fn run(exe: &Path, command: &[&str], case: &Case) -> Output {
    let mut child = Command::new(exe)
        .args(command)
        .args(["--dims", &case.dims])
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
        let builds = builds::backends().into_iter();
        let builds = builds.map(|backend| (backend, build(program.source, backend, work.path())));
        let builds: Vec<_> = builds.collect();
        for case in cases(program) {
            let reference = run(
                Path::new(CLI),
                &["run", program.source, "-", "--json"],
                &case,
            );
            for (backend, program_file) in &builds {
                let context = case.context(program.source, backend);
                let native = run(program_file, &["--json"], &case);
                assert_eq!(
                    result(&native, case.failure, &context, true),
                    result(&reference, case.failure, &context, true),
                    "{context}",
                );
            }
        }
    }
}

#[test]
fn native_views_preserve_sharing_and_typed_bounds_at_execution_boundaries() {
    let source = "window(x: Vec Int k) → Vec Int 2 ← x → sliceAxis(0, 1, 3)
pin(y: Vec Int 2) → Vec Int 2 ← y
f(x: Vec Int n,y: Vec Int m) → ⟨a: Vec Int 2 ∥ b: Vec Int 2 ∥ checked: Vec Int 2⟩ ←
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
    for backend in builds::backends() {
        let cpu = build(entry, backend, work.path());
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
}
