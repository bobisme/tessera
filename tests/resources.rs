use std::{cell::RefCell, ffi::OsStr, fs, path::PathBuf, rc::Rc};
use tessera::{
    ExecutionFailure, FailureClass,
    modules::{
        Capability, Duration, EffectBindings, EffectGrants, EffectProvider, Instant, IoError,
        OrderedPlan, Project, ProviderError, ScopedFile, Timestamp, VirtualClock, VirtualProvider,
    },
    simulation::scheduler::SpawnPath,
};

const HEADER: &str = include_str!("fixtures/resources/header.tes");
const NESTED: &str = include_str!("fixtures/resources/nested.tes");
const STREAM: &str = include_str!("fixtures/resources/stream.tes");
const SINGLE: &str = "\
use std.fs as fs
main(path) : String → Result Bytes IOError ←
  fs.withFile(path, ReadOnly, file ↦ fs.readUpTo(2, file))
";

fn fixture(source: &str) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("main.tes");
    fs::write(&entry, source).unwrap();
    (dir, entry)
}

#[test]
fn with_file_lends_one_cursor_to_a_lexical_callback_and_respects_read_grants() {
    let (_dir, entry) = fixture(HEADER);
    let linked = Project::load(entry).unwrap().link().unwrap();
    let plan = linked.ordered_plan().unwrap().unwrap();
    let read = EffectGrants::default().read("header");
    let mut provider = VirtualProvider::default().with_file("header", "abc");
    let mut bindings = EffectBindings::new(&mut provider, &read, &read, &read);
    let raw = r#"["header"]"#;
    assert_eq!(
        plan.run(raw, false, &mut bindings).unwrap().0,
        "⟨result: Ok(([97, 98], [99]))⟩"
    );
    assert_eq!(
        plan.reference(raw, false, &mut bindings).unwrap().0,
        "⟨result: Ok(([97, 98], [99]))⟩"
    );
    let deny = EffectGrants::default();
    let mut bindings = EffectBindings::new(&mut provider, &read, &read, &deny);
    let failure = plan.run_entry(raw, false, &mut bindings).unwrap_err();
    assert_eq!(failure.class, FailureClass::HostOperation);
    assert!(failure.message.contains("Denied"), "{failure}");
}

#[test]
fn file_loans_cannot_move_into_values_or_escape_as_data() {
    for body in [
        "file",
        "Ok(file)",
        "Ok((file, file))",
        "Ok(⟨stream: () ↦ fs.readUpTo(1, file)⟩)",
        "Ok(serializeSorted(file))",
        "Ok(map(_item ↦ file, [1, 2]))",
        "Ok(map(_item ↦ () ↦ fs.readUpTo(1, file), [1, 2]))",
        "Ok(map(_item ↦ serializeSorted(file), [1, 2]))",
        "Ok(iterate(_state ↦ file, 2, 0))",
        "tryFold((_state, _item) ↦ Ok(file), 0, [1, 2])",
        "takeUpTo(1, mapStream(n ↦ fs.readUpTo(n, file), streamFrom([1])))",
        "takeUpTo(1, unfoldStream(step(file), 0))",
        "cancelStream(fs.streamFile(1, file)) → Ok",
    ] {
        let source = format!(
            "use std.fs as fs\nstep(file, i) ← Ok(Some((fs.readUpTo(1, file)?, i + 1)))\n\
main(path) : String → Result Bytes IOError ←
  fs.withFile(path, ReadOnly, file ↦ {body})"
        );
        let (_dir, entry) = fixture(&source);
        let linked = Project::load(entry).unwrap().link().unwrap();
        let error = linked.ordered_plan().err().expect(body);
        assert!(error.contains("scoped file borrow"), "{body}: {error}");
    }
}

