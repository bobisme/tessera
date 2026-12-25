//! `task.bracket` releases exactly once however its body ends, and its
//! release can wait without being cancelled.
#[cfg(all(target_os = "linux", target_env = "gnu", target_arch = "x86_64"))]
#[path = "support/engines.rs"]
mod engines;
#[cfg(all(
    feature = "native-cranelift",
    target_os = "linux",
    target_env = "gnu",
    target_arch = "x86_64"
))]
#[path = "support/same_clock.rs"]
mod same_clock;

use std::process::{Command, Output};

const PRELUDE: &str = r#"use std.task as task
use std.task (Failed, Cancelled, Stopped)
use std.time as clock
use std.io (printOrFail as print, print as tryPrint)
use std.text as text
use std.math (max, min)

pause(n) : Int → Unit ← clock.sleep(clock.nanoseconds(n * 1000))

# Undo in two steps with a pause between them, as a retry would.
settle(name, outcome) ←
  _ ← match outcome
    Ok(_) → print(f"{name} ok")
    Err(Failed) → print(f"{name} failed")
    Err(Cancelled) → print(f"{name} cancelled")
  _ ← pause(1000)
  print(f"{name} released")

hold(name, unit) : String × Unit → Int ← task.bracket(name, work, settle)

work(name) : String → Int ←
  _ ← print(f"{name} works")
  _ ← pause(200000)
  _ ← print(f"{name} finished")
  1
"#;

const RIGHTS: &str = r#"["io.stdout", "time.timer", "time.monotonic"]"#;

fn complete(source: &str) -> String {
    format!("{PRELUDE}{source}").replace("RIGHTS", RIGHTS)
}

struct Program {
    path: std::path::PathBuf,
    _dir: tempfile::TempDir,
}

impl Program {
    fn new(source: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("main.tes");
        std::fs::write(&path, complete(source)).unwrap();
        Self { path, _dir: dir }
    }

    fn tessera(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_tessera"))
            .arg(args[0])
            .arg(&self.path)
            .args(&args[1..])
            .output()
            .unwrap()
    }

    /// The program with a simulation of `main`, in virtual time.
    fn simulated(source: &str, expect: &str) -> Self {
        Self::new(&format!(
            r#"{source}
sim "s"
  setup
    sim.model("stdout/1")
    sim.model("virtual-monotonic/1")
    sim.grantStdout()
    sim.grantMonotonic()
    sim.grantTimer()
  run
    outcome ← main()
  expect
    {expect}
"#
        ))
    }

    fn run(&self) -> String {
        let output = self.tessera(&["run", "--stdout", "--timer", "--clock-monotonic"]);
        let text =
            String::from_utf8(output.stdout).unwrap() + &String::from_utf8(output.stderr).unwrap();
        text.trim_end().replace('\n', " / ")
    }
}

/// `tessera run`, a stock build and packaged builds print this, on an exact clock.
#[track_caller]
fn check_engines(source: &str, expected: &str) {
    #[cfg(all(target_os = "linux", target_env = "gnu", target_arch = "x86_64"))]
    {
        let engines = engines::Engines::build(&complete(source));
        let run = engines::Engines::run(&engines.plan(), "");
        for (engine, outcome) in [("run", run), ("stock", engines.stock(""))] {
            let text = outcome.stdout + &outcome.result.unwrap_or_else(|failure| failure);
            assert_eq!(text.trim_end().replace('\n', " / "), expected, "{engine}");
        }
        #[cfg(feature = "native-cranelift")]
        {
            use same_clock::{GRANTS, STILL, Shipped, packaged::Packaged};
            let packaged = Packaged::new();
            let program = Shipped::native(&packaged, "bracket", &complete(source));
            program.compare(STILL, "", &GRANTS);
            program.compare(STILL, "", &[&GRANTS[..], &["--json"]].concat());
        }
    }
}

/// Every engine prints these lines and returns this value.
#[track_caller]
fn check(source: &str, expected: &str) {
    check_engines(source, expected);
    check_simulated(source, expected);
}

#[track_caller]
fn check_simulated(source: &str, expected: &str) {
    let (lines, value) = expected.rsplit_once(" / ").unwrap();
    let lines = lines.replace(" / ", "\\n") + "\\n";
    let expect = format!("sim.stdout() = \"{lines}\"\n    sim.output(outcome) = \"{value}\"");
    let output = Program::simulated(source, &expect).tessera(&["sim"]);
    let real = || Program::new(source).run();
    assert!(output.status.success(), "{output:?}\nreal: {}", real());
}

