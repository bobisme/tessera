//! Test-only bridge between standalone task frames and emitted machine code.
use super::*;
use crate::modules::{EffectBindings, EffectGrants, OrderedPlan, Project, VirtualProvider};
use serde_json::{Value, json};
use std::process::Command;
use std::{
    io::Write,
    process::{Output, Stdio},
};

mod scheduler_object;

fn stage_host(
    plan: &OrderedPlan<'_>,
    backend: Backend,
    scratch: &Path,
) -> Result<(), ExecutionFailure> {
    let kernels = plan.scalar_plan().task_kernels()?;
    let mut host = plan.task_probe_artifact(&kernels)?;
    let module = kernels.module.verify().map_err(|error| error.to_string())?;
    let storage = module
        .verify_storage(&kernels.contracts)
        .map_err(|error| error.to_string())?;
    let module = storage.ssa();
    let admitted = crate::native_ssa::text::admitted(module);
    let object = scratch.join("kernel.o");
    let stage = |error: &dyn std::fmt::Display| format!("{}: {error}", backend.name());
    match backend {
        Backend::Llvm => {
            let ir = llvm::emit(module, &admitted).map_err(|e| stage(&e))?;
            let path = scratch.join("kernel.ll");
            fs::write(&path, ir).map_err(|e| stage(&e))?;
            llvm::toolchain::Clang::discover()
                .and_then(|clang| {
                    clang.compile_object(&path, &object, llvm::toolchain::Optimization::O3)
                })
                .map_err(|e| stage(&e))?;
        }
        Backend::Cranelift => {
            #[cfg(feature = "native-cranelift")]
            {
                let bytes =
                    crate::native_ssa::clif::emit(module, &admitted).map_err(|e| stage(&e))?;
                fs::write(object, bytes).map_err(|e| stage(&e))?;
            }
            #[cfg(not(feature = "native-cranelift"))]
            return Err(
                backend.unavailable("compiler was built without the native-cranelift feature")
            );
        }
    }
    kernels.include_runtime(&mut host);
    assert!(host.runtime_components.contains("structured_tasks"));
    assert!(host.runtime_components.contains("native_task_utf8"));
    let length = kernels.length_kernel().expect("fixture has a text loan");
    let support = include_str!("../../tests/support/native_task_roots.rs")
        .replace("PROBE_LENGTH_KERNEL", &format!("tessera_fn_{}", length.0));
    let host = host
        .rust
        .replacen(
            "mod native_tasks {\n",
            &format!("{support}\nmod native_tasks {{\n"),
            1,
        )
        .replacen(
            "fn main() -> std::process::ExitCode {",
            "fn main() -> std::process::ExitCode {
                if std::env::var_os(\"TESSERA_TEST_TASK_ROOTS\").is_some() {
                    return scalar::verify_task_roots();
                }",
            1,
        )
        .replacen(
            "|s| [s.chars().count() as u64, VALID]",
            "|s| { crate::scalar::hold_probe_loan(); [s.chars().count() as u64, VALID] }",
            1,
        );
    assert!(host.contains("crate::scalar::hold_probe_loan()"));
    fs::write(scratch.join("host.rs"), host).map_err(|error| error.to_string())?;
    Ok(())
}

fn deployed(binary: &Path) -> Command {
    let mut command = Command::new(binary);
    command
        .current_dir(binary.parent().unwrap())
        .env_clear()
        .env("PATH", "");
    command
}

fn assert_success(output: Output, expected: &str) {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(output.stdout, expected.as_bytes());
    assert!(output.stderr.is_empty());
}

fn replay(plan: &OrderedPlan<'_>, binary: &Path) {
    for limit in [1, 3] {
        for (mode, effects) in [
            (0, "fill\noffer\nresumed\njoined\n"),
            (1, "fill\noffer\njoined\n"),
            (2, "fill\noffer\nresumed\n"),
        ] {
            let input = json!(["é😀", i64::MAX, mode, limit]).to_string();
            let grants = EffectGrants::default().stdout();
            let mut provider = VirtualProvider::default();
            let mut bindings = EffectBindings::new(&mut provider, &grants, &grants, &grants);
            let expected = plan.reference(&input, false, &mut bindings);
            assert_eq!(provider.stdout(), effects);
            let mut child = deployed(binary)
                .args(["--stdout", "--json"])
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
            let output = child.wait_with_output().unwrap();
            match expected {
                Ok((result, _)) => {
                    assert_ne!(mode, 2);
                    assert!(result.contains("Some(Err(Denied))"));
                    assert!(result.contains("received: 2"));
                    assert!(result.contains("lengths: [3, 4, 5]"));
                    assert_success(output, &format!("{effects}{result}\n"));
                }
                Err(failure) => {
                    assert_eq!(mode, 2);
                    assert_eq!(output.status.code(), Some(1));
                    assert_eq!(output.stdout, effects.as_bytes());
                    let actual: Value = serde_json::from_slice(&output.stderr).unwrap();
                    let expected = serde_json::to_value(failure).unwrap();
                    for key in ["class", "operation", "message", "declaration", "call"] {
                        assert_eq!(actual[key], expected[key], "{key}");
                    }
                }
            }
        }
    }
}

fn check_backend(backend: Backend) {
    let linked = Project::load("tests/fixtures/tasks/native-task-owners.tes")
        .unwrap()
        .link()
        .unwrap();
    let plan = linked.scalar_plan().unwrap();
    let dir = tempfile::tempdir().unwrap();
    stage_host(&plan, backend, dir.path()).unwrap();
    let binary = dir.path().join("task-owners");
    let compiled = Command::new("rustc")
        .current_dir(dir.path())
        .args([
            "--edition",
            "2024",
            "-O",
            "host.rs",
            "-C",
            "link-arg=kernel.o",
            "-o",
        ])
        .arg(&binary)
        .output()
        .unwrap();
    assert!(
        compiled.status.success(),
        "{}",
        String::from_utf8_lossy(&compiled.stderr)
    );
    assert_success(
        deployed(&binary)
            .env("TESSERA_TEST_TASK_ROOTS", "1")
            .output()
            .unwrap(),
        "task and worker roots released\n",
    );
    replay(&plan, &binary);
}

#[cfg(feature = "native-cranelift")]
#[test]
fn cranelift_task_ownership_probe() {
    check_backend(Backend::Cranelift);
}

#[test]
fn llvm_task_ownership_probe() {
    if Command::new("clang-23").arg("--version").output().is_ok() {
        check_backend(Backend::Llvm);
    }
}

#[test]
fn task_ownership_probe_refuses_scoped_file_loans() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("main.tes");
    fs::write(
        &source,
        "use std.fs as fs\n\
         use std.task as task\n\
         main(path) : String → Result (Int, Bytes) IOError ←\n  \
           n ← task.scope(unit ↦ length(path))\n  \
           bytes ← fs.withFile(path, ReadOnly, file ↦ fs.readUpTo(1, file))?\n  \
           Ok((n, bytes))\n",
    )
    .unwrap();
    let linked = Project::load(&source).unwrap().link().unwrap();
    let plan = linked.scalar_plan().unwrap();
    let Err(failure) = stage_host(&plan, Backend::Llvm, dir.path()) else {
        panic!("the probe must refuse scoped file loans before emission");
    };
    assert_eq!(failure.operation.as_deref(), Some("withFile"));
    assert_eq!(failure.class, crate::FailureClass::UnsupportedTarget);
    assert!(!dir.path().join("kernel.o").exists());
    assert!(!dir.path().join("host.rs").exists());
}
