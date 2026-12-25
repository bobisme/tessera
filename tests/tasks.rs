use std::fs;
use tessera::{
    ExecutionFailure, FailureClass,
    modules::{
        EffectBindings, EffectGrants, Project, Target, Timestamp, VirtualClock, VirtualProvider,
    },
};

fn execute(source: &str, grants: &EffectGrants) -> (Result<String, ExecutionFailure>, String) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("main.tes");
    fs::write(&path, source).unwrap();
    let project = Project::load(&path).unwrap();
    let summary = project
        .effects(&Target {
            module: path,
            definition: Some("main".into()),
        })
        .unwrap();
    assert!(summary.inferred.contains("task.schedule"));
    let linked = project.link().unwrap();
    let plan = linked.ordered_plan().unwrap().unwrap();
    let mut provider =
        VirtualProvider::default().with_clock(VirtualClock::new(Timestamp::from_unix_nanos(0)));
    let mut bindings = EffectBindings::new(&mut provider, grants, grants, grants);
    let result = plan
        .run_entry("", false, &mut bindings)
        .map(|(value, _)| value);
    (result, provider.stdout().to_owned())
}

/// The order that `runtime/native_cpu/launcher-v1.md` states. The interpreter
/// and the packaged runtime schedule separately, so the order is spelled out
/// here and `native_cli` compares the two.
#[test]
fn the_next_task_follows_the_stated_order() {
    let project = Project::load("tests/fixtures/tasks/turns.tes").unwrap();
    for (entry, order) in [
        ("owner", "a b joined b c"),
        ("spawned", "a1 b1 c b2 b3 a2 a3 owner"),
        ("items", "i1.1 i2.1 i1.2 i2.2 i1.3 i2.3 i3.1 i3.2 i3.3"),
        ("scopes", "child 1 owner 1 child 2 owner 2"),
        (
            "aside",
            "g1.1 b g2.1 c g1.2 d g2.2 g1.3 g2.3 g3.1 g3.2 g3.3",
        ),
        ("refill", "q1 b c d e q2 q3"),
        (
            "driven",
            "g1.1 g2.1 g1.2 g2.2 g1.3 g2.3 g3.1 g3.2 g3.3 grouped a",
        ),
        (
            "reach",
            "g1.1 b1 g2.1 b2 g1.2 b3 g2.2 g1.3 g2.3 g3.1 g3.2 g3.3",
        ),
        (
            "groups",
            "1-1.1 1-2.1 2-1.1 1-1.2 2-2.1 1-2.2 2-1.2 1-1.3 2-2.2 1-2.3 2-1.3 2-2.3 \
             3-1.1 3-2.1 3-1.2 3-2.2 3-1.3 3-2.3",
        ),
        (
            "mixed",
            "a1.1 a2.1 l1 a1.2 r1 a2.2 l2 a1.3 r2 a2.3 l3 a3.1 r3 a3.2 a3.3",
        ),
    ] {
        let output = printed(&project, entry, "").1;
        let lines: Vec<_> = output.lines().collect();
        assert_eq!(lines.join(" "), order, "{entry}");
    }
}

#[test]
fn an_err_that_a_callback_returns_cancels_nothing() {
    let project = Project::load("tests/fixtures/tasks/native-groups.tes").unwrap();
    let (result, output) = printed(&project, "errs", "2");
    assert_eq!(
        result,
        r#"⟨result: ([Err("bad 1"), Ok(2), Ok(3)], (Err("bad 1"), Ok(4)))⟩"#
    );
    let lines: Vec<_> = output.lines().collect();
    assert_eq!(
        lines.join(" "),
        "start 1 start 2 end 1 end 2 start 3 end 3 start 1 start 4 end 1 end 4"
    );
}

#[test]
fn nothing_of_a_stopped_scope_runs_again() {
    let project = Project::load("tests/fixtures/tasks/native-groups.tes").unwrap();
    for mode in ["0", "1"] {
        let (result, output) = ran(&project, "leaves", mode);
        assert_eq!(result.unwrap_err().class, FailureClass::Arithmetic);
        assert_eq!(output, "owner\n", "{mode}");
    }
    let (result, output) = printed(&project, "leaves", "2");
    assert_eq!(result, "⟨result: Some([1, 2])⟩");
    assert_eq!(output, "owner\nitem 1\nitem 2\n");
}