/// These programs fail. They do not depend on how long anything takes.
#[track_caller]
fn check_failure(source: &str, expected: &str) {
    assert_eq!(Program::new(source).run(), expected);
    check_engines(source, expected);
}

#[test]
fn join_until_returns_on_time_and_the_scope_waits_for_the_release() {
    check(
        r#"
run(unit) ←
  start ← clock.monotonicNow()
  child ← task.spawn(hold("a"), RIGHTS)
  got ← task.joinUntil(child, clock.after(start, clock.milliseconds(5)))
  _ ← print("parent goes on")
  got.value
main() : () → Option Int ← task.scope(run)
"#,
        "a works / parent goes on / a cancelled / a released / ⟨result: None⟩",
    );
}

#[test]
fn join_waits_for_the_release() {
    check(
        r#"
run(unit) ←
  child ← task.spawn(hold("a"), RIGHTS)
  _ ← task.yield()
  _ ← task.cancel(child)
  _ ← print("cancel requested")
  got ← task.join(child)
  _ ← print("joined")
  got
main() : () → Option Int ← task.scope(run)
"#,
        "a works / cancel requested / a cancelled / a released / joined / ⟨result: None⟩",
    );
}

#[test]
fn inner_brackets_release_first() {
    check(
        r#"
both(unit) : Unit → Int ← task.bracket("outer", outer ↦ task.bracket("inner", work, settle), settle)

run(unit) ←
  child ← task.spawn(both, RIGHTS)
  _ ← task.yield()
  _ ← task.cancel(child)
  _ ← print("cancel requested")
  got ← task.join(child)
  _ ← print("joined")
  got
main() : () → Option Int ← task.scope(run)
"#,
        "inner works / cancel requested / inner cancelled / inner released / outer cancelled / outer released / joined / ⟨result: None⟩",
    );
}

#[test]
fn a_failing_body_is_released() {
    check_failure(
        r#"
bad(name) : String → Int ← quotient(1, length(text.words("")))
main() : () → Int ← task.bracket("root", bad, settle)
"#,
        "root failed / root released / division by zero",
    );
}

#[test]
fn a_returning_body_is_released() {
    check(
        r#"
main() : () → Int ← task.bracket("root", name ↦ length(text.words(name)), settle)
"#,
        "root ok / root released / ⟨result: 1⟩",
    );
}

#[test]
fn a_failing_sibling_waits_for_the_release() {
    check_failure(
        r#"
bad(unit) : Unit → Int ←
  _ ← pause(100)
  quotient(1, length(text.words("")))
main() : () → Int ←
  r ← task.both(hold("a"), bad, RIGHTS)
  r.0
"#,
        "a works / a cancelled / a released / division by zero [task root/1]",
    );
}

#[test]
fn children_of_a_group_release_before_the_bracket_around_it() {
    check(
        r#"
two(name) : String → Int ←
  r ← task.both(hold("x"), hold("x"), RIGHTS)
  r.0
ship(unit) : Unit → Int ← task.bracket("outer", two, settle)

run(unit) ←
  start ← clock.monotonicNow()
  child ← task.spawn(ship, RIGHTS)
  got ← task.joinUntil(child, clock.after(start, clock.milliseconds(5)))
  _ ← print("parent goes on")
  got.value
main() : () → Option Int ← task.scope(run)
"#,
        "x works / x works / parent goes on / x cancelled / x cancelled / x released / x released / outer cancelled / outer released / ⟨result: None⟩",
    );
}

#[test]
fn a_group_returns_after_its_deadline_when_children_release() {
    check(
        r#"
main() : () → Bool ←
  start ← clock.monotonicNow()
  r ← task.bothUntil(hold("x"), hold("x"), RIGHTS, clock.after(start, clock.milliseconds(5)))
  _ ← print("group returned")
  r = None()
"#,
        "x works / x works / x cancelled / x cancelled / x released / x released / group returned / ⟨result: true⟩",
    );
}