#[test]
fn repeated_callbacks_can_borrow_a_live_cursor_without_owning_it() {
    let (_dir, entry) = fixture(
        "\
use std.fs as fs
main(path) : String → Result (Seq (Result Bytes IOError)) IOError ←
  fs.withFile(path, ReadOnly, file ↦ reads(file))

reads(file) ← Ok(map(count ↦ fs.readUpTo(count, file), [1, 1, 1]))
",
    );
    let linked = Project::load(entry).unwrap().link().unwrap();
    let plan = linked.ordered_plan().unwrap().unwrap();
    let grant = EffectGrants::default().read("header");
    let mut provider = VirtualProvider::default().with_file("header", "ab");
    let mut bindings = EffectBindings::new(&mut provider, &grant, &grant, &grant);
    assert_eq!(
        plan.run(r#"["header"]"#, false, &mut bindings).unwrap().0,
        "⟨result: Ok([Ok([97]), Ok([98]), Ok([])])⟩"
    );
}

#[test]
fn parallel_callbacks_reject_file_effects_and_even_unused_cursor_captures() {
    let direct = r#"use std.fs as fs
main(paths) : Seq String → Seq (Result Bytes IOError) ←
  parMap(path ↦ fs.withFile(path, ReadOnly, file ↦ fs.readUpTo(1, file)), paths)
"#;
    for (source, expected) in [
        (
            direct,
            "parMap callback must be pure; it can perform fs.read",
        ),
        (
            r#"use std.fs as fs
main(path) : String → Result (Seq Int) IOError ←
  fs.withFile(path, ReadOnly, file ↦ Ok(parMap(keep(file), [1, 2])))
keep(ignored, item) ← item
"#,
            "parMap callback cannot capture a scoped file borrow",
        ),
        (
            r#"use std.fs as fs
main(path) : String → Result (Seq (Result Bytes IOError)) IOError ←
  fs.withFile(path, ReadOnly, file ↦ Ok(parMap(n ↦ fs.readUpTo(n, file), [1, 2])))
"#,
            "parMap callback cannot capture a scoped file borrow",
        ),
    ] {
        let (_dir, entry) = fixture(source);
        let linked = Project::load(entry).unwrap().link().unwrap();
        let error = linked
            .ordered_plan()
            .err()
            .expect("parallel loan was accepted");
        assert!(error.contains(expected), "{error}");
    }
}

#[test]
fn scoped_file_loans_cannot_be_captured_by_spawn_or_become_channel_messages() {
    for (body, expected) in [
        ("spawnRead", "spawn cannot capture a scoped file borrow"),
        ("sendLoan", "scoped file borrow"),
    ] {
        let source = format!(
            r#"use std.fs as fs
use std.task as task
readLoan(file, unit) ← fs.readUpTo(1, file)
spawnRead(file, unit) ←
  _ ← task.spawn(readLoan(file), ["fs.readFile"])
  Ok([])
sendLoan(file, unit) ←
  fifo ← task.fileChannel(1)
  _ ← task.send(fifo.sender, file)
  Ok([])
borrow(file) ← task.scope({body}(file))
main(path) : String → Result Bytes IOError ← fs.withFile(path, ReadOnly, borrow)
"#
        );
        let (_dir, entry) = fixture(&source);
        let linked = Project::load(entry).unwrap().link().unwrap();
        let error = linked.ordered_plan().err().expect("file loan accepted");
        assert!(error.contains(expected), "{error}");
    }
}

#[test]
fn cancelling_receiver_releases_committed_file_once_and_returns_the_pending_file() {
    let source = r#"use std.task as task
produce(sender, path, unit) ←
  a ← task.openFile(path)?
  _ ← discard(task.send(sender, a))
  b ← task.openFile("inner")?
  sent ← task.send(sender, b)
  match sent
    Ok(_) → Ok(0)
    Err(unsent) →
      bytes ← task.readFile(unsent, 1)?
      Ok(length(bytes))
consume(receiver, unit) ←
  _ ← task.receive(receiver)
  ()
run(path, unit) ←
  fifo ← task.fileChannel(1)
  producer ← task.spawn(produce(fifo.sender, path), ["fs.readFile"])
  consumer ← task.spawn(consume(fifo.receiver), [])
  _ ← task.yield()
  _ ← task.cancel(consumer)
  task.join(producer)
main(path) : String → Option (Result Int IOError) ← task.scope(run(path))
"#;
    let (outcome, events, _) = run_script(source, Script::default());
    assert_eq!(outcome.unwrap(), "⟨result: Some(Ok(1))⟩");
    assert_eq!(
        events,
        [
            "outer:open",
            "inner:open",
            "outer:join",
            "outer:release",
            "inner:read",
            "inner:complete",
            "inner:join",
            "inner:release"
        ]
    );
}

#[test]
fn a_file_moved_through_the_queue_cannot_be_read_through_the_old_alias() {
    let source = r#"use std.task as task
run(path, unit) ←
  fifo ← task.fileChannel(1)
  file ← task.openFile(path)?
  _ ← discard(task.send(fifo.sender, file))
  _ ← task.receive(fifo.receiver)
  task.readFile(file, 1)
main(path) : String → Result Bytes IOError ← task.scope(run(path))
"#;
    let (_dir, entry) = fixture(source);
    let linked = Project::load(entry).unwrap().link().unwrap();
    let error = linked.ordered_plan().err().expect("accepted a moved file");
    assert!(error.contains("already moved"), "{error}");
}

#[test]
fn affine_files_move_through_generic_variants_records_and_ordered_maps() {
    let source = include_str!("fixtures/resources/affine-transfer.tes");
    let (outcome, events, _) = run_script(source, Script::default());
    assert_eq!(outcome.unwrap(), "⟨result: Ok([7])⟩");
    assert_eq!(
        events,
        [
            "outer:open",
            "inner:open",
            "outer:read",
            "inner:join",
            "inner:release",
            "outer:complete",
            "outer:join",
            "outer:release",
        ]
    );

    let (outcome, events, _) = run_script(
        source,
        Script {
            fail_open: Some("inner"),
            ..Script::default()
        },
    );
    assert_eq!(outcome.unwrap_err().operation.as_deref(), Some("openFile"));
    assert_eq!(
        events,
        ["outer:open", "inner:open", "outer:join", "outer:release"]
    );
}

#[test]
fn cancelling_a_child_with_affine_items_joins_and_releases_each_acquisition_once() {
    let source = include_str!("fixtures/resources/affine-cancel.tes");
    let (outcome, events, _) = run_script(source, Script::default());
    assert_eq!(
        outcome.unwrap(),
        "⟨result: ⟨value: None ∥ timedOut: true ∥ tied: false⟩⟩"
    );
    assert_eq!(
        events,
        [
            "outer:open",
            "inner:open",
            "outer:read",
            "inner:read",
            "inner:complete",
            "inner:join",
            "inner:release",
            "outer:complete",
            "outer:join",
            "outer:release",
        ]
    );
}

#[test]
fn early_exit_from_ordered_fold_releases_the_unvisited_affine_items() {
    let source = include_str!("fixtures/resources/affine-early-exit.tes");
    let (outcome, events, _) = run_script(
        source,
        Script {
            fail_read: Some("outer"),
            ..Script::default()
        },
    );
    assert_eq!(outcome.unwrap_err().operation.as_deref(), Some("readFile"));
    assert_eq!(
        events,
        [
            "outer:open",
            "inner:open",
            "outer:read",
            "inner:join",
            "inner:release",
            "outer:join",
            "outer:release",
        ]
    );
}

#[test]
fn affine_moves_reject_duplicates_and_callback_escapes_at_check_time() {
    for (source, expected) in [
        (
            r#"use std.net (connect, close)
main(endpoint) : String → Result Unit IOError ←
  socket ← connect(endpoint)?
  _ ← fold((state, row) ↦ close(socket), Ok(()), [1])?
  close(socket)"#,
            "cannot move an affine capture in a repeated callback",
        ),
        (
            r#"use std.task as task
type Parcel ← Parcel(OwnedFile)
type Missing ← Absent | Gone
type Errors ← ErrorSet (Parcel, Missing)
wrap(file) : OwnedFile → Result Unit Errors ← Err(Parcel(file))
run(path, unit) ← Ok(wrap(task.openFile(path)?))
main(path) : String → Unit ← discard(task.scope(run(path)))"#,
            "cannot return an affine value outside its task scope",
        ),
        // `Tree` is reached through `Leaf` first, where the cycle hides its file.
        (
            r#"use std.task as task
type Leaf ← Branch(Seq Tree) | Held(OwnedFile)
type Tree ← Wrap(Leaf) | Gone
run(path, unit) ←
  tree ← Wrap(Held(task.openFile(path)?))
  Ok(length([tree, tree]))
main(path) : String → Result Int IOError ← task.scope(run(path))"#,
            "already moved",
        ),
        // One type holds a file or not, depending on its argument.
        (
            r#"use std.task as task
pub opaque type Box[a] ← Box(Type a)
run(path, unit) ←
  number ← Box(1)
  file ← Box(task.openFile(path)?)
  Ok(length([number, number]) + length([file, file]))
main(path) : String → Result Int IOError ← task.scope(run(path))"#,
            "already moved",
        ),
        (
            include_str!("fixtures/resources/affine-duplicate.tes"),
            "already moved",
        ),
        (
            "use std.task as task\n\
             run(path, unit) ←\n  file ← task.openFile(path)?\n  \
             _ ← if path = \"outer\" then length([file]) else 0\n  \
             task.readFile(file, 1)\n\
             main(path) : String → Result Bytes IOError ← task.scope(run(path))",
            "already moved",
        ),
        (
            include_str!("fixtures/resources/affine-capture.tes"),
            "cannot move an affine capture",
        ),
        (
            include_str!("fixtures/resources/affine-parallel.tes"),
            "parMap cannot send or capture an affine value",
        ),
        (
            "use std.task as task\n\
             type Parcel ← Parcel(OwnedFile)\n\
             child(parcel, unit) ←\n  match parcel\n    Parcel(f) → discard(task.readFile(f, 1))\n\
             run(path, unit) ←\n  file ← task.openFile(path)?\n  \
             item ← Parcel(file)\n  \
             _ ← task.spawn(child(item), [])\n  \
             Ok(())\n\
             main(path) : String → Result Unit IOError ← task.scope(run(path))",
            "spawn cannot capture an affine value",
        ),
        (
            "use std.task as task\n\
             type Parcel ← Parcel(OwnedFile)\n\
             run(path, unit) ← Ok(Parcel(task.openFile(path)?))\n\
             main(path) : String → Unit ← discard(task.scope(run(path)))",
            "cannot return an affine value outside its task scope",
        ),
        (
            "use std.task as task\n\
             run(path, unit) ←\n  file ← task.openFile(path)?\n  \
             items ← [file]\n  \
             _ ← task.readFile(items[0], 1)?\n  \
             task.readFile(items[0], 1)\n\
             main(path) : String → Result Bytes IOError ← task.scope(run(path))",
            "already moved",
        ),
    ] {
        let (_dir, entry) = fixture(source);
        let linked = Project::load(entry).unwrap().link().unwrap();
        let error = linked.ordered_plan().err().expect(source);
        assert!(error.contains(expected), "{error}");
    }
}

#[test]
fn segmented_callbacks_cannot_copy_affine_seeds_even_under_zero_fuel() {
    for (transform, consume) in [
        ("reduce", "length(repeated)"),
        ("scanAfter", "ragged.count(repeated)"),
    ] {
        let source = format!(
            r#"use std.task as task
use std.segmented as ragged
run(path, histories, unit) ←
  file ← task.openFile(path)?
  segments ← ragged.fromNested(histories)
  Ok(loopFuel(n ↦ step(file, segments), 0, 0))
step(file, segments) ←
  repeated ← ragged.{transform}(keep, file, segments)
  Stop({consume})
keep(file, item) ← file
main(path, histories) : String × Seq (Seq Int) → Result (Result Int Int) IOError ←
  task.scope(run(path, histories))
"#
        );
        let (_dir, entry) = fixture(&source);
        let linked = Project::load(entry).unwrap().link().unwrap();
        let error = linked.ordered_plan().err().expect(&source);
        assert!(
            error.contains("cannot retain a history of affine states"),
            "{transform}: {error}"
        );
    }
}

#[test]
fn task_cleanup_preserves_a_propagated_file_error_and_its_release_failure() {
    let source = r#"use std.task as task
run(path, unit) ←
  file ← task.openFile(path)?
  bytes ← task.readFile(file, 1)?
  Ok(bytes)
main(path) : String → Result Bytes IOError ← task.scope(run(path))
"#;
    let script = Script {
        fail_read: Some("outer"),
        fail_release: true,
        ..Script::default()
    };
    let (outcome, events, _) = run_script(source, script);
    let failure = outcome.unwrap_err();
    assert_eq!(failure.operation.as_deref(), Some("readFile"));
    assert_eq!(failure.cleanup().len(), 1);
    assert_eq!(
        failure.cleanup()[0].operation.as_deref(),
        Some("task.file.release")
    );
    assert_eq!(
        events,
        ["outer:open", "outer:read", "outer:join", "outer:release"]
    );
}

#[test]
fn deadline_cancellation_joins_outstanding_io_before_releasing_the_losers_file() {
    let source = r#"use std.task as task
use std.time as clock
worker(path, unit) ←
  file ← task.openFile(path)?
  bytes ← task.readFile(file, 1)?
  _ ← clock.sleep(clock.nanoseconds(5))
  _ ← task.yield()
  Ok(bytes)
run(path, unit) ←
  start ← clock.monotonicNow()
  ticket ← task.spawn(worker(path), ["fs.readFile", "time.timer"])
  task.joinUntil(ticket, clock.after(start, clock.nanoseconds(5)))
main(path) : String → ⟨value: Option (Result Bytes IOError) ∥ timedOut: Bool ∥ tied: Bool⟩ ← task.scope(run(path))
"#;
    let (outcome, events, _) = run_script(source, Script::default());
    assert_eq!(
        outcome.unwrap(),
        "⟨result: ⟨value: None ∥ timedOut: true ∥ tied: false⟩⟩"
    );
    assert_eq!(
        events,
        [
            "outer:open",
            "outer:read",
            "outer:complete",
            "outer:join",
            "outer:release"
        ]
    );
}

#[test]
fn scoped_reads_do_not_fall_back_to_a_text_only_provider() {
    struct TextOnly;
    impl EffectProvider for TextOnly {
        fn supports(&self, capability: Capability) -> bool {
            capability == Capability::ReadText
        }

        fn read_text(&mut self, _path: &str) -> Result<String, ProviderError> {
            panic!("text fallback dispatched")
        }
    }

    let (_dir, entry) = fixture(SINGLE);
    let linked = Project::load(entry).unwrap().link().unwrap();
    let plan = linked.ordered_plan().unwrap().unwrap();
    let grant = EffectGrants::default().read("outer");
    let mut provider = TextOnly;
    let mut bindings = EffectBindings::new(&mut provider, &grant, &grant, &grant);
    let failure = plan
        .run("invalid launcher input", false, &mut bindings)
        .unwrap_err();
    assert_eq!(failure.class, FailureClass::MissingProvider);
    assert_eq!(failure.operation.as_deref(), Some("fs.readFile"));
}

#[cfg(unix)]
#[test]
fn scoped_files_preserve_native_paths_and_exact_grants() {
    use std::{ffi::OsString, os::unix::ffi::OsStringExt};
    let (_dir, entry) = fixture(
        r#"use std.cli (args)
use std.fs as fs
use std.path (fromNative)
main() : () → Result Bytes IOError ←
  argv ← args()?
  fs.withFile(fromNative(argv[0]), ReadOnly, file ↦ fs.readUpTo(2, file))
"#,
    );
    let linked = Project::load(entry).unwrap().link().unwrap();
    let plan = linked.ordered_plan().unwrap().unwrap();
    let native = OsString::from_vec(b"f\xff".to_vec());
    let allowed = EffectGrants::default().args().read_native(&native);
    let displayed = EffectGrants::default().args().read("f�");
    let mut provider = VirtualProvider::default()
        .with_args(vec![native.clone()])
        .with_native_file(native.clone(), "ab")
        .with_file("f�", "xy");
    for (delegated, expected) in [
        (&allowed, "⟨result: Ok([97, 98])⟩"),
        (&displayed, "⟨result: Err(Denied)⟩"),
    ] {
        let mut bindings = EffectBindings::new(&mut provider, &allowed, &allowed, delegated);
        assert_eq!(plan.run("", false, &mut bindings).unwrap().0, expected);
    }
}

#[derive(Default)]
struct Script {
    fail_open: Option<&'static str>,
    fail_read: Option<&'static str>,
    fail_join: bool,
    fail_release: bool,
    fail_print: Option<&'static str>,
    cancel_after_read: Option<&'static str>,
    /// Pick the next task with this seed instead of in turn.
    schedule: Option<u64>,
}

#[derive(Default)]
struct State {
    events: Vec<String>,
    cancelled: bool,
    script: Script,
}

struct ScriptedProvider(Rc<RefCell<State>>, VirtualClock);

impl ScriptedProvider {
    fn new(state: Rc<RefCell<State>>) -> Self {
        Self(state, VirtualClock::new(Timestamp::from_unix_nanos(0)))
    }
}

impl EffectProvider for ScriptedProvider {
    fn supports(&self, capability: Capability) -> bool {
        matches!(
            capability,
            Capability::ReadFile
                | Capability::Stdout
                | Capability::MonotonicClock
                | Capability::Timer
        )
    }

    fn schedules_tasks(&self) -> bool {
        self.0.borrow().script.schedule.is_some()
    }

    fn choose_task(&mut self, runnable: Vec<SpawnPath>) -> Result<usize, ExecutionFailure> {
        let mut state = self.0.borrow_mut();
        let seed = state.script.schedule.as_mut().unwrap();
        *seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        Ok((*seed >> 33) as usize % runnable.len())
    }

    fn monotonic_now(&mut self) -> Result<Instant, ProviderError> {
        Ok(self.1.monotonic_now())
    }

    fn sleep(&mut self, delay: Duration) -> Result<(), ProviderError> {
        Ok(self.1.sleep(delay)?)
    }

    fn sleep_until(&mut self, deadline: &Instant) -> Result<(), ProviderError> {
        Ok(self.1.sleep_until(deadline)?)
    }

    fn before_step(&mut self) -> Result<(), ExecutionFailure> {
        if self.0.borrow().cancelled {
            Err(ExecutionFailure::new(
                FailureClass::HostAbort,
                "cancel",
                "cooperative cancellation",
            ))
        } else {
            Ok(())
        }
    }

    fn open_read(&mut self, path: &OsStr) -> Result<Box<dyn ScopedFile>, ProviderError> {
        let path = path.to_str().expect("script uses only text paths");
        let mut state = self.0.borrow_mut();
        state.events.push(format!("{path}:open"));
        if state.script.fail_open == Some(path) {
            return Err(IoError::NotFound.into());
        }
        Ok(Box::new(ScriptedFile {
            state: self.0.clone(),
            path: path.into(),
            pending: None,
        }))
    }

    fn print(&mut self, text: &str) -> Result<(), ProviderError> {
        let mut state = self.0.borrow_mut();
        if state.script.fail_print == Some(text) {
            Err(IoError::Denied.into())
        } else {
            state.events.push(format!("printed:{text}"));
            Ok(())
        }
    }
}

struct ScriptedFile {
    state: Rc<RefCell<State>>,
    path: String,
    pending: Option<Box<dyn FnOnce()>>,
}

impl ScopedFile for ScriptedFile {
    fn read_up_to(&mut self, limit: u64) -> Result<Vec<u8>, ProviderError> {
        let mut state = self.state.borrow_mut();
        state.events.push(format!("{}:read", self.path));
        if state.script.fail_read == Some(&self.path) {
            return Err(IoError::Unavailable.into());
        }
        let buffer = Rc::new(if limit == 0 { vec![] } else { vec![7] });
        let source = buffer.clone();
        // A delayed completion retains its own backing owner after the
        // initiating read returns. Running it records the quiescence point.
        let provider_state = self.state.clone();
        let path = self.path.clone();
        self.pending = Some(Box::new(move || {
            assert_eq!(Rc::strong_count(&source), 1);
            provider_state
                .borrow_mut()
                .events
                .push(format!("{path}:complete"));
        }));
        state.cancelled = state.script.cancel_after_read == Some(&self.path);
        Ok(buffer.as_ref().clone())
    }

    fn join_pending(&mut self) -> Result<(), ProviderError> {
        if let Some(complete) = self.pending.take() {
            complete();
        }
        let mut state = self.state.borrow_mut();
        state.events.push(format!("{}:join", self.path));
        if state.script.fail_join {
            Err(IoError::Unavailable.into())
        } else {
            Ok(())
        }
    }

    fn release(self: Box<Self>) -> Result<(), ProviderError> {
        assert!(self.pending.is_none(), "release before pending work joined");
        let mut state = self.state.borrow_mut();
        state.events.push(format!("{}:release", self.path));
        if state.script.fail_release {
            Err(IoError::Denied.into())
        } else {
            Ok(())
        }
    }
}

fn run_script(
    source: &str,
    script: Script,
) -> (Result<String, ExecutionFailure>, Vec<String>, PathBuf) {
    let (_dir, entry) = fixture(source);
    let linked = Project::load(&entry).unwrap().link().unwrap();
    let plan = linked.ordered_plan().unwrap().unwrap();
    let (outcome, events) = run_plan(&plan, script);
    (outcome, events, entry)
}

fn run_plan(
    plan: &OrderedPlan<'_>,
    script: Script,
) -> (Result<String, ExecutionFailure>, Vec<String>) {
    let grants = EffectGrants::default()
        .read("outer")
        .read("inner")
        .stdout()
        .monotonic_clock()
        .timer();
    let state = Rc::new(RefCell::new(State {
        script,
        ..State::default()
    }));
    let mut provider = ScriptedProvider::new(state.clone());
    let mut bindings = EffectBindings::new(&mut provider, &grants, &grants, &grants);
    let outcome = plan
        .run_entry(r#"["outer"]"#, false, &mut bindings)
        .map(|(output, _)| output);
    let events = std::mem::take(&mut state.borrow_mut().events);
    (outcome, events)
}

/// Tasks that are inside one `withFile` expression at the same time.
const SHARED: &str = r#"use std.task as task
use std.fs as fs
use std.io (print)
body(f) ←
  first ← fs.readUpTo(1, f)?
  _ ← task.yield()
  rest ← fs.readUpTo(9, f)?
  Ok((first, rest))
hold(name) ← fs.withFile(name, ReadOnly, f ↦ body(f))
kid(name, unit) ← hold(name)
"#;

#[test]
fn tasks_inside_the_same_with_file_read_their_own_file() {
    let grants = EffectGrants::default().read("outer").read("inner");
    for main in [
        r#"run(names, unit) ←
  tickets ← map(name ↦ task.spawn(kid(name), ["fs.readFile"]), names)
  map(ticket ↦ f"{task.join(ticket)}", tickets)
main(names) : Seq String → Seq String ← task.scope(run(names))
"#,
        r#"main(names) : Seq String → Seq String ←
  task.mapConcurrent(2, name ↦ f"{Some(hold(name))}", names, ["fs.readFile"])
"#,
    ] {
        let (_dir, entry) = fixture(&format!("{SHARED}{main}"));
        let linked = Project::load(entry).unwrap().link().unwrap();
        let plan = linked.ordered_plan().unwrap().unwrap();
        for reference in [false, true] {
            let mut provider = VirtualProvider::default()
                .with_file("outer", "abc")
                .with_file("inner", "xy");
            let mut bindings = EffectBindings::new(&mut provider, &grants, &grants, &grants);
            let raw = r#"[["outer","inner"]]"#;
            let (value, _) = if reference {
                plan.reference(raw, false, &mut bindings)
            } else {
                plan.run(raw, false, &mut bindings)
            }
            .unwrap();
            assert_eq!(
                value,
                r#"⟨result: ["Some(Ok(([97], [98, 99])))", "Some(Ok(([120], [121])))"]⟩"#
            );
        }
    }
}

/// How often each step of a file's life happened, and that it ended last.
fn assert_closed_once(events: &[String], context: &str) {
    for path in ["outer", "inner"] {
        let own: Vec<_> = events
            .iter()
            .filter_map(|event| event.strip_prefix(path)?.strip_prefix(':'))
            .collect();
        let count = |name| own.iter().filter(|event| **event == name).count();
        for name in ["join", "release"] {
            assert_eq!(count(name), count("open"), "{context}: {events:?}");
        }
        assert!(count("open") <= 1, "{context}: {events:?}");
        assert!(
            own.is_empty() || own.ends_with(&["join", "release"]),
            "{context}: {events:?}"
        );
    }
}

#[test]
fn files_in_the_same_with_file_close_once_when_tasks_succeed_fail_or_are_cancelled() {
    // `n = 0` fails after the first yield: in the task that holds "outer", or
    // in a third task while both others hold their file.
    let source = |fails: &str| {
        format!(
            r#"{SHARED}risky(name, n, unit) ←
  fs.withFile(name, ReadOnly, f ↦ step(name, n, f))
step(name, n, f) ←
  bytes ← fs.readUpTo(1, f)?
  _ ← task.yield()
  k ← if name = "outer" then quotient(1, n) else 1
  _ ← discard(print(f"{{name}} went on"))
  Ok(length(bytes) + k)
third(n, unit) ←
  _ ← task.yield()
  quotient(1, n)
run(path, n, unit) ←
  rights ← ["fs.readFile", "io.stdout"]
  tickets ← map(name ↦ task.spawn(risky(name, {fails}), rights), [path, "inner"])
  other ← task.spawn(third(n), [])
  results ← map(ticket ↦ f"{{task.join(ticket)}}", tickets)
  (results, task.join(other))
main(path) : String → (Seq String, Option Int) ← task.scope(run(path, length(path) - MINUS))
"#
        )
    };
    let cases = [
        ("success", source("n").replace("MINUS", "4")),
        ("own failure", source("n").replace("MINUS", "5")),
        ("another task fails", source("1").replace("MINUS", "5")),
    ];
    for (name, source) in &cases {
        let (_dir, entry) = fixture(source);
        let linked = Project::load(entry).unwrap().link().unwrap();
        let plan = linked.ordered_plan().unwrap().unwrap();
        for fail_release in [false, true] {
            for schedule in std::iter::once(None).chain((0..40).map(Some)) {
                let context = format!("{name}, release fails {fail_release}, seed {schedule:?}");
                let script = Script {
                    fail_release,
                    schedule,
                    ..Script::default()
                };
                let (outcome, events) = run_plan(&plan, script);
                assert_closed_once(&events, &context);
                if *name == "success" {
                    let closed = if fail_release { "Err(Denied)" } else { "Ok(2)" };
                    assert_eq!(
                        outcome.unwrap(),
                        format!(r#"⟨result: (["Some({closed})", "Some({closed})"], Some(1))⟩"#),
                        "{context}"
                    );
                    continue;
                }
                let failure = outcome.unwrap_err();
                assert_eq!(failure.class, FailureClass::Arithmetic, "{context}");
                if schedule.is_none() {
                    // In turn: both files are open when the failure comes.
                    assert_eq!(
                        events[..4],
                        ["outer:open", "outer:read", "inner:open", "inner:read"],
                        "{context}"
                    );
                    let printed = events.iter().any(|event| event.starts_with("printed:"));
                    assert!(!printed, "{context}: {events:?}");
                    // A cancelled task still reports that its file failed to close.
                    let text = failure.to_string();
                    assert_eq!(text.contains("release"), fail_release, "{context}: {text}");
                }
            }
        }
    }
}

#[test]
fn an_error_is_located_by_the_files_around_it_not_by_another_tasks_file() {
    let bare = "entry returned Err(Denied)";
    let located = "tryPrint: Denied";
    for (body, expected) in [
        ("run(path, unit) ← joined(task.spawn(bad, rights()))", bare),
        (
            "run(path, unit) ←\n  _ ← task.spawn(kid(path), rights())\n  joined(task.spawn(bad, rights()))",
            bare,
        ),
        // The task was started before the file was opened.
        (
            "run(path, unit) ←\n  ticket ← task.spawn(bad, rights())\n  fs.withFile(path, ReadOnly, f ↦ joined(ticket))",
            bare,
        ),
        // The file encloses the scope of the task, at any depth.
        (
            "deep(unit) ← task.scope(unit ↦ joined(task.spawn(bad, rights())))\ninner(unit) ← joined(task.spawn(deep, rights()))\nrun(path, unit) ← fs.withFile(path, ReadOnly, f ↦ task.scope(inner))",
            located,
        ),
        (
            "run(path, unit) ← fs.withFile(path, ReadOnly, f ↦ task.both(bad, unit ↦ 1, rights()).0)",
            located,
        ),
    ] {
        let source = format!(
            r#"{}rights() ← ["fs.readFile", "io.stdout"]
bad(unit) ←
  _ ← task.yield()
  tryPrint("x")
joined(ticket) ← getOr(task.join(ticket), Ok(()))
{body}
main(path) : String → Result Unit IOError ← task.scope(run(path))
"#,
            SHARED.replace("use std.io (print)", "use std.io (tryPrint)")
        );
        let script = Script {
            fail_print: Some("x"),
            ..Script::default()
        };
        let (outcome, events, _) = run_script(&source, script);
        assert_closed_once(&events, body);
        assert_eq!(outcome.unwrap_err().to_string(), expected, "{body}");
    }
}

#[test]
fn owned_file_streams_acquire_only_on_pull_and_release_after_a_partial_read() {
    let (_dir, entry) = fixture(STREAM);
    let project = Project::load(&entry).unwrap();
    let summary = |definition: &str| {
        project
            .effects(&tessera::modules::Target {
                module: entry.clone(),
                definition: Some(definition.into()),
            })
            .unwrap()
    };
    assert!(summary("chunks").inferred.is_empty());
    assert!(summary("chunks").latent_stream_effects.contains("fs.read"));
    assert!(summary("readPrefix").inferred.contains("fs.read"));
    assert!(summary("abandon").inferred.is_empty());

    for (name, raw, output, events) in [
        ("abandon", r#"["outer"]"#, "⟨result: ()⟩", &[][..]),
        ("readPrefix", r#"[0,"outer"]"#, "⟨result: Ok([])⟩", &[][..]),
        (
            "readPrefix",
            r#"[1,"outer"]"#,
            "⟨result: Ok([[7]])⟩",
            &[
                "outer:open",
                "outer:read",
                "outer:complete",
                "outer:join",
                "outer:release",
            ][..],
        ),
    ] {
        let linked = project.link_entry(Some(name), false).unwrap();
        let plan = linked.ordered_plan().unwrap().unwrap();
        let grants = EffectGrants::default().read("outer");
        for reference in [false, true] {
            let state = Rc::new(RefCell::new(State::default()));
            let mut provider = ScriptedProvider::new(state.clone());
            let mut bindings = EffectBindings::new(&mut provider, &grants, &grants, &grants);
            let (value, _) = if reference {
                plan.reference(raw, false, &mut bindings)
            } else {
                plan.run(raw, false, &mut bindings)
            }
            .unwrap();
            assert_eq!(value, output);
            assert_eq!(state.borrow().events, events);
        }
    }

    let linked = project.link_entry(Some("readPrefix"), false).unwrap();
    let plan = linked.ordered_plan().unwrap().unwrap();
    let grants = EffectGrants::default().read("outer");
    let mut provider = VirtualProvider::default().with_file("outer", "ab");
    let mut bindings = EffectBindings::new(&mut provider, &grants, &grants, &grants);
    assert_eq!(
        plan.run(r#"[5,"outer"]"#, false, &mut bindings).unwrap().0,
        "⟨result: Ok([[97], [98]])⟩"
    );
}

#[test]
fn owned_file_stream_cleanup_on_cancellation_and_mapper_failure_preserves_primary() {
    for (callback, cancelled, operation) in [
        ("bytes ↦ Ok(bytes)", true, "cancel"),
        ("fail", false, "quotient"),
    ] {
        let source = format!(
            "use std.fs as fs\nuse std.io (printOrFail)\n\
             fail(_bytes) ←\n  _ ← printOrFail(\"mapping\")\n  Ok(quotient(1, 0))\n\
             main(path) : String → Result (Seq {}) IOError ←\n  \
             path → fs.streamFile(1) → mapStream({callback}) → takeUpTo(2)",
            if cancelled { "Bytes" } else { "Int" },
        );
        let (result, events, _) = run_script(
            &source,
            Script {
                cancel_after_read: cancelled.then_some("outer"),
                fail_join: true,
                fail_release: true,
                ..Script::default()
            },
        );
        let error = result.unwrap_err();
        assert_eq!(error.operation.as_deref(), Some(operation));
        assert_eq!(
            error
                .cleanup()
                .iter()
                .map(|error| error.operation.as_deref().unwrap())
                .collect::<Vec<_>>(),
            ["streamFile.join", "streamFile.release"],
        );
        let mut expected = vec!["outer:open", "outer:read"];
        if !cancelled {
            expected.push("printed:mapping");
        }
        expected.extend(["outer:complete", "outer:join", "outer:release"]);
        assert_eq!(events, expected);
    }
}

#[test]
fn streaming_word_count_stops_at_the_byte_quota_and_releases_once() {
    let source = "\
use std.fs (streamFile)
use std.text (countUtf8Words, WordLimitError)
main(path) : String → Result (Result (Map String Int) WordLimitError) IOError ←
  path → streamFile(1) → countUtf8Words((1, 64, 128))
";
    let (result, events, _) = run_script(source, Script::default());
    let error = result.unwrap_err();
    assert_eq!(error.operation.as_deref(), Some("unicodeWordFrequencies"));
    assert!(error.message.contains("LimitExceeded"), "{error:?}");
    assert_eq!(
        events,
        [
            "outer:open",
            "outer:read",
            "outer:read",
            "outer:complete",
            "outer:join",
            "outer:release",
        ]
    );
}

#[test]
fn owned_file_stream_preserves_the_modeled_read_failure_and_cleanup() {
    let source = "\
use std.fs as fs
main(path) : String → Result (Seq Bytes) IOError ←
  path → fs.streamFile(1) → takeUpTo(1)
";
    let (result, events, _) = run_script(
        source,
        Script {
            fail_read: Some("outer"),
            fail_release: true,
            ..Script::default()
        },
    );
    let error = result.unwrap_err();
    assert_eq!(error.operation.as_deref(), Some("streamFile.read"));
    assert_eq!(
        error.cleanup()[0].operation.as_deref(),
        Some("streamFile.release")
    );
    assert_eq!(
        events,
        ["outer:open", "outer:read", "outer:join", "outer:release"]
    );
}

#[test]
fn scope_joins_before_releasing_on_normal_return_and_reports_a_primary_release_error() {
    for fail_release in [false, true] {
        let script = Script {
            fail_release,
            ..Script::default()
        };
        let (outcome, events, entry) = run_script(SINGLE, script);
        assert_eq!(
            events,
            [
                "outer:open",
                "outer:read",
                "outer:complete",
                "outer:join",
                "outer:release"
            ]
        );
        if fail_release {
            let failure = outcome.unwrap_err();
            assert_eq!(failure.class, FailureClass::HostOperation);
            assert_eq!(failure.operation.as_deref(), Some("withFile.release"));
            assert!(failure.cleanup().is_empty());
            assert_eq!(failure.declaration.unwrap().file, Some(entry));
        } else {
            assert_eq!(outcome.unwrap(), "⟨result: Ok([7])⟩");
        }
    }
}

#[test]
fn outer_ensures_checks_the_result_after_cleanup_and_print_failures_unwind() {
    let source = r#"use std.fs as fs
use std.io (printOrFail)

main(path) : String → Result Bytes IOError
  spec
    ensures isOk(result)
  ←
    _ ← printOrFail("before")
    bytes ← fs.withFile(path, ReadOnly, file ↦ readAndPrint(file))?
    _ ← printOrFail("after")
    Ok(bytes)

readAndPrint(file) ←
  data ← fs.readUpTo(2, file)?
  _ ← printOrFail("inside")
  Ok(data)
"#;
    let (outcome, events, _) = run_script(source, Script::default());
    assert_eq!(outcome.unwrap(), "⟨result: Ok([7])⟩");
    assert_eq!(
        events,
        [
            "printed:before",
            "outer:open",
            "outer:read",
            "printed:inside",
            "outer:complete",
            "outer:join",
            "outer:release",
            "printed:after",
        ],
    );

    let (outcome, events, _) = run_script(
        source,
        Script {
            fail_release: true,
            ..Script::default()
        },
    );
    let failure = outcome.unwrap_err();
    assert_eq!(failure.class, FailureClass::Postcondition);
    assert_eq!(failure.operation.as_deref(), Some("ensures"));
    assert_eq!(failure.declaration.unwrap().line, 6);
    assert_eq!(
        events,
        [
            "printed:before",
            "outer:open",
            "outer:read",
            "printed:inside",
            "outer:complete",
            "outer:join",
            "outer:release",
        ],
    );

    let accepts_err = source.replace("ensures isOk(result)", "ensures not(isOk(result))");
    let (outcome, _, _) = run_script(
        &accepts_err,
        Script {
            fail_join: true,
            fail_release: true,
            ..Script::default()
        },
    );
    let failure = outcome.unwrap_err();
    assert_eq!(failure.class, FailureClass::HostOperation);
    assert_eq!(failure.operation.as_deref(), Some("withFile.join"));
    assert_eq!(
        failure.cleanup()[0].operation.as_deref(),
        Some("withFile.release")
    );

    let (outcome, events, _) = run_script(
        source,
        Script {
            fail_print: Some("inside"),
            fail_release: true,
            ..Script::default()
        },
    );
    let failure = outcome.unwrap_err();
    assert_eq!(failure.class, FailureClass::HostOperation);
    assert_eq!(failure.operation.as_deref(), Some("printOrFail"));
    assert_eq!(
        failure.cleanup()[0].operation.as_deref(),
        Some("withFile.release")
    );
    assert_eq!(
        events,
        [
            "printed:before",
            "outer:open",
            "outer:read",
            "outer:complete",
            "outer:join",
            "outer:release"
        ],
    );
}

#[test]
fn a_normally_returned_error_keeps_its_location_even_if_release_fails() {
    for fail_release in [false, true] {
        let script = Script {
            fail_read: Some("outer"),
            fail_release,
            ..Script::default()
        };
        let (outcome, events, _) = run_script(SINGLE, script);
        assert_eq!(
            events,
            ["outer:open", "outer:read", "outer:join", "outer:release"]
        );
        let error = outcome.unwrap_err();
        assert_eq!(error.class, FailureClass::HostOperation);
        assert_eq!(error.operation.as_deref(), Some("readUpTo"));
        assert_eq!(error.declaration.as_ref().unwrap().line, 3);
        assert_eq!(error.cleanup().len(), usize::from(fail_release));
    }
}

#[test]
fn nested_exit_preserves_the_primary_failure_and_joins_then_releases_in_reverse_order() {
    for (script, class, operation, line, inner_events) in [
        (
            Script {
                fail_open: Some("inner"),
                ..Script::default()
            },
            FailureClass::HostOperation,
            "withFile.acquire",
            7,
            &["inner:open"][..],
        ),
        (
            Script {
                fail_read: Some("inner"),
                ..Script::default()
            },
            FailureClass::HostOperation,
            "readUpTo",
            10,
            &["inner:open", "inner:read", "inner:join", "inner:release"],
        ),
        (
            Script::default(),
            FailureClass::Arithmetic,
            "quotient",
            11,
            &[
                "inner:open",
                "inner:read",
                "inner:complete",
                "inner:join",
                "inner:release",
            ],
        ),
        (
            Script {
                cancel_after_read: Some("inner"),
                ..Script::default()
            },
            FailureClass::HostAbort,
            "cancel",
            10,
            &[
                "inner:open",
                "inner:read",
                "inner:complete",
                "inner:join",
                "inner:release",
            ],
        ),
    ] {
        let (outcome, events, entry) = run_script(
            NESTED,
            Script {
                fail_join: true,
                fail_release: true,
                ..script
            },
        );
        let failure = outcome.unwrap_err();
        assert_eq!(failure.class, class, "{failure:?}");
        assert_eq!(failure.operation.as_deref(), Some(operation), "{failure:?}");
        let origin = failure.declaration.as_ref().unwrap();
        assert_eq!(origin.file.as_ref(), Some(&entry));
        assert_eq!(origin.line, line, "{failure:?}");
        let mut expected = vec!["outer:open", "outer:read"];
        expected.extend_from_slice(inner_events);
        expected.extend(["outer:complete", "outer:join", "outer:release"]);
        assert_eq!(events, expected);
        let cleanup = failure
            .cleanup()
            .iter()
            .map(|secondary| {
                (
                    secondary.operation.as_deref().unwrap(),
                    secondary.declaration.as_ref().unwrap().line,
                )
            })
            .collect::<Vec<_>>();
        let outer = [("withFile.join", 3), ("withFile.release", 3)];
        let expected = if inner_events.len() == 1 {
            outer.to_vec()
        } else {
            [("withFile.join", 7), ("withFile.release", 7)]
                .into_iter()
                .chain(outer)
                .collect()
        };
        assert_eq!(cleanup, expected, "{failure:?}");
        assert_eq!(
            serde_json::to_value(&failure).unwrap()["cleanup"]
                .as_array()
                .unwrap()
                .len(),
            expected.len()
        );
    }
}