#[test]
fn failures_of_cancelled_tasks_keep_their_place() {
    let project = Project::load("tests/fixtures/tasks/native-groups.tes").unwrap();
    let paths = |entry, input| {
        fn tree(failure: &ExecutionFailure) -> String {
            let path = failure.message.split("[task ").nth(1).unwrap();
            let below: Vec<_> = failure.cleanup().iter().map(tree).collect();
            format!("{}({})", path.split(']').next().unwrap(), below.join(" "))
        }
        tree(&ran(&project, entry, input).0.unwrap_err())
    };
    assert_eq!(
        paths("failures", "1"),
        "root/0/0/0(root/0/1/0() root/1/0/0(root/1/1/0()))"
    );
    assert_eq!(paths("halts", "[[0,0,0,0]]"), "root(root/0/0() root/1/0())");
}

#[test]
fn tickets_and_channels_work_only_in_their_own_scope() {
    let project = Project::load("tests/fixtures/tasks/native-channels.tes").unwrap();
    let ticket = "task ticket belongs to a different scope or has already been joined";
    let channel = "channel endpoint belongs to a different task scope";
    let receiver = "channel receiver already has an owner or belongs to a different scope";
    let expected = [ticket, ticket, channel, channel, channel, channel, receiver];
    for (k, message) in expected.into_iter().enumerate() {
        let failure = ran(&project, "foreign", &k.to_string()).0.unwrap_err();
        assert_eq!(failure.class, FailureClass::Precondition, "{k}");
        assert_eq!(failure.message.split(" [").next().unwrap(), message, "{k}");
    }
    assert_eq!(printed(&project, "foreign", "7").0, "⟨result: 7⟩");
}

/// The result of an entry and what it printed.
fn printed(project: &Project, entry: &str, input: &str) -> (String, String) {
    let (result, output) = ran(project, entry, input);
    (result.unwrap(), output)
}

fn ran(project: &Project, entry: &str, input: &str) -> (Result<String, ExecutionFailure>, String) {
    let linked = project.link_entry(Some(entry), false).unwrap();
    let plan = linked.ordered_plan().unwrap().unwrap();
    let grants = EffectGrants::default().stdout();
    let mut provider = VirtualProvider::default();
    let mut bindings = EffectBindings::new(&mut provider, &grants, &grants, &grants);
    let result = plan.run_entry(input, false, &mut bindings);
    let result = result.map(|(value, _)| value);
    (result, provider.stdout().to_owned())
}