#[test]
// The scope runs on the stack of its owner, so `joinUntil` returns only after
// the children of the scope have released.
fn children_of_a_scope_release_before_the_bracket_around_it() {
    check(
        r#"
inner(unit) ←
  a ← task.spawn(hold("x"), RIGHTS)
  task.join(a)
owner(name) : String → Int ← match task.scope(inner)
  Some(n) → n
  None → 0
ship(unit) : Unit → Int ← task.bracket("outer", owner, settle)

run(unit) ←
  start ← clock.monotonicNow()
  child ← task.spawn(ship, RIGHTS)
  got ← task.joinUntil(child, clock.after(start, clock.milliseconds(5)))
  _ ← print("parent goes on")
  got.value
main() : () → Option Int ← task.scope(run)
"#,
        "x works / x cancelled / x released / outer cancelled / parent goes on / outer released / ⟨result: None⟩",
    );
}

#[test]
fn a_failing_release_does_not_stop_the_release_around_it() {
    check_failure(
        r#"
bad(name, outcome) ←
  _ ← print(f"{name} fails to release")
  _ ← pause(quotient(1, length(text.words(""))))
  print("unreachable")
both(unit) : Unit → Int ← task.bracket("outer", outer ↦ task.bracket("inner", work, bad), settle)

run(unit) ←
  child ← task.spawn(both, RIGHTS)
  _ ← task.yield()
  _ ← task.cancel(child)
  _ ← print("cancel requested")
  got ← task.join(child)
  _ ← print("joined")
  got
main() : () → Option Int ← task.scope(run)
"#,
        "inner works / cancel requested / inner fails to release / outer failed / outer released / division by zero [task root/0]",
    );
}

#[test]
fn cancelling_during_a_release_lets_it_finish() {
    check(
        r#"
quick(name) : String → Int ← 1
ship(unit) : Unit → Int ← task.bracket("outer", outer ↦ task.bracket("inner", quick, settle), settle)

run(unit) ←
  child ← task.spawn(ship, RIGHTS)
  _ ← task.yield()
  _ ← task.cancel(child)
  _ ← print("cancel requested")
  got ← task.join(child)
  _ ← print("joined")
  got
main() : () → Option Int ← task.scope(run)
"#,
        "inner ok / cancel requested / inner released / outer cancelled / outer released / joined / ⟨result: None⟩",
    );
}

#[test]
fn a_release_can_start_tasks_and_use_its_own_deadlines() {
    check(
        r#"
undo(name, unit) : String × Unit → Int ←
  _ ← pause(1000)
  _ ← print(f"undo {name}")
  1
parallel(name, outcome) ←
  start ← clock.monotonicNow()
  r ← task.both(undo("p"), undo("p"), RIGHTS)
  late ← task.bothUntil(hold("slow"), undo("r"), RIGHTS, clock.after(start, clock.milliseconds(8)))
  n ← task.scope(unit ↦ task.join(task.spawn(undo("s"), RIGHTS)))
  print(f"{name} released")
ship(unit) : Unit → Int ← task.bracket("outer", work, parallel)

run(unit) ←
  start ← clock.monotonicNow()
  child ← task.spawn(ship, RIGHTS)
  got ← task.joinUntil(child, clock.after(start, clock.milliseconds(5)))
  _ ← print("parent goes on")
  got.value
main() : () → Option Int ← task.scope(run)
"#,
        "outer works / parent goes on / undo p / undo p / slow works / undo r / slow cancelled / slow released / undo s / outer released / ⟨result: None⟩",
    );
}

/// The second item starts when the release has waited before. It still belongs
/// to the release, whose limit cancels it.
#[test]
fn a_limit_of_a_release_reaches_tasks_that_start_after_a_wait() {
    check(
        r#"
nap(n) : Int → Int ←
  _ ← pause(2)
  n
limited(name, outcome) ←
  start ← clock.monotonicNow()
  limit ← clock.after(start, clock.nanoseconds(3000))
  v ← task.mapConcurrentUntil(1, nap, [1, 2, 3], RIGHTS, limit)
  took ← clock.asNanoseconds(clock.since(clock.monotonicNow(), start))
  print(f"{name} released after {took}, {v}")
held(unit) : Unit → Int ← task.bracket("a", name ↦ 1, limited)
main() : () → Int ← task.both(held, unit ↦ 1, RIGHTS).0
"#,
        "a released after 3000, None / ⟨result: 1⟩",
    );
}

