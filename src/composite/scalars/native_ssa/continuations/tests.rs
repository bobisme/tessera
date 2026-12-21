use super::*;
use crate::{
    modules::{EffectBindings, EffectGrants, Project, VirtualProvider},
    native_ssa::llvm,
};
use std::{
    ffi::{CStr, CString, c_void},
    fmt::Write,
    fs,
    os::unix::ffi::OsStrExt,
    path::Path,
    process::Command,
};

struct Object(*mut c_void);

impl Object {
    fn load(path: &Path) -> Self {
        let name = CString::new(path.as_os_str().as_bytes()).unwrap();
        let handle = unsafe { libc::dlopen(name.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
        assert!(
            !handle.is_null(),
            "{}",
            unsafe { CStr::from_ptr(libc::dlerror()) }.to_string_lossy()
        );
        Self(handle)
    }

    fn entries(&self, count: usize) -> &[runtime::Kernel] {
        let address = unsafe { libc::dlsym(self.0, c"task_test_entries".as_ptr()) };
        assert!(!address.is_null());
        // The C bridge defines exactly `count` function pointers, each with
        // the verified scheduler ABI. The returned slice cannot outlive it.
        unsafe { std::slice::from_raw_parts(address.cast(), count) }
    }
}

impl Drop for Object {
    fn drop(&mut self) {
        unsafe {
            libc::dlclose(self.0);
        }
    }
}

fn with_objects(compiled: &Continuations, mut check: impl FnMut(&[runtime::Kernel], &str)) {
    let dir = tempfile::tempdir().unwrap();
    let module = compiled.module.verify().unwrap();
    let verified = module.verify_storage(&compiled.contracts).unwrap();
    let module = verified.ssa();
    let count = module.functions.len();
    let mut bridge = String::from("#include <stdint.h>\n");
    for id in 0..count {
        writeln!(
            bridge,
            "extern uint32_t tessera_fn_{id}(const uint64_t*,uint64_t*,uint64_t*);"
        )
        .unwrap();
    }
    bridge.push_str(
        "uint32_t (*const task_test_entries[])(const uint64_t*,uint64_t*,uint64_t*) = {\n",
    );
    for id in 0..count {
        writeln!(bridge, "tessera_fn_{id},").unwrap();
    }
    bridge.push_str("};\n");
    fs::write(dir.path().join("entries.c"), bridge).unwrap();
    let object = dir.path().join("kernel.o");
    let mut execute = |backend: &str| {
        let library = format!("{backend}.so");
        let output = Command::new("cc")
            .current_dir(dir.path())
            .args([
                "-shared",
                "-Wl,-z,defs",
                "entries.c",
                "kernel.o",
                "-o",
                &library,
            ])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let library = Object::load(&dir.path().join(library));
        check(library.entries(count), backend);
    };
    #[cfg(feature = "native-cranelift")]
    {
        fs::write(&object, crate::native_ssa::clif::emit(module, &[]).unwrap()).unwrap();
        execute("Cranelift");
    }
    use llvm::toolchain::{Clang, Error, Optimization};
    let clang = match Clang::discover() {
        Ok(clang) => clang,
        Err(Error::Launch { source, .. }) if source.kind() == std::io::ErrorKind::NotFound => {
            eprintln!("skipping LLVM task continuations: clang-23 is unavailable");
            return;
        }
        Err(error) => panic!("{error}"),
    };
    let ir = dir.path().join("kernel.ll");
    fs::write(&ir, llvm::emit(module, &[]).unwrap()).unwrap();
    clang
        .compile_object(&ir, &object, Optimization::O3)
        .unwrap();
    execute("LLVM");
}

fn scalar(value: plan::Value) -> Scalar {
    match value {
        plan::Value::Ints(values) => Scalar::Seq(values.into_iter().map(Scalar::Int).collect()),
        plan::Value::Pair(label, other) => {
            Scalar::Tuple([Scalar::String(label.into()), scalar(*other)].into())
        }
        plan::Value::Joined(value) => Scalar::Option(value.map(|word| Scalar::Int(word).into())),
    }
}

fn diagnostic(compiled: &Continuations, failure: runtime::Error) -> ExecutionFailure {
    let runtime::Error::Child { record, paths } = failure else {
        panic!("unexpected task runtime failure: {failure:?}");
    };
    assert_eq!(record.kind, 2, "expected a checked kernel failure");
    assert_eq!(record.has_lane, 0);
    let mut failure = compiled
        .module
        .verify()
        .unwrap()
        .static_failure(SiteId(record.site as usize))
        .unwrap();
    for path in paths {
        let mut message = String::from("root");
        for ordinal in path {
            write!(message, "/{ordinal}").unwrap();
        }
        failure.annotate_task(&message);
    }
    failure
}

fn fixture(name: &str) -> Linked {
    Project::load(Path::new("tests/fixtures/tasks").join(name))
        .unwrap()
        .link()
        .unwrap()
}

fn source(text: &str) -> (tempfile::TempDir, Linked) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("main.tes");
    fs::write(&path, text).unwrap();
    let linked = Project::load(&path).unwrap().link().unwrap();
    (dir, linked)
}

fn compare_fixture(linked: &Linked, rows: &[(String, Vec<i64>)]) {
    let plan = linked.scalar_plan().unwrap();
    let compiled = plan.scalar_plan().lower_continuations(linked).unwrap();
    with_objects(&compiled, |entries, backend| {
        for (raw, items) in rows {
            let grants = EffectGrants::default();
            let mut provider = VirtualProvider::default();
            let mut bindings = EffectBindings::new(&mut provider, &grants, &grants, &grants);
            let expected = plan
                .reference(raw, false, &mut bindings)
                .map(|(output, warnings)| {
                    assert!(warnings.is_empty());
                    output
                });
            for width in [1, 2, 8] {
                let actual = unsafe {
                    runtime::run(&compiled.program, entries, &compiled.literals, items, width)
                }
                .map(|output| format!("⟨result: {}⟩", scalar(output)))
                .map_err(|failure| diagnostic(&compiled, failure));
                assert_eq!(
                    actual.map_err(|failure| serde_json::to_value(failure).unwrap()),
                    expected
                        .clone()
                        .map_err(|failure| serde_json::to_value(failure).unwrap()),
                    "{backend}, width {width}, input {raw}",
                );
            }
        }
    });
}

#[test]
fn concurrent_pair_from_typed_source_runs_on_static_scheduler() {
    let mut large: Vec<_> = (-150..150).collect();
    let mut rows = vec![vec![], vec![1], vec![4, -3, 2], large.clone()];
    // Check both first failure within a physical wave and logical ordinals
    // beyond the scheduler's per-scope ticket bound.
    rows.push(vec![7, i64::MAX, i64::MIN]);
    large[278] = i64::MAX;
    rows.push(large);
    let rows: Vec<_> = rows
        .into_iter()
        .map(|items| (serde_json::json!([items]).to_string(), items))
        .collect();
    compare_fixture(&fixture("concurrent-pair.tes"), &rows);
}

#[test]
fn source_map_is_lowered_without_a_literal_pair() {
    let (_dir, linked) = source(
        "use std.task as task\n\
         main(items) : Seq Int → Seq Int ← task.mapConcurrent(3, x ↦ x - 5, items, [])\n",
    );
    compare_fixture(&linked, &[("[[0,1,2,3]]".into(), vec![0, 1, 2, 3])]);
}

#[test]
fn source_cancels_a_ready_worker_and_joins_without_a_result() {
    compare_fixture(
        &fixture("native-continuation-cancel.tes"),
        &[(String::new(), vec![])],
    );
}

#[test]
fn yielding_scope_worker_resumes_during_the_owner_turn() {
    let fixture =
        include_str!("../../../../../tests/fixtures/tasks/native-continuation-cancel.tes");
    let fixture = fixture.replace(
        "  _ ← task.cancel(child)",
        "  _ ← task.yield()\n  _ ← task.cancel(child)",
    );
    let (_dir, linked) = source(&fixture);
    compare_fixture(&linked, &[(String::new(), vec![])]);

    let failing = fixture.replace("  42\n", "  9223372036854775807 + 1\n");
    let (_dir, linked) = source(&failing);
    compare_fixture(&linked, &[(String::new(), vec![])]);
}

#[test]
fn continuation_admission_refuses_provider_calls_and_yielding_peers() {
    let (_dir, linked) = source(
        "use std.task as task\n\
         use std.time (monotonicNow)\n\
         work(x) ←\n  \
           _ ← monotonicNow()\n  \
           x\n\
         main(xs) : Seq Int → Seq Int ← task.mapConcurrent(2, work, xs, [])\n",
    );
    let plan = linked.scalar_plan().unwrap();
    let Err(failure) = plan.scalar_plan().lower_continuations(&linked) else {
        panic!("provider operation was admitted");
    };
    assert_eq!(failure.class, crate::FailureClass::UnsupportedTarget);
    assert_eq!(failure.operation.as_deref(), Some("monotonicNow"));

    let fixture =
        include_str!("../../../../../tests/fixtures/tasks/native-continuation-cancel.tes");
    let fixture = fixture.replace(
        "  _ ← task.cancel(child)",
        "  _ ← task.spawn(worker, [])\n  _ ← task.cancel(child)",
    );
    let (_dir, linked) = source(&fixture);
    let plan = linked.scalar_plan().unwrap();
    let Err(failure) = plan.scalar_plan().lower_continuations(&linked) else {
        panic!("a yielding worker with peers was admitted");
    };
    assert!(failure.message.contains("must be the only child"));
}