#[test]
fn group_callbacks_are_deferred_and_rights_are_intersected_at_each_level() {
    let (result, stdout) = execute(
        r#"use std.task as task
use std.io (tryPrint, printOrFail)
inner(unit) ← task.both(unit ↦ tryPrint("denied"), unit ↦ 7, ["io.stdout"])
main() : () → ((Result Unit IOError, Int), String) ←
  value ← task.both(inner, unit ↦ "right", [])
  _ ← printOrFail("owner")
  value
"#,
        &EffectGrants::default().stdout(),
    );
    assert_eq!(result.unwrap(), r#"⟨result: ((Err(Denied), 7), "right")⟩"#);
    assert_eq!(stdout, "owner\n");
}

#[test]
fn task_group_result_types_reach_deferred_lambda_bodies() {
    let (result, _) = execute(
        r#"use std.task as task
step(x) : Int → Int ← x + 1
main() : () → (Seq Int, Seq Bool) ←
  task.both(unit ↦ task.mapConcurrent(1, step, [1], []), unit ↦ [], [])
"#,
        &EffectGrants::default(),
    );
    assert_eq!(result.unwrap(), "⟨result: ([2], [])⟩");
}

#[test]
fn concurrent_map_reuses_finished_slots_and_handles_empty_input() {
    let source = r#"use std.task as task
main(items) : Seq Int → Seq Int ← task.mapConcurrent(2, x ↦ x + 1, items, [])
"#;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("main.tes");
    fs::write(&file, source).unwrap();
    let linked = Project::load(file).unwrap().link().unwrap();
    let plan = linked.ordered_plan().unwrap().unwrap();
    let grants = EffectGrants::default();
    let mut provider = VirtualProvider::default();
    let mut bindings = EffectBindings::new(&mut provider, &grants, &grants, &grants);
    for count in [0, 300] {
        let data = |first: usize| {
            (first..first + count)
                .map(|x| x.to_string())
                .collect::<Vec<_>>()
        };
        let input = format!("[[{}]]", data(0).join(","));
        let expected = format!("⟨result: [{}]⟩", data(1).join(", "));
        assert_eq!(
            plan.run_entry(&input, false, &mut bindings).unwrap().0,
            expected
        );
    }
}

#[test]
fn concurrent_map_rejects_invalid_limits_before_starting_callbacks() {
    let linked = Project::load("tests/fixtures/tasks/concurrent-invalid-limit.tes")
        .unwrap()
        .link()
        .unwrap();
    let plan = linked.ordered_plan().unwrap().unwrap();
    let grants = EffectGrants::default().stdout();
    let mut provider = VirtualProvider::default();
    for input in ["[0,[1]]", "[-1,[1]]", "[257,[1]]"] {
        let mut bindings = EffectBindings::new(&mut provider, &grants, &grants, &grants);
        let failure = plan.run_entry(input, false, &mut bindings).unwrap_err();
        assert_eq!(failure.class, FailureClass::Precondition, "{failure}");
        assert!(failure.message.contains("between 1 and 256"), "{failure}");
    }
    assert!(provider.stdout().is_empty());
}

#[test]
fn task_group_rejects_foreign_scope_capture() {
    let linked = Project::load("tests/fixtures/tasks/concurrent-invalid-capture.tes")
        .unwrap()
        .link()
        .unwrap();
    let error = linked
        .ordered_plan()
        .err()
        .expect("accepted capture across scopes");
    assert!(error.contains("cannot capture task resources"), "{error}");
}

#[test]
fn timed_map_joins_before_deadline_and_does_not_admit_more_items_after_expiry() {
    let (result, stdout) = execute(
        r#"use std.task as task
use std.time as clock
use std.io (printOrFail as print)
pause(x) ←
  _ ← print(f"start {x}")
  _ ← clock.sleep(clock.nanoseconds(x))
  x
main() : () → (Option (Seq Int), Option (Seq Int)) ←
  first ← clock.after(clock.monotonicNow(), clock.nanoseconds(4))
  done ← task.mapConcurrentUntil(1, pause, [1, 2], ["io.stdout", "time.timer"], first)
  second ← clock.after(clock.monotonicNow(), clock.nanoseconds(4))
  expired ← task.mapConcurrentUntil(1, pause, [5, 3], ["io.stdout", "time.timer"], second)
  (done, expired)
"#,
        &EffectGrants::default().stdout().timer().monotonic_clock(),
    );
    assert_eq!(result.unwrap(), "⟨result: (Some([1, 2]), None)⟩");
    assert_eq!(stdout, "start 1\nstart 2\nstart 5\n");
}

#[test]
fn group_effect_summary_includes_every_deferred_callback_and_deadline() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("main.tes");
    fs::write(
        &path,
        r#"use std.task as task
use std.io (readText, printOrFail)
entry(deadline) ← task.bothUntil(unit ↦ readText(1), unit ↦ printOrFail("done"), ["io.stdin", "io.stdout"], deadline)
main() : () → Unit ← ()
"#,
    )
    .unwrap();
    let project = Project::load(&path).unwrap();
    let summary = project
        .effects(&Target {
            module: path,
            definition: Some("entry".into()),
        })
        .unwrap();
    for effect in [
        "task.schedule",
        "time.timer",
        "time.monotonic",
        "io.stdin",
        "io.stdout",
    ] {
        assert!(
            summary.inferred.contains(effect),
            "missing {effect}: {:?}",
            summary.inferred
        );
    }
}