#[test]
fn a_release_that_can_never_go_on_is_a_deadlock() {
    check_failure(
        r#"
stuck(sender, name, outcome) ←
  _ ← print(f"{name} waits")
  _ ← task.send(sender, 1)
  _ ← task.send(sender, 2)
  print("unreachable")
run(unit) ←
  link ← task.channel(1, 0)
  child ← task.spawn(unit ↦ task.bracket("outer", inner ↦ task.bracket("inner", work, stuck(link.sender)), settle), RIGHTS)
  _ ← task.yield()
  _ ← task.cancel(child)
  _ ← task.join(child)
  length(text.words(""))
main() : () → Int ← task.scope(run)
"#,
        "inner works / inner waits / outer failed / outer released / \
         task scope cannot make progress: no runnable tasks [task root] / \
         secondary task failure at root/0 (diagnostic): \
         task scope cannot make progress: no runnable tasks /   \
         cleanup (bracket): task scope cannot make progress: no runnable tasks",
    );
}

#[test]
fn an_uninterruptible_section_is_a_bracket_with_an_empty_body() {
    check(
        r#"
ship(unit) : Unit → Int ←
  _ ← task.bracket("section", name ↦ unit, settle)
  work("after")

run(unit) ←
  child ← task.spawn(ship, RIGHTS)
  _ ← task.yield()
  _ ← task.cancel(child)
  _ ← print("cancel requested")
  got ← task.join(child)
  _ ← print("joined")
  got
main() : () → Option Int ← task.scope(run)
"#,
        "section ok / cancel requested / section released / joined / ⟨result: None⟩",
    );
}

/// Whatever is delayed or fails, also during a release, each bracket that
/// was entered releases once, and an inner one before the one around it.
/// A release ignores errors here, and logs three times, so that two injected
/// failures cannot hide it.
#[track_caller]
fn sweep(source: &str) {
    let logged = r#"
undo(name, outcome) ←
  _ ← tryPrint(f"{name} begin")
  _ ← tryPrint(f"{name} begins")
  _ ← tryPrint(f"{name} beginning")
  _ ← pause(1000)
  _ ← tryPrint(f"{name} end")
  _ ← tryPrint(f"{name} ends")
  _ ← tryPrint(f"{name} ending")
  pause(1)

enter(name, unit) : String × Unit → Int ← task.bracket(name, work, undo)

count(output, line) : String × String → Int ← match text.split(output, line)
  Ok(parts) → length(parts) - 1
  Err(_) → 99

most(output, name) : String × String → Int ← max(max(count(output, f"{name} end\n"), count(output, f"{name} ends\n")), count(output, f"{name} ending\n"))
begun(output, name) : String × String → Int ← max(max(count(output, f"{name} begin\n"), count(output, f"{name} begins\n")), count(output, f"{name} beginning\n"))

at(output, line) : String × String → Int ← match text.find(output, line)
  Some(span) → span.start
  None → 0 - 1

one(output, name) : String × String → Bool ← most(output, name) = begun(output, name) and begun(output, name) ≤ 1 and begun(output, name) ≥ min(1, count(output, f"{name} works\n"))

inOrder(output) : String → Bool ← at(output, "outer begin") < 0 or at(output, "outer begin") > max(at(output, "x end"), at(output, "y end"))

whole(output) : String → Bool ← one(output, "x") and one(output, "y") and one(output, "outer") and inOrder(output)
"#;
    let program = Program::simulated(&format!("{logged}{source}"), "check whole(sim.stdout())");
    let output = program.tessera(&[
        "sim",
        "--interrupt",
        "--pairs",
        "--seeds",
        "2",
        "--limit",
        "5000",
    ]);
    println!("{}", String::from_utf8_lossy(&output.stdout));
    assert!(output.status.success(), "{output:?}");
}

const SHIP: &str = r#"
two(name) : String → Int ←
  r ← task.both(enter("x"), enter("y"), RIGHTS)
  r.0
ship(unit) : Unit → Int ← task.bracket("outer", two, undo)
"#;

