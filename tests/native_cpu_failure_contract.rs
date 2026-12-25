//! Compare CPU reference execution with the failure records used by bn-2nf4.
use serde_json::{Value, json};
use std::{cell::RefCell, ffi::OsStr, path::Path, rc::Rc};
use tessera::{
    ExecutionFailure, FailureClass,
    composite::Program,
    memory::Budget,
    modules::{
        Capability, EffectBindings, EffectGrants, EffectProvider, IoError, Project, ProviderError,
        ScopedFile,
    },
};

#[derive(Clone, Default)]
struct World {
    events: Rc<RefCell<Vec<&'static str>>>,
    output: String,
}

impl EffectProvider for World {
    fn supports(&self, capability: Capability) -> bool {
        matches!(capability, Capability::Stdout | Capability::ReadFile)
    }

    fn print(&mut self, text: &str) -> Result<(), ProviderError> {
        if text.starts_with("partial") {
            self.output.push_str(&text[..3]);
            return Err(ExecutionFailure::new(
                FailureClass::HostAbort,
                "io.stdout",
                "test sink failed after committing a prefix",
            )
            .with_counts("bytes", 3, text.len())
            .into());
        }
        self.output.push_str(text);
        Ok(())
    }

    fn open_read(&mut self, path: &OsStr) -> Result<Box<dyn ScopedFile>, ProviderError> {
        assert_eq!(path, "file");
        self.events.borrow_mut().push("acquire");
        Ok(Box::new(FailingCleanup(self.events.clone())))
    }
}

struct FailingCleanup(Rc<RefCell<Vec<&'static str>>>);

impl ScopedFile for FailingCleanup {
    fn read_up_to(&mut self, _: u64) -> Result<Vec<u8>, ProviderError> {
        self.0.borrow_mut().push("read");
        Ok(vec![7])
    }

    fn join_pending(&mut self) -> Result<(), ProviderError> {
        self.0.borrow_mut().push("join");
        Err(IoError::TimedOut.into())
    }

    fn release(self: Box<Self>) -> Result<(), ProviderError> {
        self.0.borrow_mut().push("release");
        Err(IoError::Denied.into())
    }
}

fn portable_failure(failure: &ExecutionFailure) -> Value {
    fn relative_files(value: &mut Value) {
        match value {
            Value::Object(fields) => {
                if let Some(file) = fields.get_mut("file") {
                    let name = Path::new(file.as_str().unwrap()).file_name().unwrap();
                    *file = json!(name.to_str().unwrap());
                }
                fields.values_mut().for_each(relative_files);
            }
            Value::Array(items) => items.iter_mut().for_each(relative_files),
            _ => {}
        }
    }
    let mut record = serde_json::to_value(failure).unwrap();
    relative_files(&mut record);
    record
}

fn ordered(source: &str, input: &str) -> Value {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("main.tes");
    std::fs::write(&path, source).unwrap();
    let linked = Project::load(path).unwrap().link().unwrap();
    let plan = linked.ordered_plan().unwrap().unwrap();
    let grants = EffectGrants::default().read("file").stdout();
    let mut actual = World::default();
    let mut reference = World::default();
    let failure = plan
        .run(
            input,
            false,
            &mut EffectBindings::new(&mut actual, &grants, &grants, &grants),
        )
        .unwrap_err();
    assert_eq!(
        failure,
        plan.reference(
            input,
            false,
            &mut EffectBindings::new(&mut reference, &grants, &grants, &grants)
        )
        .unwrap_err()
    );
    assert_eq!(actual.output, reference.output);
    assert_eq!(*actual.events.borrow(), *reference.events.borrow());
    json!({
        "failure": portable_failure(&failure),
        "committed_stdout": actual.output,
        "resource_events": *actual.events.borrow(),
    })
}

#[test]
fn failure_records_match_the_production_rust_oracle() {
    let competing_errors = ordered(
        r#"use std.io (printOrFail)
over(n) ← n + 1
zero(n) ← quotient(1, n - n)
main(n) : I64 → ⟨first: I64 ∥ second: I64 ∥ later: Unit⟩ ←
  _ ← printOrFail("committed")
  ⟨first: over(n) ∥ second: zero(n) ∥ later: printOrFail("never")⟩
"#,
        "9223372036854775807",
    );
    let partial_output = ordered(
        r#"use std.io (printOrFail)
main() : () → Unit ←
  _ ← printOrFail("committed")
  _ ← printOrFail("partial")
  printOrFail("never")
"#,
        "",
    );
    let cleanup_failure = ordered(
        r#"use std.fs as fs
read(n, file) ←
  bytes ← fs.readUpTo(1, file)?
  _ ← quotient(n, n - n)
  Ok(bytes)
main(n) : Int → Result Bytes IOError ←
  fs.withFile("file", ReadOnly, read(n))
"#,
        "7",
    );
    let task_failure = ordered(
        r#"use std.task as task
use std.io (printOrFail)
running(unit) ←
  _ ← printOrFail("started")
  _ ← task.yield()
  printOrFail("never resumed")
failing(n, unit) ← n + 1
run(n, unit) ←
  _ ← task.spawn(running, ["io.stdout"])
  _ ← task.spawn(failing(n), [])
  _ ← task.spawn(unit ↦ quotient(1, n - n), [])
  task.yield()
main(n) : I64 → Unit ← task.scope(run(n))
"#,
        "9223372036854775807",
    );
    let helper = Program::parse(
        "f : Vec F32 n → Vec F32 3
pin : Vec F32 3 → Vec F32 3
relay : Vec F32 m → Vec F32 3
pin(x) ← x → abs
relay(x) ← pin(x)
f(x) ← relay(x)",
    )
    .unwrap();
    let failure = helper
        .run_f32_with_failure(&[1., 2.], "", false)
        .unwrap_err();
    assert_eq!(
        failure,
        helper
            .run_f32_with_failure(&[1., 2.], "", true)
            .unwrap_err()
    );
    let helper_origins = portable_failure(&failure);

    let allocation = Program::parse("f : Matrix Int 1 2 → Matrix Int 1 2\nf(x) ← x → abs").unwrap();
    let budget = Budget::new(16);
    let failure = allocation
        .run_int_budgeted(&[i64::MIN, 1], "", &budget)
        .unwrap_err();
    assert_eq!(failure.class, FailureClass::ResourceLimit);
    assert_eq!(budget.report().host.live, 0);
    let allocation_limit = portable_failure(&failure);

    let records = json!({
        "competing_errors": competing_errors,
        "partial_output": partial_output,
        "cleanup_failure": cleanup_failure,
        "task_failure": task_failure,
        "helper_origins": helper_origins,
        "allocation_limit": allocation_limit,
    });
    let expected: Value =
        serde_json::from_str(include_str!("fixtures/native_cpu_failure_records.json")).unwrap();
    assert_eq!(
        records,
        expected,
        "{}",
        serde_json::to_string_pretty(&records).unwrap()
    );
}