#[test]
fn task_schedule_does_not_hide_channel_io_or_timer_effects() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("main.tes");
    fs::write(
        &path,
        r#"use std.task as task
wait(receiver, deadline) ← task.receiveUntil(receiver, deadline)
open(path) ← task.openFile(path)
main() : () → Int ← 0
"#,
    )
    .unwrap();
    let project = Project::load(&path).unwrap();
    for (name, effects) in [
        (
            "wait",
            &["task.schedule", "time.monotonic", "time.timer"][..],
        ),
        ("open", &["task.schedule", "fs.readFile"][..]),
    ] {
        let summary = project
            .effects(&Target {
                module: path.clone(),
                definition: Some(name.into()),
            })
            .unwrap();
        assert_eq!(summary.inferred, effects.iter().copied().collect());
    }
}

#[test]
fn deadline_receive_records_simultaneous_handoff_and_distinguishes_timeout() {
    let source = r#"use std.task as task
use std.time as clock
produce(sender, unit) ←
  _ ← clock.sleep(clock.nanoseconds(5))
  discard(task.send(sender, 17))
run(unit) ←
  fifo ← task.channel(1, 0)
  start ← clock.monotonicNow()
  _ ← task.spawn(produce(fifo.sender), ["time.timer"])
  hit ← task.receiveUntil(fifo.receiver, clock.after(start, clock.nanoseconds(5)))
  missed ← task.receiveUntil(fifo.receiver, clock.after(start, clock.nanoseconds(10)))
  ⟨hit: hit ∥ missed: missed⟩
main() : () → ⟨hit: ⟨value: Option Int ∥ timedOut: Bool ∥ tied: Bool⟩ ∥ missed: ⟨value: Option Int ∥ timedOut: Bool ∥ tied: Bool⟩⟩ ← task.scope(run)
"#;
    let grants = EffectGrants::default().timer().monotonic_clock();
    let (result, _) = execute(source, &grants);
    assert_eq!(
        result.unwrap(),
        "⟨result: ⟨hit: ⟨value: Some(17) ∥ timedOut: false ∥ tied: true⟩ ∥ missed: ⟨value: None ∥ timedOut: true ∥ tied: false⟩⟩⟩"
    );
    let (denied, _) = execute(source, &EffectGrants::default().monotonic_clock());
    assert_eq!(denied.unwrap_err().class, FailureClass::HostOperation);
}

#[test]
fn deadline_join_cancels_a_loser_at_yield_and_joins_before_return() {
    let source = r#"use std.task as task
use std.time as clock
use std.io (printOrFail as print)
lose(unit) ←
  _ ← clock.sleep(clock.nanoseconds(5))
  _ ← task.yield()
  _ ← print("loser continued")
  42
run(unit) ←
  start ← clock.monotonicNow()
  child ← task.spawn(lose, ["time.timer", "io.stdout"])
  task.joinUntil(child, clock.after(start, clock.nanoseconds(5)))
main() : () → ⟨value: Option Int ∥ timedOut: Bool ∥ tied: Bool⟩ ← task.scope(run)
"#;
    let grants = EffectGrants::default().timer().monotonic_clock().stdout();
    let (result, stdout) = execute(source, &grants);
    assert_eq!(
        result.unwrap(),
        "⟨result: ⟨value: None ∥ timedOut: true ∥ tied: false⟩⟩"
    );
    assert!(stdout.is_empty(), "{stdout}");
}

#[test]
fn a_handoff_after_the_deadline_is_left_in_the_queue() {
    let source = r#"use std.task as task
use std.time as clock
produce(sender, unit) ←
  _ ← clock.sleep(clock.nanoseconds(10))
  discard(task.send(sender, 17))
run(unit) ←
  fifo ← task.channel(1, 0)
  start ← clock.monotonicNow()
  _ ← task.spawn(produce(fifo.sender), ["time.timer"])
  race ← task.receiveUntil(fifo.receiver, clock.after(start, clock.nanoseconds(5)))
  late ← task.receive(fifo.receiver)
  ⟨race: race ∥ late: late⟩
main() : () → ⟨race: ⟨value: Option Int ∥ timedOut: Bool ∥ tied: Bool⟩ ∥ late: Option Int⟩ ← task.scope(run)
"#;
    let (result, _) = execute(source, &EffectGrants::default().timer().monotonic_clock());
    assert_eq!(
        result.unwrap(),
        "⟨result: ⟨race: ⟨value: None ∥ timedOut: true ∥ tied: false⟩ ∥ late: Some(17)⟩⟩"
    );
}

