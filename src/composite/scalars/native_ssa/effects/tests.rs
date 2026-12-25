use super::*;
use crate::{
    FailureClass,
    modules::{
        Capability, EffectGrants, EffectProvider, IoError, Project, ProviderError, ReadOutput,
        ReadRequest, ScopedFile,
    },
    native_ssa::llvm,
    observe::{
        CapturePolicy, Classification,
        Grant::Metadata as Capture,
        effects::{EffectTrace, Record},
    },
};
use std::{
    cell::{Cell, RefCell},
    ffi::{CStr, CString, OsStr, c_void},
    fs,
    num::NonZeroU64,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    process::Command,
    rc::Rc,
};

type Entry = unsafe extern "C" fn(*const u64, *mut u64, *mut u64) -> u32;

struct Library(*mut c_void);

impl Library {
    fn load(path: &Path) -> Self {
        let path = CString::new(path.as_os_str().as_bytes()).unwrap();
        let handle = unsafe { libc::dlopen(path.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
        assert!(
            !handle.is_null(),
            "{}",
            unsafe { CStr::from_ptr(libc::dlerror()) }.to_string_lossy()
        );
        Self(handle)
    }

    fn entry(&self) -> Entry {
        let address = unsafe { libc::dlsym(self.0, c"effect_test_entry".as_ptr()) };
        assert!(!address.is_null(), "missing effect_test_entry");
        unsafe { std::mem::transmute::<*mut c_void, Entry>(address) }
    }
}

impl Drop for Library {
    fn drop(&mut self) {
        unsafe { libc::dlclose(self.0) };
    }
}

fn command(command: &mut Command) {
    let output = command.output().unwrap();
    assert!(
        output.status.success(),
        "{command:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// The shared JSON sources name their reference count so.
const SHARED: &str = "#![allow(dead_code)]\nmod shared { pub(crate) use std::rc::Rc as Arc; }\n";

struct Objects {
    dir: tempfile::TempDir,
}

impl Objects {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        // One archive holds the effect shims and the storage they share.
        let runtime = Path::new(env!("CARGO_MANIFEST_DIR")).join("runtime/native_cpu");
        let modules = [
            "effects_v1",
            "bytes_v1",
            "sequence_i64_v1",
            "utf8_v1",
            "rows_v1",
            "tokens_v1",
        ];
        let fixture: String = std::iter::once(SHARED.into())
            .chain(modules.map(|name| {
                let path = runtime.join(format!("{name}.rs"));
                format!("#[path = {path:?}]\npub mod {name};\n")
            }))
            .collect();
        let path = dir.path().join("bridge.rs");
        fs::write(&path, fixture).unwrap();
        command(
            Command::new("rustc")
                .current_dir(dir.path())
                .args([
                    "--edition=2024",
                    "--crate-type=staticlib",
                    "-C",
                    "panic=abort",
                    "-C",
                    "opt-level=2",
                    "-C",
                    "relocation-model=pic",
                    "-o",
                    "libbridge.a",
                ])
                .arg(path),
        );
        Self { dir }
    }

    fn run(&self, module: Verified<'_>, id: FunctionId, mut check: impl FnMut(Entry, &str)) {
        let path = self.dir.path();
        let admitted = super::admitted(module);
        // The compiler deliberately hides private entry symbols from dynamic
        // lookup. Export only this test-specific forwarding symbol.
        fs::write(
            path.join("test-entry.c"),
            format!(
                "#include <stdint.h>\n\
             extern uint32_t tessera_fn_{id}(const uint64_t *, uint64_t *, uint64_t *);\n\
             uint32_t effect_test_entry(const uint64_t *a, uint64_t *r, uint64_t *f) {{\n\
                 return tessera_fn_{id}(a,r,f);\n\
             }}\n",
                id = id.0,
            ),
        )
        .unwrap();
        let execute = |backend: &str, check: &mut dyn FnMut(Entry, &str)| {
            command(Command::new("cc").current_dir(path).args([
                "-shared",
                "-Wl,-z,defs",
                "-o",
                "program.so",
                "kernel.o",
                "test-entry.c",
                "libbridge.a",
                "-lgcc_s",
            ]));
            let library = Library::load(&path.join("program.so"));
            check(library.entry(), backend);
        };
        #[cfg(feature = "native-cranelift")]
        {
            fs::write(
                path.join("kernel.o"),
                crate::native_ssa::clif::emit(module, &admitted).unwrap(),
            )
            .unwrap();
            execute("Cranelift", &mut check);
        }
        use llvm::toolchain::{Helper, Optimization};
        let Some(helper) = Helper::for_tests() else {
            return;
        };
        let ir = path.join("kernel.ll");
        fs::write(&ir, llvm::emit(module, &admitted).unwrap()).unwrap();
        for level in [Optimization::O0, Optimization::O3] {
            helper
                .compile_object(&ir, &path.join("kernel.o"), level)
                .unwrap();
            execute(&format!("LLVM {level:?}"), &mut check);
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Faults {
    step_budget: Option<usize>,
    no_stdout: bool,
    read: bool,
    cancel_read: bool,
    join: bool,
    release: bool,
    write: bool,
}

type Events = Rc<RefCell<Vec<String>>>;

struct Provider {
    steps: usize,
    events: Events,
    live: Rc<Cell<usize>>,
    faults: Faults,
}

impl EffectProvider for Provider {
    fn requires_source_steps(&self) -> bool {
        true
    }

    fn before_step(&mut self) -> Result<(), ExecutionFailure> {
        self.steps += 1;
        if let Some(limit) = self.faults.step_budget
            && self.steps > limit
        {
            return Err(ExecutionFailure::new(
                FailureClass::ResourceLimit,
                "source fuel",
                "source step budget exhausted",
            )
            .with_counts("source_steps", self.steps, limit));
        }
        Ok(())
    }
    fn supports(&self, capability: Capability) -> bool {
        if capability == Capability::Stdout && self.faults.no_stdout {
            return false;
        }
        matches!(
            capability,
            Capability::Stdout
                | Capability::ReadFile
                | Capability::ReadText
                | Capability::WriteText
                | Capability::ReplaceFileAtomic
        )
    }

    fn print(&mut self, text: &str) -> Result<(), ProviderError> {
        self.events.borrow_mut().push(format!("print:{text}"));
        Ok(())
    }

    fn write_text(&mut self, path: &str, text: &str) -> Result<(), ProviderError> {
        self.events
            .borrow_mut()
            .push(format!("write:{path}:{text}"));
        if self.faults.write {
            Err(IoError::DiskFull.into())
        } else {
            Ok(())
        }
    }

    fn open_read(&mut self, path: &OsStr) -> Result<Box<dyn ScopedFile>, ProviderError> {
        let path = path.to_str().unwrap().to_owned();
        self.events.borrow_mut().push(format!("{path}:open"));
        self.live.set(self.live.get() + 1);
        Ok(Box::new(File {
            path,
            live: Rc::clone(&self.live),
            events: Rc::clone(&self.events),
            faults: self.faults,
            joined: false,
            reads: 0,
        }))
    }
    fn supports_bounded_read(&self) -> bool {
        true
    }

    fn read_bounded(
        &mut self,
        path: &OsStr,
        request: ReadRequest,
    ) -> Result<ReadOutput, ProviderError> {
        let ReadRequest::Bytes(limit) = request else {
            panic!("expected byte request")
        };
        self.events
            .borrow_mut()
            .push(format!("{}:bounded:{limit}", path.to_str().unwrap()));
        let bytes = vec![1, 0, 255];
        if bytes.len() > limit {
            Err(IoError::LimitExceeded.into())
        } else {
            Ok(ReadOutput::Bytes(bytes))
        }
    }

    fn replace_file_atomic(&mut self, path: &str, bytes: &[u8]) -> Result<(), ProviderError> {
        self.events
            .borrow_mut()
            .push(format!("replace:{path}:{bytes:?}"));
        if self.faults.write {
            Err(IoError::DiskFull.into())
        } else {
            Ok(())
        }
    }
}

struct File {
    path: String,
    events: Events,
    live: Rc<Cell<usize>>,
    faults: Faults,
    reads: usize,
    joined: bool,
}

impl ScopedFile for File {
    fn read_up_to(&mut self, limit: u64) -> Result<Vec<u8>, ProviderError> {
        assert!(!self.joined);
        self.events
            .borrow_mut()
            .push(format!("{}:read:{limit}", self.path));
        if self.faults.cancel_read {
            return Err(ProviderError::Abort(ExecutionFailure::new(
                FailureClass::HostAbort,
                "readUpTo",
                "provider cancelled the read",
            )));
        }
        if self.faults.read {
            return Err(IoError::Interrupted.into());
        }
        self.reads += 1;
        Ok(if limit != 0 && self.reads == 1 {
            vec![7]
        } else {
            vec![]
        })
    }

    fn join_pending(&mut self) -> Result<(), ProviderError> {
        assert!(!self.joined);
        self.joined = true;
        self.events.borrow_mut().push(format!("{}:join", self.path));
        if self.faults.join {
            Err(IoError::Interrupted.into())
        } else {
            Ok(())
        }
    }

    fn release(self: Box<Self>) -> Result<(), ProviderError> {
        assert!(self.joined);
        self.events
            .borrow_mut()
            .push(format!("{}:release", self.path));
        self.live.set(self.live.get() - 1);
        if self.faults.release {
            Err(IoError::Closed.into())
        } else {
            Ok(())
        }
    }
}

type Outcome = Result<(String, Vec<String>), ExecutionFailure>;
type Observation = (Outcome, Vec<String>, Vec<Record>, usize);

fn observe(
    grants: &EffectGrants,
    faults: Faults,
    invoke: impl FnOnce(&mut EffectBindings<'_>) -> Outcome,
) -> Observation {
    let mut provider = Provider {
        events: Default::default(),
        live: Default::default(),
        faults,
        steps: 0,
    };
    let mut trace = EffectTrace::new(
        CapturePolicy::new(Capture, Capture, Capture, Capture),
        Classification::Public,
        128,
        NonZeroU64::MIN,
    )
    .unwrap();
    let outcome = invoke(
        &mut EffectBindings::new(&mut provider, grants, grants, grants)
            .with_trace(&mut trace)
            .at_virtual_tick(0),
    );
    assert_eq!(provider.live.get(), 0, "scope resource leaked");
    assert_eq!(trace.health().capacity_drops, 0);
    let events = provider.events.borrow().clone();
    (
        outcome,
        events,
        trace.pending().copied().collect(),
        provider.steps,
    )
}

fn compare(objects: &Objects, linked: &Linked, cases: &[(&str, EffectGrants, Faults, &[&str])]) {
    let plan = linked.ordered_plan().unwrap().unwrap();
    plan.with_native_effects(|verified, id, native| {
        objects.run(verified.ssa(), id, |entry, backend| {
            for &(input, ref grants, faults, expected_events) in cases {
                let reference = observe(grants, faults, |bindings| {
                    plan.with_bindings(bindings, |bindings| {
                        plan.scalar_plan()
                            .run_ordered(input, false, Some(bindings), true, true)
                    })
                });
                let emitted = observe(grants, faults, |bindings| unsafe {
                    native.run_entry(input, bindings, entry)
                });
                assert_eq!(reference.1, expected_events, "reference {input}");
                assert_eq!(emitted, reference, "{backend} {input}");
            }
        });
    })
    .unwrap();
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

#[test]
fn native_effects_replay_first_failures_with_one_committed_print() {
    let objects = Objects::new();
    let project = Project::load(fixture("first-failure-order.tes")).unwrap();
    for entry in ["bindings", "arguments", "pipeline", "fields"] {
        let linked = project.link_entry(Some(entry), false).unwrap();
        compare(
            &objects,
            &linked,
            &[
                (
                    "9223372036854775807",
                    EffectGrants::default().stdout(),
                    Faults::default(),
                    &["print:committed"],
                ),
                (
                    "1",
                    EffectGrants::default().stdout(),
                    Faults::default(),
                    &["print:committed"],
                ),
                ("1", EffectGrants::default(), Faults::default(), &[]),
                (
                    "invalid integer",
                    EffectGrants::default().stdout(),
                    Faults {
                        no_stdout: true,
                        ..Default::default()
                    },
                    &[],
                ),
            ],
        );
    }
}

fn source(text: &str) -> (tempfile::TempDir, Linked) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("entry.tes");
    fs::write(&path, text).unwrap();
    let linked = Project::load(&path).unwrap().link().unwrap();
    (dir, linked)
}

/// Failures of two places are equal, and a run that has no word for one more
/// stops with the reason. Nothing wraps around to the word of another.
#[test]
fn native_effects_stop_when_failures_run_out_of_words() {
    let objects = Objects::new();
    let (_dir, linked) = source(
        "use std.fs (tryReadBytes)
use std.seq (range)
failed(k) : Int → Result Bytes IOError ← if k = 0 then tryReadBytes(\"data\", 1) else tryReadBytes(\"data\", 2)
main(n) : Int → Int ←
  first ← failed(0)
  fold((total, k) ↦ (if failed(k) = first then total + 1 else total), 0, range(1, n + 1))
",
    );
    let grants = EffectGrants::default().read("data");
    let plan = linked.ordered_plan().unwrap().unwrap();
    plan.with_native_effects(|verified, id, native| {
        objects.run(verified.ssa(), id, |entry, backend| {
            let run = |input: &str| {
                let invoke = |bindings: &mut EffectBindings<'_>| unsafe {
                    native.run_entry(input, bindings, entry)
                };
                observe(&grants, Faults::default(), invoke).0
            };
            assert_eq!(run("4").unwrap().0, "⟨result: 4⟩", "{backend}");
            super::runtime::LOWERED.set(3);
            let fits = run("2");
            let full = run("3");
            super::runtime::LOWERED.set(super::io_errors::LIMIT);
            assert_eq!(fits.unwrap().0, "⟨result: 2⟩", "{backend}");
            let full = full.unwrap_err();
            assert_eq!(full.class, FailureClass::ResourceLimit, "{backend}");
            let why = "a run keeps at most 3 I/O failures";
            assert_eq!(full.message, why, "{backend}");
        });
    })
    .unwrap();
}

#[test]
fn native_effects_scope_partial_reads_early_returns_and_release() {
    let objects = Objects::new();
    let (_dir, linked) = source(
        r#"
use std.fs as fs
use std.io (printOrFail)
main(path, n) : String × Int → Result Int IOError ←
  _ ← printOrFail("before")
  count ← fs.withFile(path, ReadOnly, file ↦ useFile(file, n))?
  _ ← printOrFail("after")
  Ok(count)
useFile(file, n) ←
  head ← fs.readUpTo(4, file)?
  _ ← printOrFail("inside")
  tail ← fs.readUpTo(4, file)?
  Ok(length(head) + length(tail) + quotient(4,n))
"#,
    );
    let grants = || EffectGrants::default().stdout().read("data");
    let complete = [
        "print:before",
        "data:open",
        "data:read:4",
        "print:inside",
        "data:read:4",
        "data:join",
        "data:release",
    ];
    let early = [
        "print:before",
        "data:open",
        "data:read:4",
        "data:join",
        "data:release",
    ];
    compare(
        &objects,
        &linked,
        &[
            (
                r#"["data",2]"#,
                grants(),
                Faults::default(),
                &[complete.as_slice(), &["print:after"]].concat(),
            ),
            (
                r#"["data",0]"#,
                grants(),
                Faults {
                    join: true,
                    release: true,
                    ..Default::default()
                },
                &complete,
            ),
            (
                r#"["data",2]"#,
                grants(),
                Faults {
                    read: true,
                    release: true,
                    ..Default::default()
                },
                &early,
            ),
            (
                r#"["data",2]"#,
                grants(),
                Faults {
                    cancel_read: true,
                    ..Default::default()
                },
                &early,
            ),
            (
                r#"["data",2]"#,
                grants(),
                Faults {
                    release: true,
                    ..Default::default()
                },
                &complete,
            ),
            (
                r#"["data",2]"#,
                EffectGrants::default().stdout(),
                Faults::default(),
                &["print:before"],
            ),
        ],
    );
}

#[test]
fn native_effects_unwind_nested_scopes_inside_out() {
    let objects = Objects::new();
    let (_dir, linked) = source(
        r#"
use std.fs as fs
main(n) : Int → Result Int IOError ← fs.withFile("outer", ReadOnly, file ↦ outer(file, n))
outer(file, n) ←
  bytes ← fs.readUpTo(3, file)?
  inner ← fs.withFile("inner", ReadOnly, file ↦ finish(file, n))?
  Ok(length(bytes) + inner)
finish(file, n) ←
  bytes ← fs.readUpTo(2, file)?
  Ok(length(bytes) + quotient(1, n))
"#,
    );
    let events = [
        "outer:open",
        "outer:read:3",
        "inner:open",
        "inner:read:2",
        "inner:join",
        "inner:release",
        "outer:join",
        "outer:release",
    ];
    compare(
        &objects,
        &linked,
        &[
            (
                "0",
                EffectGrants::default().read("outer").read("inner"),
                Faults {
                    join: true,
                    release: true,
                    ..Default::default()
                },
                &events,
            ),
            (
                "1",
                EffectGrants::default().read("outer").read("inner"),
                Faults::default(),
                &events,
            ),
        ],
    );
}

#[test]
fn native_effects_write_result_and_later_output_follow_production_order() {
    let objects = Objects::new();
    let (_dir, linked) = source(
        r#"
use std.fs (tryWriteText)
use std.io (printOrFail)
main(path, text) : String × String → Result Int IOError ←
  _ ← printOrFail("before")
  _ ← tryWriteText(path, text)?
  _ ← printOrFail("after")
  Ok(9)
"#,
    );
    let grants = || EffectGrants::default().stdout().write("output");
    compare(
        &objects,
        &linked,
        &[
            (
                r#"["output","é\u0000"]"#,
                grants(),
                Faults::default(),
                &["print:before", "write:output:é\0", "print:after"],
            ),
            (
                r#"["output","value"]"#,
                grants(),
                Faults {
                    write: true,
                    ..Default::default()
                },
                &["print:before", "write:output:value"],
            ),
            (
                r#"["output","value"]"#,
                EffectGrants::default().stdout(),
                Faults::default(),
                &["print:before"],
            ),
        ],
    );
}

#[test]
fn native_effects_transfer_actual_bounded_bytes_to_atomic_replacement() {
    let objects = Objects::new();
    let (_dir, linked) = source(
        r#"
use std.fs (tryReadBytes, replaceFileAtomic)
use std.io (printOrFail)
main(limit) : Int → Result Bytes IOError ←
  bytes ← tryReadBytes("data", limit)?
  _ ← replaceFileAtomic("output", bytes)?
  _ ← printOrFail("after")
  Ok(bytes)
"#,
    );
    let grants = || {
        EffectGrants::default()
            .stdout()
            .read("data")
            .write("output")
    };
    compare(
        &objects,
        &linked,
        &[
            (
                "3",
                grants(),
                Faults::default(),
                &[
                    "data:bounded:3",
                    "replace:output:[1, 0, 255]",
                    "print:after",
                ],
            ),
            ("2", grants(), Faults::default(), &["data:bounded:2"]),
            (
                "3",
                grants(),
                Faults {
                    write: true,
                    ..Default::default()
                },
                &["data:bounded:3", "replace:output:[1, 0, 255]"],
            ),
        ],
    );
}

#[test]
fn native_effects_refuse_unsupported_operations_before_consumer() {
    for (operation, text) in [
        (
            "tryReadText",
            r#"
use std.fs (tryReadText)
main(n) : Int → Int ←
  if n = 0 then 1 else
    match tryReadText("data")
      Ok(_) → 2
      Err(_) → 3
"#,
        ),
        // Only the runtime of a package can index the table of the counts.
        (
            "unicodeWordFrequencies",
            r#"
use std.fs (streamFile)
use std.text (countUtf8Words)
main(n) : Int → Int ←
  match countUtf8Words((n, n, n), streamFile(4, "data"))
    Ok(_) → 2
    Err(_) → 3
"#,
        ),
    ] {
        let (_dir, linked) = source(text);
        let plan = linked.ordered_plan().unwrap().unwrap();
        let error = plan
            .with_native_effects(|_, _, _| panic!("{operation} reached emitter"))
            .unwrap_err();
        assert_eq!(error.class, FailureClass::UnsupportedTarget);
        assert_eq!(error.operation.as_deref(), Some(operation));
        // The packaged launcher admits both.
        plan.with_standalone_provider(|_, _| ()).unwrap();
    }
}

/// Without them, a program that relies on its shutdown would not run it.
#[test]
fn packaged_builds_refuse_serve_loops() {
    for (operation, body) in [
        ("serve", "task.serve(unit ↦ n, i ↦ (), reason ↦ ())"),
        ("requestStop", "task.requestStop()"),
    ] {
        let (_dir, linked) = source(&format!(
            "use std.task as task\nmain(n) : Int → Int ←\n  _ ← {body}\n  n\n"
        ));
        let plan = linked.ordered_plan().unwrap().unwrap();
        let error = plan
            .with_standalone_provider(|_, _| panic!("{operation} reached the emitter"))
            .unwrap_err();
        assert_eq!(error.class, FailureClass::UnsupportedTarget);
        assert_eq!(error.operation.as_deref(), Some(operation), "{error}");
    }
}

/// A handle cannot go into the row of a body or a release (bn-2pwjv). A file
/// beside a bracket, or around one, does not matter.
#[test]
fn packaged_brackets_refuse_files_inside() {
    const HEAD: &str = "use std.task as task
use std.fs (withFile, readUpTo, streamFile)
use std.text (countUtf8Words)
size(file) ← Ok(length(readUpTo(4, file)?))
undo(n, outcome) ← ()
";
    for (operation, body) in [
        (
            "withFile",
            "task.bracket(n, i ↦ withFile(\"data\", ReadOnly, file ↦ Ok(i)), undo)",
        ),
        (
            "readUpTo",
            "withFile(\"data\", ReadOnly, file ↦ task.bracket(n, i ↦ size(file), undo))",
        ),
        ("streamFile", "Ok(task.bracket(n, i ↦ words(4), undo))"),
        (
            "",
            "withFile(\"data\", ReadOnly, file ↦ around(size(file)?))",
        ),
        (
            "",
            "Ok(task.bracket(n, i ↦ i, undo) + withFile(\"data\", ReadOnly, size)?)",
        ),
    ] {
        let words = "words(n) ← match countUtf8Words((n, n, n), streamFile(4, \"data\"))
  Ok(_) → 2
  Err(_) → 3
around(n) ← Ok(task.bracket(n, i ↦ i, undo))
";
        let main = format!("main(n) : Int → Result Int IOError ← {body}\n");
        let (_dir, linked) = source(&format!("{HEAD}{words}{main}"));
        let plan = linked.ordered_plan().unwrap().unwrap();
        let built = plan.with_standalone_provider(|_, _| ());
        if operation.is_empty() {
            built.unwrap_or_else(|error| panic!("{body}: {error}"));
            continue;
        }
        let error = built.unwrap_err();
        assert_eq!(error.class, FailureClass::UnsupportedTarget, "{body}");
        assert_eq!(error.operation.as_deref(), Some(operation), "{error}");
        assert!(error.message.contains("a packaged bracket cannot use"));
    }
}

#[test]
fn native_effects_do_not_combine_with_snapshots_or_narrow_profiles() {
    let (_dir, linked) = source(
        "use std.io (printOrFail)\nmain(n) : Int → Int ←\n  _ ← printOrFail(\"before\")\n  n\n",
    );
    let refusal = linked
        .with_snapshot_launcher(|_, _| panic!("effectful snapshot reached emitter"))
        .unwrap_err();
    assert_eq!(refusal.class, FailureClass::UnsupportedTarget);
    assert!(
        refusal.message.contains("ordered host effects"),
        "{refusal:?}"
    );

    for kind in ["Seq Int", "Map Int Int"] {
        let (_dir, linked) = source(&format!(
            "use std.io (printOrFail)\nmain(items) : {kind} → Int ←\n  _ ← printOrFail(\"before\")\n  length(items)\n",
        ));
        let refusal = if kind == "Seq Int" {
            linked.with_native_sequence(|_, _| panic!("effectful sequence reached emitter"))
        } else {
            linked.with_native_tables(|_, _| panic!("effectful table reached emitter"))
        }
        .unwrap_err();
        assert_eq!(refusal.class, FailureClass::UnsupportedTarget);
        assert!(
            refusal.message.contains("ordered host effects"),
            "{refusal:?}"
        );
        let refusal = linked
            .ordered_plan()
            .unwrap()
            .unwrap()
            .with_native_effects(|_, _, _| panic!("the in-process boundary admitted {kind}"))
            .unwrap_err();
        assert_eq!(refusal.class, FailureClass::UnsupportedTarget);
        assert!(
            refusal
                .message
                .contains(&format!("effect boundary does not admit {kind}")),
            "{refusal:?}"
        );
        // The packaged launcher admits general values.
        linked
            .ordered_plan()
            .unwrap()
            .unwrap()
            .with_standalone_provider(|_, _| ())
            .unwrap();
    }
}

#[test]
fn native_effects_keep_captured_lambda_steps_and_failure_provenance() {
    let objects = Objects::new();
    let (_dir, linked) = source(
        r#"
use std.io (printOrFail)
make(n) ← x ↦ quotient(x, n)
main(n) : Int → Int ←
  _ ← printOrFail("before")
  divide ← make(n)
  result ← divide(12)
  _ ← printOrFail("after")
  result
"#,
    );
    compare(
        &objects,
        &linked,
        &[
            (
                "3",
                EffectGrants::default().stdout(),
                Faults::default(),
                &["print:before", "print:after"],
            ),
            (
                "0",
                EffectGrants::default().stdout(),
                Faults::default(),
                &["print:before"],
            ),
        ],
    );
}

#[test]
fn native_effects_capture_owned_text() {
    let objects = Objects::new();
    let (_dir, linked) = source(
        r#"
use std.io (printOrFail)
main(text, n) : String × Int → Unit ←
  emit ← x ↦ printOrFail(text)
  emit(n)
"#,
    );
    compare(
        &objects,
        &linked,
        &[
            (
                r#"["kept",1]"#,
                EffectGrants::default().stdout(),
                Faults::default(),
                &["print:kept"],
            ),
            (
                r#"["",1]"#,
                EffectGrants::default().stdout(),
                Faults::default(),
                &["print:"],
            ),
        ],
    );
}

#[test]
fn native_effects_consume_lazy_file_streams_once() {
    let objects = Objects::new();
    let (_dir, linked) = source(
        r#"
use std.fs (streamFile)
main(path, size, bound) : String × Int × Int → Result (Seq Bytes) IOError ←
  takeUpTo(bound, streamFile(size, path))
"#,
    );
    let grants = || EffectGrants::default().read("data");
    let short = &["data:open", "data:read:4", "data:join", "data:release"];
    let eof = &[
        "data:open",
        "data:read:4",
        "data:read:4",
        "data:join",
        "data:release",
    ];
    compare(
        &objects,
        &linked,
        &[
            (r#"["data",4,1]"#, grants(), Faults::default(), short),
            (r#"["data",4,8]"#, grants(), Faults::default(), eof),
            (r#"["data",4,0]"#, grants(), Faults::default(), &[]),
            (r#"["data",4,-1]"#, grants(), Faults::default(), &[]),
            (r#"["data",0,1]"#, grants(), Faults::default(), &[]),
            (
                r#"["data",4,1]"#,
                EffectGrants::default(),
                Faults::default(),
                &[],
            ),
            (
                r#"["data",4,8]"#,
                grants(),
                Faults {
                    cancel_read: true,
                    release: true,
                    ..Default::default()
                },
                short,
            ),
            (
                r#"["data",4,8]"#,
                grants(),
                Faults {
                    join: true,
                    release: true,
                    ..Default::default()
                },
                eof,
            ),
        ],
    );
}

#[test]
fn native_effects_cancel_without_opening_file() {
    let objects = Objects::new();
    let (_dir, linked) = source(
        r#"
use std.fs (streamFile)
main(path) : String → Unit ← cancelStream(streamFile(4, path))
"#,
    );
    compare(
        &objects,
        &linked,
        &[
            (
                r#"["data"]"#,
                EffectGrants::default().read("data"),
                Faults::default(),
                &[],
            ),
            (
                r#"["missing"]"#,
                EffectGrants::default(),
                Faults::default(),
                &[],
            ),
        ],
    );
}

#[test]
fn native_effects_meter_executed_steps_and_pulls_before_dispatch() {
    let objects = Objects::new();
    let (_dir, linked) = source(
        r#"
use std.fs (streamFile)
use std.io (printOrFail)
main(n) : Int → Result Int IOError ←
  _ ← printOrFail("before")
  k ← if n = 0 then 2 + 3 else quotient(4,n)
  chunks ← takeUpTo(k, streamFile(4, "data"))?
  _ ← printOrFail("after")
  Ok(length(chunks))
"#,
    );
    let plan = linked.ordered_plan().unwrap().unwrap();
    let grants = EffectGrants::default().stdout().read("data");
    plan.with_native_effects(|verified, id, native| {
        objects.run(verified.ssa(), id, |entry, backend| {
            for input in ["0", "2"] {
                let reference = |faults| {
                    observe(&grants, faults, |bindings| {
                        plan.run_entry(input, false, bindings)
                    })
                };
                let complete = reference(Faults::default());
                assert!(complete.0.is_ok(), "{complete:?}");
                let mut interrupted_pull = false;
                for budget in 0..=complete.3 {
                    let faults = Faults {
                        step_budget: Some(budget),
                        ..Default::default()
                    };
                    let expected = reference(faults);
                    let emitted = observe(&grants, faults, |bindings| unsafe {
                        native.run_entry(input, bindings, entry)
                    });
                    assert_eq!(
                        emitted, expected,
                        "{backend}: input {input}, budget {budget}"
                    );
                    if expected.1
                        == [
                            "print:before",
                            "data:open",
                            "data:read:4",
                            "data:join",
                            "data:release",
                        ]
                    {
                        let failure = expected.0.unwrap_err();
                        assert_eq!(failure.class, FailureClass::ResourceLimit);
                        assert!(failure.declaration.is_some());
                        interrupted_pull = true;
                    }
                }
                assert!(
                    interrupted_pull,
                    "{backend}: did not exercise failure between pulls"
                );
            }
        });
    })
    .unwrap();
}

#[path = "../../../../../runtime/native_cpu/effects_v1.rs"]
#[allow(dead_code)]
mod shims;

/// No verifier sees that a host writes the words that a helper declares.
#[test]
fn helpers_and_transports_agree_on_results() {
    use super::Helper;
    unsafe extern "C" fn record(state: *mut c_void, transport: u64, _: *const u64, _: *mut u64) {
        unsafe { state.cast::<u64>().write(transport) };
    }
    // The launcher's own helper needs its word counter.
    unsafe extern "C" fn counts(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
        unsafe { shims::counts(args, out, 0) }
    }
    // `launcher_network.rs` exports these four, with an address of its own.
    unsafe extern "C" fn receive(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
        unsafe { shims::with_address::<5, 8>(shims::wire::HTTP_RECEIVE, args, out, 0) }
    }
    unsafe extern "C" fn respond(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
        unsafe { shims::with_address::<4, 7>(shims::wire::HTTP_RESPOND, args, out, 0) }
    }
    unsafe extern "C" fn resolve(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
        unsafe { shims::with_address::<3, 6>(shims::wire::NET_RESOLVE, args, out, 0) }
    }
    unsafe extern "C" fn get(args: *const u64, out: *mut u64, _: *mut u64) -> u32 {
        unsafe { shims::with_address::<6, 9>(shims::wire::HTTP_GET, args, out, 0) }
    }
    let mut transports = Vec::new();
    for helper in Helper::ALL {
        let shim: Entry = match helper {
            Helper::Text => shims::nc_effect_text_v1,
            Helper::TwoTexts => shims::nc_effect_two_texts_v1,
            Helper::TextWord => shims::nc_effect_text_word_v1,
            Helper::Control => shims::nc_effect_control_v1,
            Helper::TextBytes => shims::nc_effect_text_bytes_v1,
            Helper::Bytes => shims::nc_effect_bytes_v1,
            Helper::Arguments => shims::nc_effect_args_v1,
            Helper::OwnText => shims::nc_effect_own_text_v1,
            Helper::Chunks => shims::nc_effect_chunks_v1,
            Helper::Counts => counts,
            Helper::Decode => shims::nc_effect_decode_v1,
            Helper::ErrorText => shims::nc_effect_error_text_v1,
            Helper::Show => shims::nc_effect_show_v1,
            Helper::Give => shims::nc_task_give_v1,
            Helper::Take => shims::nc_task_take_v1,
            Helper::Rights => shims::nc_task_rights_v1,
            Helper::Outcome => shims::nc_task_outcome_v1,
            Helper::NetRead => shims::nc_net_read_v1,
            Helper::NetWrite => shims::nc_net_write_v1,
            Helper::HttpReceive => receive,
            Helper::HttpRespond => respond,
            Helper::NetResolve => resolve,
            Helper::HttpGet => get,
        };
        let mut transport = u64::MAX;
        let context = shims::wire::Context {
            state: (&raw mut transport).cast(),
            dispatch: record,
        };
        let args = [(&raw const context) as u64, 0, 0, 0, 0, 0, 0, 0];
        unsafe { shim(args.as_ptr(), std::ptr::null_mut(), std::ptr::null_mut()) };
        let (name, signature, _) = helper.spec();
        let value = shims::wire::returns_value(transport);
        assert_eq!(signature.results.len(), 2 + usize::from(value), "{name}");
        transports.push(transport);
    }
    transports.sort_unstable();
    assert!(transports.into_iter().eq(0..Helper::ALL.len() as u64));
}

/// The provider section of `ordered-values-v15`, written out by hand so that a
/// change to both halves fails here.
#[test]
fn provider_payload_layout_is_frozen() {
    use crate::native_ssa::launcher::{provider_wire as wire, wire as outer};
    fn text(bytes: &mut Vec<u8>, text: &str) {
        bytes.extend((text.len() as u32).to_le_bytes());
        bytes.extend(text.as_bytes());
    }
    fn template(bytes: &mut Vec<u8>, name: &str) {
        text(bytes, &format!("{name}: "));
        text(bytes, "");
        text(bytes, "{\"message\":\"");
        text(bytes, "\"}");
    }
    let mut payload = vec![wire::STDOUT | wire::ARGS | wire::CLOCKS]; // Package ceilings.
    payload.extend(1u32.to_le_bytes()); // One package with one key to read
    payload.extend(1u32.to_le_bytes());
    text(&mut payload, "data");
    payload.extend(2u32.to_le_bytes()); // and two to write.
    text(&mut payload, "state");
    text(&mut payload, "log");
    let needed = payload.len();
    // The sites below need files, arguments and every clock, which one provider
    // serves: eight sets, each with the message and JSON of preflight.
    payload.push(wire::FILES | wire::ARGS | wire::CLOCKS);
    for set in 0..8 {
        text(&mut payload, &format!("set {set}"));
        text(&mut payload, "{}");
    }
    payload.push(1);
    template(&mut payload, "entry");
    payload.push(8); // A file stream at failure site zero.
    payload.extend(0u32.to_le_bytes());
    payload.extend(0u32.to_le_bytes()); // No file scope.
    let path = payload.len();
    payload.push(1); // Its name is a Path.
    payload.extend(2u32.to_le_bytes()); // Its handle's last use.
    for phase in ["acquire", "read", "join", "release"] {
        template(&mut payload, phase);
    }
    text(&mut payload, "bad size");
    text(&mut payload, "{}");
    payload.push(12); // Arguments at failure site one.
    payload.extend(1u32.to_le_bytes());
    payload.extend(0u32.to_le_bytes());
    template(&mut payload, "arguments");
    payload.push(24); // The wall clock at failure site zero.
    payload.extend([0; 8]);
    template(&mut payload, "clock");
    text(&mut payload, "out of range");
    text(&mut payload, "{}");
    payload.push(28); // A text read at failure site zero, by a String.
    payload.extend([0; 8]);
    payload.push(0);
    template(&mut payload, "text");
    payload.push(29); // A path made from text at failure site zero.
    payload.extend([0; 8]);
    payload.push(30); // A replacement at failure site zero, by a Path.
    payload.extend([0; 8]);
    payload.push(1);
    template(&mut payload, "replace");
    payload.push(31); // A word count at failure site one.
    payload.extend(1u32.to_le_bytes());
    payload.extend(0u32.to_le_bytes());
    template(&mut payload, "words");
    for check in ["bad limits", "consumed"] {
        text(&mut payload, check);
        text(&mut payload, "{}");
    }
    payload.push(32); // The monotonic clock at failure site zero.
    payload.extend([0; 8]);
    template(&mut payload, "instant");
    for check in ["too late", "backwards"] {
        text(&mut payload, check);
        text(&mut payload, "{}");
    }
    payload.push(33); // A sleep at failure site one.
    payload.extend(1u32.to_le_bytes());
    payload.extend(0u32.to_le_bytes());
    template(&mut payload, "sleep");
    text(&mut payload, "negative");
    text(&mut payload, "{}");
    payload.push(34); // A sleep until an instant at failure site zero.
    payload.extend([0; 8]);
    template(&mut payload, "until");
    for check in ["too late", "backwards"] {
        text(&mut payload, check);
        text(&mut payload, "{}");
    }
    let decoded = wire::Provider::decode(&payload, 11, 2).unwrap();
    let [package] = &decoded.packages[..] else {
        panic!("one package");
    };
    assert_eq!(package.reads, [b"data"]);
    assert_eq!(package.writes, [&b"state"[..], b"log"]);
    let effects = [
        "fs.read",
        "fs.readFile",
        "fs.replace_atomic",
        "cli.args",
        "time.wall",
        "time.monotonic",
        "time.timer",
    ];
    assert_eq!(decoded.effects(), effects);
    // A grant that no site needs changes nothing, and each clock binds all.
    for (grants, row) in [
        (0, 0),
        (wire::STDOUT | wire::STDERR, 0),
        (wire::ARGS, 1),
        (wire::FILES, 2),
        (wire::WALL, 4),
        (wire::MONOTONIC, 4),
        (wire::TIMER | wire::STDOUT, 4),
        (wire::TIMER | wire::FILES, 6),
        (u8::MAX, 7),
    ] {
        let found = decoded.preflight[wire::launch(decoded.needed, grants)].0;
        assert_eq!(found, format!("set {row}"), "{grants}");
    }
    let sites: Vec<_> = decoded.sites.iter().flatten().collect();
    assert_eq!((sites[0].op, sites[0].last_use), (wire::Op::StreamFile, 2));
    assert_eq!((sites[1].op, sites[1].failure), (wire::Op::Args, 1));
    assert_eq!(sites[3].op, wire::Op::TryReadText);
    assert_eq!(sites[4].op, wire::Op::PathFromText);
    assert_eq!(sites[5].op, wire::Op::ReplaceFileAtomic);
    let paths: Vec<_> = sites.iter().map(|site| site.path).collect();
    assert_eq!(paths[..7], [true, false, false, false, false, true, false]);
    assert_eq!(paths[7..], [false; 3]);
    assert_eq!(sites[6].op, wire::Op::CountWords);
    let checks: Vec<_> = sites[6].checks.iter().map(|check| check.0).collect();
    assert_eq!(checks, ["bad limits", "consumed"]);
    let times = [
        wire::Op::MonotonicNow,
        wire::Op::Sleep,
        wire::Op::SleepUntil,
    ];
    assert_eq!([sites[7].op, sites[8].op, sites[9].op], times);
    assert_eq!(sites[8].checks[0].0, "negative");
    assert_eq!(sites[9].checks[1].0, "backwards");
    let wire::EntryError::Io(entry_error) = decoded.entry_error else {
        panic!("missing entry template");
    };
    assert_eq!(
        entry_error.render(wire::IoError::BrokenPipe),
        (
            "entry: BrokenPipe".into(),
            "{\"message\":\"BrokenPipe\"}".into()
        )
    );
    // Truncation, trailing bytes and unknown failure sites are refused.
    assert!(wire::Provider::decode(&payload[..payload.len() - 1], 11, 2).is_none());
    assert!(wire::Provider::decode(&[&payload[..], &[0]].concat(), 11, 2).is_none());
    assert!(wire::Provider::decode(&payload, 11, 1).is_none());
    // A name is a String or a Path.
    let mut other = payload.clone();
    other[path] = 2;
    assert!(wire::Provider::decode(&other, 11, 2).is_none());
    // The table belongs to exactly the sites that follow.
    for grant in [wire::STDOUT, wire::ARGS, wire::TIMER] {
        let mut other = payload.clone();
        other[needed] ^= grant;
        assert!(wire::Provider::decode(&other, 11, 2).is_none());
    }
    // Files have exact keys, not a ceiling here.
    for ceiling in [wire::FILES, 128] {
        let mut other = payload.clone();
        other[0] |= ceiling;
        assert!(wire::Provider::decode(&other, 11, 2).is_none());
    }

    let mut bytes = outer::PROVIDER_MAGIC.to_vec();
    bytes.extend(3u32.to_le_bytes());
    bytes.extend((payload.len() as u32).to_le_bytes());
    bytes.extend(&payload);
    bytes.extend(b"flat");
    assert_eq!(
        outer::split_provider(&bytes),
        Some((3, &payload[..], &b"flat"[..]))
    );
}

/// If tasks can sleep or wait for a socket, the failures of the clock follow for
/// each step that waits.
#[test]
fn the_payload_has_clock_failures_only_for_tasks_that_wait() {
    use crate::native_ssa::launcher::provider_wire as wire;
    fn text(bytes: &mut Vec<u8>, text: &str) {
        bytes.extend((text.len() as u32).to_le_bytes());
        bytes.extend(text.as_bytes());
    }
    let checks = |bytes: &mut Vec<u8>, name: &str, count: usize| {
        for check in 0..count {
            text(bytes, &format!("{name} {check}"));
            text(bytes, "{}");
        }
    };
    // A scope, and a step that sleeps or reads the clock.
    let payload = |tag: u8, own: usize, needed: u8| {
        let mut bytes = vec![wire::CLOCKS];
        bytes.extend(0u32.to_le_bytes());
        bytes.push(needed);
        checks(&mut bytes, "preflight", 2);
        bytes.push(0);
        bytes.push(14);
        bytes.extend([0; 8]);
        checks(&mut bytes, "scope", 2);
        bytes.push(tag);
        bytes.extend([0; 8]);
        text(&mut bytes, "clock: ");
        text(&mut bytes, "");
        text(&mut bytes, "{\"message\":\"");
        text(&mut bytes, "\"}");
        checks(&mut bytes, "own", own);
        bytes
    };
    let clocks = |bytes: &[u8]| {
        let decoded = wire::Provider::decode(bytes, 3, 1)?;
        let sites = decoded.sites.iter().flatten();
        let names = |site: &wire::Site<'_>| site.clock.iter().map(|fault| fault.0.into()).collect();
        Some(sites.map(names).collect::<Vec<Vec<String>>>())
    };
    let none: Vec<String> = Vec::new();

    let mut sleep = payload(33, 1, wire::TIMER);
    assert_eq!(clocks(&sleep), None);
    checks(&mut sleep, "in scope", 2);
    checks(&mut sleep, "in sleep", 2);
    let of = |name: &str| [0, 1].map(|fault| format!("{name} {fault}")).to_vec();
    assert_eq!(clocks(&sleep), Some(vec![of("in scope"), of("in sleep")]));
    // `sleepUntil` has its own, and a reading waits for nothing.
    let mut until = payload(34, 2, wire::TIMER);
    checks(&mut until, "in scope", 2);
    assert_eq!(clocks(&until), Some(vec![of("in scope"), none.clone()]));
    // An operation with a deadline waits, and needs no task that sleeps.
    let mut join = payload(35, 2, wire::TIMER);
    assert_eq!(clocks(&join), None);
    checks(&mut join, "in scope", 2);
    checks(&mut join, "in join", 2);
    assert_eq!(clocks(&join), Some(vec![of("in scope"), of("in join")]));
    // So does an operation on a socket. The limits of the packages come last.
    let mut accept = payload(wire::Op::NetAccept as u8, 0, wire::NETWORK);
    assert_eq!(clocks(&accept), None);
    checks(&mut accept, "in scope", 2);
    checks(&mut accept, "in accept", 2);
    assert_eq!(clocks(&accept), Some(vec![of("in scope"), of("in accept")]));
    let now = payload(32, 2, wire::MONOTONIC);
    assert_eq!(clocks(&now), Some(vec![none.clone(), none]));
}

/// The packaged launcher frees streams in step order, so a module that could
/// make one twice must be refused whatever the lowering admits.
#[test]
fn packaged_streams_cannot_repeat() {
    use super::standalone::repeated_handle;
    use crate::native_ssa::{BlockId, Edge, Op, Terminator};
    let (_dir, linked) = source(
        "use std.fs (streamFile, tryReadBytes)\n\nmain(n) : Int → Result Int IOError ←\n  early ← tryReadBytes(\"data\", n)?\n  late ← takeUpTo(n, streamFile(2, \"data\"))?\n  if n > 2 then Ok(length(early)) else Ok(length(late))\n",
    );
    let ordered = linked.ordered_plan().unwrap().unwrap();
    let steps = &ordered.scalar_plan().steps;
    let is_stream =
        |index: usize| matches!(steps[index].op, ScalarOp::Stream(StreamOp::File { .. }));
    let (module, entry) = ordered
        .lower_effects(false, |verified, entry| ((*verified.ssa()).clone(), entry))
        .unwrap();
    let repeated = |module: &Module| repeated_handle(module, entry, is_stream);
    assert_eq!(repeated(&module), None);

    // A back edge repeats every site after it.
    let mut looped = module.clone();
    let blocks = &mut looped.functions[entry.0].body.as_mut().unwrap().blocks;
    let last = blocks
        .iter_mut()
        .rev()
        .find_map(|block| {
            block
                .exit
                .as_mut()
                .filter(|exit| matches!(exit.term, Terminator::Return(_)))
        })
        .unwrap();
    last.term = Terminator::Jump(Edge::new(BlockId(entry, 0), []));
    assert!(repeated(&looped).is_some_and(is_stream));
    // Straight-line code repeats a site if it is lowered twice.
    let mut copied = module.clone();
    let body = copied.functions[entry.0].body.as_mut().unwrap();
    for block in &mut body.blocks {
        let calls: Vec<_> = block
            .instructions
            .iter()
            .filter(|instruction| matches!(instruction.op, Op::Call(..)))
            .cloned()
            .collect();
        block.instructions.extend(calls);
    }
    assert!(repeated(&copied).is_some_and(is_stream));

    // An outlined call could run more than once.
    let mut outlined = module.clone();
    let mut helper = outlined.functions[entry.0].clone();
    helper.name = "helper".into();
    outlined.functions.push(helper);
    assert!(repeated(&outlined).is_some_and(is_stream));
}

/// How many bodies the native code of a program shares.
fn shared_bodies(text: &str) -> Result<usize, crate::ExecutionFailure> {
    let (_dir, linked) = source(text);
    let ordered = linked.ordered_plan().unwrap().unwrap();
    ordered.lower_effects(false, |verified, _| {
        let module = verified.ssa();
        let names = module.functions.iter().map(|f| &f.name);
        names.filter(|name| name.starts_with("shared body")).count()
    })
}

/// The selection refuses a body that takes or returns a task or a channel end.
/// If it misses one, the verifier refuses the program.
#[test]
fn a_ticket_or_channel_never_enters_a_shared_body() {
    use super::super::shared::MISS_RESOURCES;
    use crate::native_ssa::storage::RESOURCE;
    let terms: Vec<_> = (1..15).map(|n| format!("{n} * (x + {n})")).collect();
    let work = terms.join(" + ");
    let program = |body: &str| {
        format!(
            "use std.task as task\n\nwork(ends, x) ←\n  n ← {work}\n  {body}\n\nrun(k, unit) ←\n  ends ← task.channel(2, 0)\n  a ← work(ends, k + 1)\n  b ← work(ends, k + 2)\n  _ ← task.send(ends.sender, k)\n  task.receive(ends.receiver)\n\nmain(k) : Int → Option Int ← task.scope(run(k))\n"
        )
    };
    // Only numbers cross here.
    let plain = program("n");
    assert_eq!(shared_bodies(&plain).unwrap(), 1);
    for body in [
        "if n > x then ends.sender else ends.sender",
        "n + length([ends.receiver])",
    ] {
        let text = program(body);
        assert_eq!(shared_bodies(&text).unwrap(), 0, "{body}");
        MISS_RESOURCES.set(true);
        let missed = shared_bodies(&text);
        MISS_RESOURCES.set(false);
        let refusal = missed.unwrap_err();
        assert!(refusal.to_string().contains(RESOURCE), "{refusal}");
    }
}

/// Loops that run as one are followed by the separate ones, which find the
/// first failure. A sleep in or between them keeps them apart.
#[test]
fn a_sleep_keeps_two_loops_apart() {
    let loops = |[first, between, second]: [&str; 3]| {
        let text = format!(
            "use std.time (nanoseconds, sleep)\n\nmain(xs, n) : Seq Int × Int → Int ←\n  d ← nanoseconds(n)\n  _ ← sleep(d)\n  ys ← map(x ↦ one(x, d), xs)\n  _ ← {between}\n  fold((t, y) ↦ two(t, y, d), 0, ys)\n\none(x, d) ←\n  _ ← {first}\n  x × 3\n\ntwo(t, y, d) ←\n  _ ← {second}\n  t + y\n"
        );
        let (_dir, linked) = source(&text);
        let ordered = linked.ordered_plan().unwrap().unwrap();
        let count = ordered.lower_effects(false, |verified, _| {
            let module = verified.ssa();
            let functions = module.functions.iter();
            let bodies = functions.filter_map(|function| function.body.as_ref());
            // Jumps back to a block that is already placed.
            let back = |block: (usize, &crate::native_ssa::Block)| {
                let targets = block.1.exit.as_ref().unwrap().term.successors();
                targets
                    .filter(|target| target.1 as usize <= block.0)
                    .count()
            };
            bodies
                .flat_map(|body| body.blocks.iter().enumerate().map(back))
                .sum::<usize>()
        });
        count.unwrap_or_else(|refusal| panic!("{first} {between} {second}: {refusal}"))
    };
    let (quiet, sleep) = ("1", "sleep(d)");
    let apart = loops([quiet, sleep, quiet]);
    assert_eq!(loops([sleep, quiet, quiet]), apart);
    assert_eq!(loops([quiet, quiet, sleep]), apart);
    // Without one they join, and are written twice.
    assert!(loops([quiet; 3]) > apart);
}

/// The order of effects and the turns of tasks stay as they are written, so a
/// body that can do something else than compute is not shared.
#[test]
fn a_body_with_an_effect_or_a_turn_is_not_shared() {
    let terms: Vec<_> = (1..15).map(|n| format!("{n} * (x + {n})")).collect();
    let work = terms.join(" + ");
    let shared = |extra: &str| {
        let text = format!(
            "use std.fs as fs\nuse std.io as io\nuse std.path as path\nuse std.task as task\nuse std.time as time\n\nleaf(k, unit) ← k\n\nwork(x) ←\n  n ← {work}\n  {extra}\n  n + 1\n\nrun(k, unit) ←\n  first ← task.spawn(leaf(k), [])\n  second ← task.spawn(leaf(k), [])\n  a ← work(k + 1)\n  b ← work(k + 2)\n  _ ← task.join(first)\n  _ ← task.join(second)\n  a + b\n\nmain(k) : Int → Int ← task.scope(run(k))\n"
        );
        shared_bodies(&text).unwrap_or_else(|refusal| panic!("{extra}: {refusal}"))
    };
    assert_eq!(shared("_ ← n + 1"), 1);
    // It computes only, and its failures have sites like any other step.
    let ids = "_ ← discard(runeIds(\"0123\", f\"{x}\"))";
    assert_eq!(shared(ids), 1);
    // So does arithmetic on durations.
    let pause = "_ ← time.asNanoseconds(time.addDuration(time.seconds(x), time.milliseconds(n)))";
    assert_eq!(shared(pause), 1);
    for extra in [
        "_ ← io.printOrFail(\"x\")",
        "_ ← time.wallNow()",
        "_ ← time.monotonicNow()",
        "_ ← time.sleep(time.nanoseconds(x))",
        "_ ← time.sleepUntil(time.after(time.monotonicNow(), time.nanoseconds(x)))",
        "_ ← task.yield()",
        "_ ← fs.readText(\"x\")",
        "_ ← fs.replaceFileAtomic(\"x\", encodeUtf8(\"y\"))",
        // Pure, but it needs the invocation.
        "_ ← path.fromText(\"x\")",
        "t ← task.spawn(leaf(1), [])\n  _ ← task.cancel(t)\n  _ ← task.join(t)",
    ] {
        assert_eq!(shared(extra), 0, "{extra}");
    }
}