#[test]
fn interrupting_a_group_twice_releases_once() {
    sweep(
        &(SHIP.to_owned()
            + r#"
run(unit) ←
  start ← clock.monotonicNow()
  child ← task.spawn(ship, RIGHTS)
  got ← task.joinUntil(child, clock.after(start, clock.milliseconds(300)))
  got.value
main() : () → Option Int ← task.scope(run)
"#),
    );
}

#[test]
fn interrupting_a_timed_group_twice_releases_once() {
    sweep(
        r#"
main() : () → Bool ←
  start ← clock.monotonicNow()
  r ← task.bothUntil(enter("x"), enter("y"), RIGHTS, clock.after(start, clock.milliseconds(300)))
  r = None()
"#,
    );
}

#[test]
fn interrupting_a_scope_in_a_bracket_twice_releases_once() {
    sweep(
        r#"
inner(unit) ←
  a ← task.spawn(enter("x"), RIGHTS)
  b ← task.spawn(enter("y"), RIGHTS)
  _ ← task.join(a)
  task.join(b)
owner(name) : String → Int ← match task.scope(inner)
  Some(n) → n
  None → 0
ship(unit) : Unit → Int ← task.bracket("outer", owner, undo)
run(unit) ←
  start ← clock.monotonicNow()
  child ← task.spawn(ship, RIGHTS)
  got ← task.joinUntil(child, clock.after(start, clock.milliseconds(300)))
  got.value
main() : () → Option Int ← task.scope(run)
"#,
    );
}

const FILE: &str = r#"
size(file) ← match task.readFile(file, 3)
  Ok(bytes) → length(bytes)
  Err(_) → 0 - 1
reread(file, outcome) ←
  _ ← pause(1000)
  print(f"release read {size(file)}")
child(unit) : Unit → Int ← match task.openFile("data.txt")
  Ok(file) → BRACKET
  Err(_) → 0 - 2
run(unit) ←
  child ← task.spawn(child, ["io.stdout", "time.timer", "fs.readFile"])
  _ ← task.yield()
  _ ← task.cancel(child)
  task.join(child)
main() : () → Option Int ← task.scope(run)
"#;

fn run_with_file(bracket: &str) -> String {
    let program = Program::new(&FILE.replace("BRACKET", bracket));
    let root = program.path.parent().unwrap();
    std::fs::write(root.join("data.txt"), "hello").unwrap();
    let root = format!("--fs-root={}", root.display());
    let args = [
        "run",
        "--stdout",
        "--timer",
        "--clock-monotonic",
        "--read=data.txt",
    ];
    let output = program.tessera(&[&args[..], &[&root]].concat());
    String::from_utf8([output.stdout, output.stderr].concat()).unwrap()
}

#[test]
fn a_file_stays_open_until_a_cancelled_task_has_released() {
    let output = run_with_file("task.bracket(file, file ↦ work(f\"{size(file)}\"), reread)");
    assert_eq!(output, "3 works\nrelease read 2\n⟨result: None⟩\n");
}

#[test]
fn an_owned_file_cannot_leave_its_bracket() {
    let output = run_with_file("size(task.bracket(file, file ↦ file, reread))");
    let error = "cannot return an owned value, because release can still use it";
    assert!(output.contains(error), "{output}");
}

#[test]
fn cancelling_during_a_release_does_not_end_its_wait() {
    check(
        r#"
slow(name, outcome) ←
  _ ← pause(50000)
  print("released")
child(unit) : Unit → Int ← task.bracket("a", name ↦ 1, slow)
run(unit) ←
  child ← task.spawn(child, RIGHTS)
  _ ← task.yield()
  _ ← task.cancel(child)
  _ ← pause(10000)
  _ ← print("parent waited")
  task.join(child)
main() : () → Option Int ← task.scope(run)
"#,
        "parent waited / released / ⟨result: None⟩",
    );
}

/// The task that is cancelled holds nothing itself.
#[test]
fn the_children_of_a_cancelled_group_release() {
    check(
        r#"
group(unit) : Unit → Int ← task.both(hold("a"), unit ↦ 1, RIGHTS).0
run(unit) ←
  child ← task.spawn(group, RIGHTS)
  _ ← pause(5000)
  _ ← task.cancel(child)
  _ ← print("cancel requested")
  task.join(child)
main() : () → Option Int ← task.scope(run)
"#,
        "a works / cancel requested / a cancelled / a released / ⟨result: None⟩",
    );
}

/// The body has its value already, but its scope still waits for a child.
#[test]
fn a_scope_that_is_cancelled_while_it_ends_has_no_value() {
    check(
        r#"
inner(unit) ←
  _ ← task.spawn(hold("x"), RIGHTS)
  1
child(unit) ← task.bracket("outer", name ↦ task.scope(inner), settle)
run(unit) ←
  child ← task.spawn(child, RIGHTS)
  task.joinUntil(child, clock.after(clock.monotonicNow(), clock.milliseconds(5))).value
main() : () → Option Int ← task.scope(run)
"#,
        "x works / x cancelled / x released / outer cancelled / outer released / ⟨result: None⟩",
    );
}

/// The helper belongs to a scope whose owner is cancelled already.
#[test]
fn a_task_started_by_a_release_runs_in_a_cancelled_scope() {
    check(
        r#"
undo(unit) : Unit → Int ←
  _ ← pause(1000)
  _ ← print("undone")
  7
rel(name, outcome) ←
  got ← task.join(task.spawn(undo, RIGHTS))
  print(f"helped: {got ≠ None()}")
child(unit) : Unit → Int ← task.scope(unit ↦ task.bracket("a", work, rel))
run(unit) ←
  start ← clock.monotonicNow()
  child ← task.spawn(child, RIGHTS)
  task.joinUntil(child, clock.after(start, clock.milliseconds(5))).value
main() : () → Option Int ← task.scope(run)
"#,
        "a works / undone / helped: true / ⟨result: None⟩",
    );
}

/// The scope has failed when the release starts a task and then fails too.
#[test]
fn a_failed_release_cancels_the_task_that_it_started() {
    check_failure(
        r#"
bad(unit) : Unit → Int ← quotient(1, length(text.words("")))
ticker(unit) : Unit → Int ←
  _ ← pause(300000)
  _ ← print("not cancelled")
  1
rel(name, outcome) ←
  _ ← task.spawn(ticker, RIGHTS)
  _ ← print("release fails")
  pause(quotient(1, length(text.words(""))))
run(unit) : Unit → Int ←
  _ ← task.spawn(bad, RIGHTS)
  task.bracket("a", work, rel)
main() : () → Int ← task.scope(run)
"#,
        "a works / release fails / division by zero [task root/0] / \
         secondary task failure at root (arithmetic): division by zero /   \
         cleanup (quotient): division by zero",
    );
}

/// `GROUP` defines `group`, the child that the parent cancels. Its own children must not
/// run after that, whatever the scheduler chooses.
const CANCELLED_GROUP: &str = r#"
chat(name, unit) : String × Unit → Int ←
  _ ← task.yield()
  _ ← print(f"{name} 1")
  _ ← task.yield()
  _ ← print(f"{name} 2")
  _ ← task.yield()
  1
nop(name, outcome) ← pause(1)
held(name, unit) : String × Unit → Int ← task.bracket(name, name ↦ chat(name, unit), nop)
GROUP
run(unit) ←
  child ← task.spawn(group, RIGHTS)
  _ ← task.yield()
  _ ← task.yield()
  _ ← task.yield()
  _ ← task.cancel(child)
  _ ← print("cancelled")
  _ ← task.join(child)
  _ ← print("joined")
  task.bracket("other", name ↦ 1, nop)
main() : () → Int ← task.scope(run)
quiet(output) : String → Bool ← text.find(output, "cancelled\njoined\n") ≠ None()
"#;

#[test]
fn cancelling_a_group_stops_its_children_at_once() {
    let nested = r#"inner(unit) : Unit → Int ← task.both(chat("a"), chat("b"), RIGHTS).0
group(unit) : Unit → Int ← task.both(inner, held("c"), RIGHTS).0"#;
    let flat = r#"group(unit) : Unit → Int ← task.both(BODY("a"), BODY("b"), RIGHTS).0"#;
    let groups = [
        flat.replace("BODY", "chat"),
        flat.replace("BODY", "held"),
        nested.into(),
    ];
    for body in groups {
        let source = CANCELLED_GROUP.replace("GROUP", &body);
        let program = Program::simulated(&source, "check quiet(sim.stdout())");
        let output = program.tessera(&["sim", "--seeds", "100"]);
        assert!(output.status.success(), "{body}: {output:?}");
    }
}

/// The sibling fails while the release waits for its helper.
#[test]
fn a_sibling_failing_during_a_release_spares_the_task_that_it_started() {
    check_failure(
        r#"
undo(unit) : Unit → Int ←
  _ ← pause(20000)
  _ ← print("undone")
  7
bad(unit) : Unit → Int ←
  _ ← pause(1000)
  quotient(1, length(text.words("")))
rel(name, outcome) ←
  got ← task.join(task.spawn(undo, RIGHTS))
  print(f"helped: {got ≠ None()}")
run(unit) ←
  _ ← task.spawn(bad, RIGHTS)
  task.bracket("a", name ↦ 1, rel)
main() : () → Int ← task.scope(run)
"#,
        "undone / helped: true / division by zero [task root/0]",
    );
}

/// Once the release has ended, a task that it started is like any other.
#[test]
fn a_task_that_outlives_its_release_can_be_cancelled() {
    check(
        r#"
nap(unit) : Unit → Option Int ←
  _ ← pause(200000)
  _ ← print("not cancelled")
  Some(1)
helper(unit) : Unit → Int ← match task.scope(unit ↦ task.join(task.spawn(nap, RIGHTS)))
  Some(_) → 1
  None → 0
rel(name, outcome) ←
  _ ← task.spawn(helper, RIGHTS)
  print("released")
child(unit) : Unit → Int ← task.scope(unit ↦ task.bracket("a", name ↦ 1, rel))
run(unit) ←
  start ← clock.monotonicNow()
  child ← task.spawn(child, RIGHTS)
  got ← task.joinUntil(child, clock.after(start, clock.milliseconds(5)))
  _ ← print("parent goes on")
  got.value
main() : () → Option Int ← task.scope(run)
"#,
        "released / parent goes on / ⟨result: None⟩",
    );
}

/// `deep` runs on the stack of the scope in `outer`, below the group that
/// the deadline cancels.
#[test]
fn cancelling_a_group_with_a_running_child_lets_it_stop() {
    let source = r#"
nap(unit) : Unit → Int ←
  _ ← pause(20000)
  1
quick(unit) : Unit → Int ← 1
deep(unit) : Unit → Int ←
  _ ← task.scope(unit ↦ task.join(task.spawn(nap, RIGHTS)))
  1
inner(unit) ←
  _ ← task.join(task.spawn(deep, RIGHTS))
  _ ← task.join(task.spawn(quick, RIGHTS))
  1
outer(unit) : Unit → Int ← task.scope(inner)
left(unit) : Unit → Int ← task.both(outer, quick, RIGHTS).0
group(unit) : Unit → Int ← task.both(left, hold("a"), RIGHTS).0
run(unit) ←
  child ← task.spawn(group, RIGHTS)
  task.joinUntil(child, clock.after(clock.monotonicNow(), clock.milliseconds(5))).value
main() : () → Option Int ← task.scope(run)
"#;
    check_simulated(
        source,
        "a works / a cancelled / a released / ⟨result: None⟩",
    );
    // Here the deadline passes before the task "a" gets its first turn.
    check_engines(source, "⟨result: None⟩");
}

/// The scope has failed, so the helper is cancelled when the release ends.
#[test]
fn a_helper_with_a_group_stops_when_its_release_ends() {
    check_failure(
        r#"
chat(name, unit) : String × Unit → Int ←
  _ ← pause(50000)
  _ ← print(f"{name} late")
  1
helper(unit) : Unit → Int ← task.both(chat("x"), chat("y"), RIGHTS).0
bad(unit) : Unit → Int ← quotient(1, length(text.words("")))
start(name, outcome) ←
  _ ← task.spawn(helper, RIGHTS)
  _ ← pause(1000)
  print("inner released")
slow(name, outcome) ←
  _ ← pause(150000)
  print("outer released")
run(unit) ←
  _ ← task.spawn(bad, RIGHTS)
  task.bracket("outer", name ↦ task.bracket("inner", work, start), slow)
main() : () → Int ← task.scope(run)
"#,
        "inner works / inner released / outer released / division by zero [task root/0]",
    );
}

/// An inner release has ended and left a helper behind. The outer release
/// still runs, so it also protects the helper from the deadline.
#[test]
fn an_outer_release_protects_what_an_inner_one_started() {
    check(
        r#"
quick(name) : String → Int ← 1
helper(unit) ←
  _ ← pause(30000)
  _ ← print("helper done")
  1
start(name, outcome) ←
  _ ← task.spawn(helper, RIGHTS)
  print("inner released")
slow(name, outcome) ←
  _ ← task.bracket("inner", quick, start)
  _ ← pause(60000)
  print("outer released")
child(unit) ← task.bracket("outer", quick, slow)
run(unit) ←
  t ← task.spawn(u ↦ task.scope(child), RIGHTS)
  r ← task.joinUntil(t, clock.after(clock.monotonicNow(), clock.nanoseconds(10000000)))
  print(f"{r.timedOut}")
main() : () → Unit ← task.scope(run)
"#,
        "inner released / helper done / outer released / true / ⟨result: ()⟩",
    );
}

/// The deadline comes while the release joins `a`, which waits for a message.
/// `a` is older than the release, so it is cancelled and the join can end.
#[test]
fn cancelling_a_release_reaches_the_older_task_that_it_joins() {
    check(
        r#"
nap(unit) ←
  _ ← pause(40000)
  1
late(sender, unit) ←
  n ← task.scope(nap)
  _ ← task.send(sender, 7)
  n
wait(receiver, unit) ←
  _ ← task.receive(receiver)
  2
empty(ticket) ← 0
close(ticket, outcome) ←
  _ ← print("release joins")
  got ← task.join(ticket)
  print(f"released, none: {got = None()}")
inner(unit) ←
  link ← task.channel(1, 0)
  a ← task.spawn(wait(link.receiver), RIGHTS)
  _ ← task.spawn(late(link.sender), RIGHTS)
  task.bracket(a, empty, close)
child(unit) : Unit → Int ← task.scope(inner)
run(unit) ←
  ticket ← task.spawn(child, RIGHTS)
  got ← task.joinUntil(ticket, clock.after(clock.monotonicNow(), clock.milliseconds(10)))
  got.timedOut
main() : () → Bool ← task.scope(run)
"#,
        "release joins / released, none: true / ⟨result: true⟩",
    );
}

/// They do not have to wait for the release.
#[test]
fn older_tasks_release_beside_the_release() {
    check(
        r#"
quick(name, outcome) ←
  _ ← pause(500)
  print(f"{name} released")
inner(unit) ←
  _ ← task.spawn(hold("older"), RIGHTS)
  task.bracket("a", work, quick)
child(unit) : Unit → Int ← task.scope(inner)
run(unit) ←
  ticket ← task.spawn(child, RIGHTS)
  got ← task.joinUntil(ticket, clock.after(clock.monotonicNow(), clock.milliseconds(10)))
  got.timedOut
main() : () → Bool ← task.scope(run)
"#,
        "a works / older works / older cancelled / a released / older released / ⟨result: true⟩",
    );
}

/// `x` lets its sibling run while it releases, and is the only one cancelled.
#[test]
fn a_release_that_yields_spares_its_siblings() {
    check(
        r#"
polite(name, outcome) ←
  _ ← task.yield()
  print(f"{name} released")
x(unit) : Unit → Int ← task.bracket("x", work, polite)
y(unit) : Unit → Int ←
  _ ← pause(30000)
  _ ← print("y finished")
  5
run(unit) ←
  a ← task.spawn(x, RIGHTS)
  b ← task.spawn(y, RIGHTS)
  _ ← pause(10000)
  _ ← task.cancel(a)
  first ← task.join(a)
  (first, task.join(b))
main() : () → (Option Int, Option Int) ← task.scope(run)
"#,
        "x works / x released / y finished / ⟨result: (None, Some(5))⟩",
    );
}

/// The workers never end, so only the deadline of the task around them ends
/// this program. The release does not wait for them.
#[test]
fn endless_workers_end_at_the_deadline_during_a_release() {
    check(
        r#"
request(unit) : Unit → Int ←
  _ ← pause(10000)
  1
handle(n) : Int → Int ← n + task.scope(request)
serve(unit) : Unit → Int ← iterate(handle, 1000000000, 0)
inner(unit) ←
  _ ← task.spawn(serve, RIGHTS)
  _ ← task.spawn(serve, RIGHTS)
  task.bracket("a", work, settle)
child(unit) : Unit → Int ← task.scope(inner)
run(unit) ←
  ticket ← task.spawn(child, RIGHTS)
  got ← task.joinUntil(ticket, clock.after(clock.monotonicNow(), clock.milliseconds(25)))
  got.timedOut
main() : () → Bool ← task.scope(run)
"#,
        "a works / a cancelled / a released / ⟨result: true⟩",
    );
}