#[test]
fn draining_shutdown_closes_intake_and_returns_the_uncommitted_value() {
    let source = r#"use std.task as task
use std.time as clock
produce(sender, unit) ←
  _ ← discard(task.send(sender, "A"))
  task.send(sender, "B")
run(unit) ←
  fifo ← task.channel(1, "")
  producer ← task.spawn(produce(fifo.sender), [])
  _ ← task.yield()
  deadline ← clock.after(clock.monotonicNow(), clock.nanoseconds(5))
  drained ← task.drainUntil(fifo.receiver, deadline)
  done ← task.join(producer)
  ⟨drained: drained ∥ done: done⟩
main() : () → ⟨drained: ⟨value: Seq String ∥ timedOut: Bool ∥ tied: Bool⟩ ∥ done: Option (Result Unit String)⟩ ← task.scope(run)
"#;
    let (result, _) = execute(source, &EffectGrants::default().timer().monotonic_clock());
    assert_eq!(
        result.unwrap(),
        "⟨result: ⟨drained: ⟨value: [\"A\"] ∥ timedOut: false ∥ tied: false⟩ ∥ done: Some(Err(\"B\"))⟩⟩"
    );
}

#[test]
fn scope_drains_unjoined_tasks_and_returns_child_err_as_join_data() {
    let (result, output) = execute(
        include_str!("fixtures/tasks/lifecycle.tes"),
        &EffectGrants::default().stdout(),
    );
    assert_eq!(result.unwrap(), "⟨result: Some(Err(\"expected\"))⟩");
    assert_eq!(output, "joined\ndrained\n");
}

#[test]
fn checked_child_failure_cancels_pending_and_running_siblings() {
    let (result, output) = execute(
        r#"use std.task as task
use std.io (printOrFail as print)
failing(unit) : Unit → Int ← toInt(toI64(9223372036854775807) + 1)
running(unit) : Unit → Unit ←
  _ ← print("started")
  _ ← task.yield()
  print("running sibling continued")
pending(unit) : Unit → Unit ← print("pending sibling ran")
run(unit) : Unit → Unit ←
  _ ← task.spawn(running, ["io.stdout"])
  _ ← task.spawn(failing, [])
  _ ← task.spawn(pending, ["io.stdout"])
  task.yield()
main() : () → Unit ← task.scope(run)
"#,
        &EffectGrants::default().stdout(),
    );
    let failure = result.unwrap_err();
    assert_eq!(failure.class, FailureClass::Arithmetic);
    assert!(failure.message.contains("task root/1"), "{failure}");
    assert!(failure.declaration.is_some());
    assert_eq!(output, "started\n");
}

#[test]
fn body_checked_exit_cancels_children_and_ticket_can_only_be_joined_once() {
    let (result, output) = execute(
        r#"use std.task as task
use std.io (printOrFail as print)
pending(unit) : Unit → Unit ← print("pending child ran")
run(unit) : Unit → Option Int ←
  done ← task.spawn(unit ↦ 7, [])
  _ ← task.join(done)
  _ ← task.spawn(pending, ["io.stdout"])
  task.join(done)
main() : () → Option Int ← task.scope(run)
"#,
        &EffectGrants::default().stdout(),
    );
    let failure = result.unwrap_err();
    assert_eq!(failure.class, FailureClass::Precondition);
    assert!(failure.message.contains("already been joined"), "{failure}");
    assert!(output.is_empty(), "{output}");
}

#[test]
fn child_and_grandchild_authority_is_bounded_and_parent_authority_restored() {
    let (result, output) = execute(
        r#"use std.task as task
use std.io (printOrFail as print, tryPrint)
nested(unit) : Unit → Option (Result Unit IOError) ←
  grandchild ← task.spawn(unit ↦ tryPrint("grandchild"), ["io.stdout"])
  task.join(grandchild)
run(unit) : Unit → Option (Option (Result Unit IOError)) ←
  child ← task.spawn(unit ↦ task.scope(nested), [])
  value ← task.join(child)
  _ ← print("owner")
  value
main() : () → Option (Option (Result Unit IOError)) ← task.scope(run)
"#,
        &EffectGrants::default().stdout(),
    );
    assert_eq!(result.unwrap(), "⟨result: Some(Some(Err(Denied)))⟩");
    assert_eq!(output, "owner\n");
}

#[test]
fn capacity_one_suspends_children_and_preserves_fifo_after_close() {
    let (result, output) = execute(
        include_str!("fixtures/tasks/fifo.tes"),
        &EffectGrants::default().stdout(),
    );
    assert_eq!(
        result.unwrap(),
        "⟨result: Some(⟨first: Some(\"A\") ∥ second: Some(\"B\") ∥ end: None⟩)⟩"
    );
    assert_eq!(output, "sent A\nconsumer started\nsent B\n");
}

#[test]
fn cancelled_consumer_and_receiver_close_return_the_parked_payload() {
    let (result, output) = execute(
        r#"use std.task as task
use std.io (printOrFail as print)
producer(sender, unit) ←
  _ ← discard(task.send(sender, "A"))
  task.send(sender, "B")
consumer(receiver, unit) ←
  _ ← print("consumer ran")
  task.receive(receiver)
run(unit) : Unit → Option (Result Unit String) ←
  fifo ← task.channel(1, "")
  sender ← task.spawn(producer(fifo.sender), [])
  reader ← task.spawn(consumer(fifo.receiver), ["io.stdout"])
  _ ← task.yield()
  _ ← task.cancel(reader)
  task.join(sender)
main() : () → Option (Result Unit String) ← task.scope(run)
"#,
        &EffectGrants::default().stdout(),
    );
    assert_eq!(result.unwrap(), "⟨result: Some(Err(\"B\"))⟩");
    assert!(output.is_empty(), "{output}");
}

#[test]
fn par_map_rejects_task_scheduling_even_inside_the_callback() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("main.tes");
    fs::write(
        &path,
        r#"use std.task as task
work(x) ←
  _ ← task.yield()
  x
main(xs) : Seq Int → Seq Int ← parMap(work, xs)
"#,
    )
    .unwrap();
    let linked = Project::load(path).unwrap().link().unwrap();
    let error = linked
        .ordered_plan()
        .err()
        .expect("accepted effectful parMap");
    assert!(error.contains("parMap callback must be pure"), "{error}");
}

#[test]
fn task_spawn_cannot_duplicate_streams() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("main.tes");
    fs::write(
        &path,
        r#"use std.task as task
consume(source, unit) ← cancelStream(source)
run(unit) : Unit → Unit ←
  source ← streamFrom([1, 2])
  _ ← task.spawn(consume(source), [])
  cancelStream(source)
main() : () → Unit ← task.scope(run)
"#,
    )
    .unwrap();
    let linked = Project::load(path).unwrap().link().unwrap();
    let error = linked
        .ordered_plan()
        .err()
        .expect("spawn accepted a Stream");
    assert!(error.contains("Stream"), "{error}");
    let failure = tessera::simulation::compile(&linked)
        .err()
        .expect("simulation admitted an invalid stream capture");
    assert!(failure.message.contains("Stream"), "{failure}");
}

#[test]
fn delegated_stdin_is_still_subject_to_the_package_policy() {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("main.tes");
    fs::write(
        &entry,
        r#"use std.task as task
use std.io (readText)
run(unit) ←
  child ← task.spawn(unit ↦ readText(64), ["io.stdin"])
  task.join(child)
main() : () → Option (Result String IOError) ← task.scope(run)
"#,
    )
    .unwrap();
    let linked = Project::load(entry).unwrap().link().unwrap();
    let plan = linked.ordered_plan().unwrap().unwrap();
    let mut provider = VirtualProvider::default().with_stdin(b"available".to_vec());
    let allow = EffectGrants::default().stdin();
    let deny = EffectGrants::default();
    for (package, expected) in [
        (&deny, "⟨result: Some(Err(Denied))⟩"),
        (&allow, "⟨result: Some(Ok(\"available\"))⟩"),
    ] {
        let mut bindings = EffectBindings::new(&mut provider, &allow, package, &allow);
        assert_eq!(
            plan.run_entry("", false, &mut bindings).unwrap().0,
            expected
        );
    }
}

#[test]
fn cancelling_a_parked_sender_cannot_drop_its_committed_message_or_commit_the_next() {
    let (result, output) = execute(
        r#"use std.task as task
producer(sender, unit) ←
  _ ← discard(task.send(sender, "A"))
  task.send(sender, "B")
run(unit) : Unit → ⟨first: Option String ∥ end: Option String ∥ done: Option (Result Unit String)⟩ ←
  fifo ← task.channel(1, "")
  child ← task.spawn(producer(fifo.sender), [])
  _ ← task.yield()
  _ ← task.cancel(child)
  _ ← task.closeSend(fifo.sender)
  first ← task.receive(fifo.receiver)
  end ← task.receive(fifo.receiver)
  done ← task.join(child)
  ⟨first: first ∥ end: end ∥ done: done⟩
main() : () → ⟨first: Option String ∥ end: Option String ∥ done: Option (Result Unit String)⟩ ← task.scope(run)
"#,
        &EffectGrants::default(),
    );
    assert_eq!(
        result.unwrap(),
        "⟨result: ⟨first: Some(\"A\") ∥ end: None ∥ done: None⟩⟩"
    );
    assert!(output.is_empty());
}

#[test]
fn cancellation_does_not_turn_into_a_member_of_a_childs_error_set() {
    let (result, _) = execute(
        r#"use std.task as task
type StartError ← AlreadyStarted()
type EndError ← AlreadyEnded()
start() : () → Result Unit StartError ← Ok(())
finish() : () → Result Unit EndError ← Err(AlreadyEnded)
worker(receiver, unit) ←
  _ ← start()?
  _ ← task.receive(receiver)
  Ok(finish()?)
run(unit) : Unit → Option (Result Unit (ErrorSet (StartError, EndError))) ←
  fifo ← task.channel(1, "")
  child ← task.spawn(worker(fifo.receiver), [])
  _ ← task.yield()
  _ ← task.cancel(child)
  task.join(child)
main() : () → Option (Result Unit (ErrorSet (StartError, EndError))) ← task.scope(run)
"#,
        &EffectGrants::default(),
    );
    assert_eq!(result.unwrap(), "⟨result: None⟩");
}

#[test]
fn parked_children_are_cancelled_on_checked_failure_and_deadlock() {
    let base = r#"use std.task as task
use std.io (printOrFail as print)
read(receiver, unit) ←
  _ ← task.receive(receiver)
  print("unexpected message")
run(unit) : Unit → Unit ←
  a ← task.channel(1, 0)
  b ← task.channel(1, 0)
  _ ← task.spawn(read(a.receiver), ["io.stdout"])
  _ ← task.spawn(read(b.receiver), ["io.stdout"])
  _ ← task.yield()
  _ ← task.yield()
"#;
    for (tail, class, message) in [
        ("  ()", FailureClass::Diagnostic, "no runnable tasks"),
        (
            "  _ ← toI64(9223372036854775807) + 1\n  ()",
            FailureClass::Arithmetic,
            "overflow",
        ),
    ] {
        let source = format!("{base}{tail}\nmain() : () → Unit ← task.scope(run)\n");
        let (result, output) = execute(&source, &EffectGrants::default().stdout());
        let failure = result.unwrap_err();
        assert_eq!(failure.class, class);
        assert!(failure.message.contains(message), "{failure}");
        assert!(output.is_empty(), "{output}");
    }
}
