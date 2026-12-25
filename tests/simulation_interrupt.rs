//! `tessera sim --interrupt`: time passes at one event, or one effect fails,
//! and a check must still hold.
use serde_json::Value;
use std::process::{Command, Output};

const SHIP: &str = r#"use std.task as task
use std.time as clock
use std.text as text
use std.io (printOrFail as print)

ship(unit) : Unit → Int ←
  _ ← print("reserve")
  _ ← clock.sleep(clock.nanoseconds(50))
  _ ← print("confirm")
  1

has(output, word) : String × String → Bool ← text.find(output, word) ≠ None()
wholeEffect(output) : String → Bool ← has(output, "reserve") = has(output, "confirm")
"#;

const DEADLINE: &str = r#"
run(unit) ←
  start ← clock.monotonicNow()
  child ← task.spawn(ship, ["io.stdout", "time.timer"])
  task.joinUntil(child, clock.after(start, clock.nanoseconds(100))).value

main() : () → Option Int ← task.scope(run)
"#;

const JOIN: &str = r#"
run(unit) ←
  child ← task.spawn(ship, ["io.stdout", "time.timer"])
  task.join(child)

main() : () → Option Int ← task.scope(run)
"#;

/// `both` cancels the sibling of a task that fails.
const SIBLINGS: &str = r#"
audit(unit) : Unit → Int ←
  _ ← clock.sleep(clock.nanoseconds(20))
  _ ← print("audited")
  1

main() : () → Int ←
  both ← task.both(ship, audit, ["io.stdout", "time.timer"])
  both.0 + both.1
"#;

const LOST: &str = r#"
consume(receiver, unit) ←
  _ ← task.receive(receiver)
  _ ← print("handled a")
  _ ← clock.sleep(clock.nanoseconds(50))
  _ ← task.receive(receiver)
  _ ← print("handled b")
  1

run(unit) ←
  ends ← task.channel(3, "")
  child ← task.spawn(consume(ends.receiver), ["time.timer", "io.stdout"])
  _ ← task.send(ends.sender, "a")
  _ ← task.send(ends.sender, "b")
  start ← clock.monotonicNow()
  task.joinUntil(child, clock.after(start, clock.nanoseconds(100))).value

main() : () → Option Int ← task.scope(run)

bothHandled(output) : String → Bool ← has(output, "handled a") and has(output, "handled b")
"#;

struct Program {
    path: std::path::PathBuf,
    _dir: tempfile::TempDir,
}

impl Program {
    fn new(main: &str, expect: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("main.tes");
        let sim = format!(
            r#"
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
    {}
"#,
            expect.replace('\n', "\n    ")
        );
        std::fs::write(&path, format!("{SHIP}{main}{sim}")).unwrap();
        Self { path, _dir: dir }
    }

    fn sim(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_tessera"))
            .arg("sim")
            .arg(&self.path)
            .args(args)
            .output()
            .unwrap()
    }
}

const WHOLE: &str = "check wholeEffect(sim.stdout())";

fn json(output: &Output) -> Value {
    serde_json::from_slice(&output.stdout).unwrap_or_else(|error| panic!("{error}: {output:?}"))
}

/// The interruption report of the only case, without counting baseline runs.
fn sweep(program: &Program, args: &[&str]) -> (Option<i32>, Value) {
    let output = program.sim(&[&["--interrupt", "--json"], args].concat());
    let report = json(&output)["cases"][0]["interruptions"].take();
    (output.status.code(), report)
}

fn failing(report: &Value, kind: &str) -> Vec<Value> {
    let trials = report["trials"].as_array().unwrap();
    let mut found = trials.clone();
    found.retain(|trial| trial["interruption"]["kind"] == kind);
    found
}

/// The lines where tasks were cancelled; null before a task started.
fn cancelled_lines(trials: &[Value]) -> Vec<Value> {
    let tasks = trials
        .iter()
        .filter_map(|trial| trial["cancelled"].as_array())
        .flatten();
    let mut lines: Vec<_> = tasks.map(|task| task["site"]["line"].clone()).collect();
    lines.dedup();
    lines
}

/// The line of the only statement in `main` that contains `text`.
fn line(program: &Program, text: &str) -> usize {
    let source = std::fs::read_to_string(&program.path).unwrap();
    source.lines().position(|line| line.contains(text)).unwrap() + 1
}

#[test]
fn a_delay_past_the_deadline_finds_the_half_effect_that_seeds_miss() {
    let expect = format!("{WHOLE}\nsim.output(outcome) = \"⟨result: Some(1)⟩\"");
    let program = Program::new(DEADLINE, &expect);
    assert_eq!(program.sim(&["--seeds", "100"]).status.code(), Some(0));
    let (code, report) = sweep(&program, &[]);
    assert_eq!(code, Some(1));
    let delays = failing(&report, "delay");
    assert!(!delays.is_empty());
    let sleep = line(&program, "nanoseconds(50)");
    assert_eq!(cancelled_lines(&delays), [sleep]);
    assert_eq!(delays[0]["cancelled"][0]["task"], serde_json::json!([0]));
}

#[test]
fn an_accepted_message_is_lost_at_the_line_that_waited() {
    let program = Program::new(LOST, "check bothHandled(sim.stdout())");
    assert_eq!(program.sim(&["--seeds", "100"]).status.code(), Some(0));
    let (_, report) = sweep(&program, &[]);
    let sleep = 12 + LOST.lines().position(|line| line.contains("50")).unwrap() + 2;
    let lines = cancelled_lines(&failing(&report, "delay"));
    assert_eq!(lines, [Value::Null, sleep.into()]);
}

#[test]
fn a_plain_join_is_never_cancelled() {
    // An error before `confirm` ends the whole run, which a check can accept.
    let program = Program::new(
        &format!(
            "{JOIN}\ndone(result, output) : Option String × String → Bool ← result = None() or wholeEffect(output)\n"
        ),
        "check done(sim.output(outcome), sim.stdout())",
    );
    let (code, report) = sweep(&program, &["--seeds", "20"]);
    assert_eq!(code, Some(0), "{report}");
    assert_eq!(report["cancelling"], 0);
    assert_eq!(report["failures"], 40);
}

#[test]
fn a_failed_effect_cancels_its_sibling() {
    let program = Program::new(SIBLINGS, WHOLE);
    let (code, report) = sweep(&program, &[]);
    assert_eq!(code, Some(1));
    assert!(failing(&report, "delay").is_empty(), "{report}");
    let failures = failing(&report, "fail");
    let sleep = line(&program, "nanoseconds(50)");
    assert_eq!(cancelled_lines(&failures), [sleep]);
}

#[test]
fn a_group_deadline_inside_a_child_is_passed() {
    let main = r#"
quick(unit) : Unit → Int ← 1

group(unit) ←
  start ← clock.monotonicNow()
  _ ← task.bothUntil(ship, quick, ["io.stdout", "time.timer"], clock.after(start, clock.nanoseconds(100)))
  1

run(unit) ←
  child ← task.spawn(group, ["io.stdout", "time.timer", "time.monotonic"])
  task.join(child)

main() : () → Option Int ← task.scope(run)
"#;
    let program = Program::new(main, WHOLE);
    let (code, report) = sweep(&program, &[]);
    assert_eq!(code, Some(1), "{report}");
    let delays = failing(&report, "delay");
    let ship = serde_json::json!([0, 0]);
    let cut = |trial: &Value| trial["cancelled"][0]["task"] == ship;
    assert!(!delays.is_empty() && delays.iter().all(cut), "{report}");
}

/// Moving the clock past two deadlines wakes every task that is due.
#[test]
fn a_delay_past_an_outer_join_wakes_other_sleepers() {
    let main = r#"
grand(unit) : Unit → Int ←
  _ ← clock.sleep(clock.nanoseconds(200))
  1

inner(unit) ←
  child ← task.spawn(grand, ["time.timer"])
  task.join(child)

nested(unit) : Unit → Int ←
  _ ← task.scope(inner)
  1

sibling(unit) : Unit → Int ←
  _ ← clock.sleep(clock.nanoseconds(150))
  1

run(unit) ←
  start ← clock.monotonicNow()
  other ← task.spawn(sibling, ["time.timer"])
  _ ← clock.sleep(clock.nanoseconds(10))
  child ← task.spawn(nested, ["time.timer"])
  _ ← task.joinUntil(child, clock.after(start, clock.nanoseconds(100)))
  task.join(other)

main() : () → Option Int ← task.scope(run)

both(now) : Int → Bool ← now < 100
"#;
    let program = Program::new(
        &main.replace("now < 100", "now ≥ 150"),
        "check both(sim.now())",
    );
    let (code, report) = sweep(&program, &[]);
    assert_eq!(code, Some(0), "{report}");
    assert!(report["cancelling"].as_u64().unwrap() > 0);

    // The owner of a nested scope is reported at the join, not at the scope.
    let program = Program::new(main, "check both(sim.now())");
    let output = program.sim(&["--delay", "9:101", "--json"]);
    let trial = json(&output)["cases"][0]["trials"][0].take();
    let owner = trial["cancelled"].as_array().unwrap().iter();
    let mut owner = owner.filter(|task| task["task"] == serde_json::json!([1]));
    let join = line(&program, "task.join(child)");
    assert_eq!(owner.next().unwrap()["site"]["line"], join, "{trial}");
}

/// A group whose last child finishes after the deadline has timed out.
#[test]
fn a_group_can_finish_its_work_and_still_time_out() {
    let main = r#"
work(unit) : Unit → Int ←
  _ ← print("done")
  1

quick(unit) : Unit → Int ← 1

main() : () → Unit ←
  start ← clock.monotonicNow()
  both ← task.bothUntil(work, quick, ["io.stdout"], clock.after(start, clock.nanoseconds(100)))
  match both
    Some(_) → print("some")
    None → print("none")

agree(output) : String → Bool ← not (has(output, "done") and has(output, "none"))
"#;
    let program = Program::new(main, "check agree(sim.stdout())");
    let (code, report) = sweep(&program, &[]);
    assert_eq!(code, Some(1), "{report}");
    assert!(!failing(&report, "delay").is_empty());
}

#[test]
fn a_failure_in_an_error_handler_is_reported() {
    let main = r#"
recover(n) : Int → Int ← toInt(toI64(9223372036854775807) + 1 - toI64(n))

main() : () → Int ←
  match io.print("a")
    Ok(_) → 1
    Err(_) → recover(0)

any(output) : String → Bool ← true
"#;
    let program = Program::new(
        &main.replace("io.print", "tryPrint"),
        "check any(sim.stdout())",
    );
    let source = std::fs::read_to_string(&program.path).unwrap();
    let import = "use std.io (printOrFail as print, print as tryPrint)";
    let source = source.replace("use std.io (printOrFail as print)", import);
    std::fs::write(&program.path, source).unwrap();
    let (code, report) = sweep(&program, &[]);
    assert_eq!(code, Some(1), "{report}");
    assert_eq!(failing(&report, "fail").len(), 1);
}

/// The scenario's own fault ends `main` after it handled the injected one.
#[test]
fn a_later_fault_of_the_scenario_is_not_hidden() {
    let main = r#"
main() : () → Int ←
  match tryPrint("a")
    Ok(_) → 1
    Err(_) →
      _ ← print("b")
      2

any(output) : String → Bool ← true
"#;
    let program = Program::new(main, "check any(sim.stdout())");
    let source = std::fs::read_to_string(&program.path).unwrap();
    let import = "use std.io (printOrFail as print, print as tryPrint)";
    let source = source
        .replace("use std.io (printOrFail as print)", import)
        .replace(
            "  run\n",
            "  fault\n    at 2 stdout() fails Unavailable\n  run\n",
        );
    std::fs::write(&program.path, source).unwrap();
    let (code, report) = sweep(&program, &[]);
    assert_eq!(code, Some(1), "{report}");
    assert_eq!(failing(&report, "fail").len(), 1);
}

#[test]
fn a_reported_interruption_replays() {
    let program = Program::new(DEADLINE, WHOLE);
    let (_, report) = sweep(&program, &["--seeds", "3"]);
    // The last of each kind is from the last seed.
    for kind in ["delay", "fail"] {
        let trial = failing(&report, kind).pop().unwrap();
        let interruption = &trial["interruption"];
        let event = &interruption["event"];
        let (option, value) = match interruption["kind"].as_str().unwrap() {
            "delay" => ("--delay", format!("{event}:{}", interruption["until"])),
            _ => ("--fail", event.to_string()),
        };
        let seed = trial["seed"].to_string();
        let output = program.sim(&["--seed", &seed, option, &value, "--json"]);
        assert_eq!(output.status.code(), Some(1));
        assert_eq!(json(&output)["cases"][0]["trials"][0], trial);
    }
    let missed = program.sim(&["--fail", "999"]);
    assert_eq!(missed.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&missed.stdout).contains("did not reach"));
}

#[test]
fn a_sweep_that_stops_at_its_limit_is_not_a_pass() {
    let program = Program::new(SIBLINGS, "check has(sim.stdout(), \"\")");
    assert_eq!(
        program.sim(&[]).status.code(),
        Some(1),
        "literals are not arguments"
    );
    let main = format!("{SIBLINGS}\nany(output) : String → Bool ← true\n");
    let program = Program::new(&main, "check any(sim.stdout())");
    let (code, report) = sweep(&program, &["--limit", "3"]);
    assert_eq!(code, Some(2), "{report}");
    let found = report["found"].as_u64().unwrap();
    assert!(found > 3);
    let (code, report) = sweep(&program, &["--limit", &found.to_string()]);
    assert_eq!(code, Some(0), "{report}");
}

#[test]
fn an_interrupted_run_needs_a_check() {
    let program = Program::new(DEADLINE, "sim.now() = 50");
    let output = program.sim(&["--interrupt"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("need a 'check function(...)' line"));
    assert_eq!(program.sim(&["--fail", "2"]).status.code(), Some(1));
    let program = Program::new(DEADLINE, "check has(sim.stdout())");
    assert_eq!(program.sim(&[]).status.code(), Some(1));
}

/// The undo is whole when it is the only thing that goes wrong. Only a
/// second interruption, after the task was cancelled, can break it.
#[test]
fn a_pair_of_interruptions_reaches_a_cleanup_and_replays() {
    let main = r#"
undo(name, outcome) ← match outcome
  Ok(_) → print("confirm")
  Err(_) →
    _ ← print("undo")
    print("undone")

order(unit) : Unit → Int ← task.bracket("order", name ↦ pack(name), undo)

pack(name) : String → Int ←
  _ ← clock.sleep(clock.nanoseconds(50))
  1

run(unit) ←
  start ← clock.monotonicNow()
  child ← task.spawn(order, ["io.stdout", "time.timer"])
  task.joinUntil(child, clock.after(start, clock.nanoseconds(100))).value

main() : () → Option Int ← task.scope(run)

undone(output) : String → Bool ← has(output, "undo\n") = has(output, "undone")
"#;
    let program = Program::new(main, "check undone(sim.stdout())");
    let (code, report) = sweep(&program, &[]);
    assert_eq!(code, Some(0), "{report}");
    let (code, report) = sweep(&program, &["--pairs"]);
    assert_eq!(code, Some(1), "{report}");
    let trial = &report["trials"][0];
    let (delay, fail) = (&trial["interruption"], &trial["second_interruption"]);
    let delay = format!("{}:{}", delay["event"], delay["until"]);
    let output = program.sim(&[
        "--delay",
        &delay,
        "--fail",
        &fail["event"].to_string(),
        "--json",
    ]);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(&json(&output)["cases"][0]["trials"][0], trial);
}

/// The program asks itself to stop. No order of the tasks, and no delay, may
/// cut off the work of a serve loop or leave one running.
#[test]
fn serve_loops_finish_their_work_in_every_order() {
    let main = r#"
next(start, n, unit) ←
  _ ← clock.sleep(clock.nanoseconds(n))
  clock.asNanoseconds(clock.since(clock.monotonicNow(), start))

handle(name, elapsed) ←
  _ ← print(f"{name} begins")
  _ ← clock.sleep(clock.nanoseconds(4))
  _ ← print(f"{name} ends")
  if elapsed ≥ 30 then task.requestStop() else ()

stopped(name, reason) ← print(f"{name} stopped")

loop(start, name, n, unit) ← task.serve(next(start, n), handle(name), stopped(name))

main() : () → Int ←
  start ← clock.monotonicNow()
  rights ← ["io.stdout", "time.timer", "time.monotonic"]
  _ ← task.both(loop(start, "a", 10), loop(start, "b", 7), rights)
  1

count(output, line) : String × String → Int ← match text.split(output, line)
  Ok(parts) → length(parts)
  Err(_) → 0

whole(output, name) : String × String → Bool ←
  count(output, f"{name} begins") = count(output, f"{name} ends") and has(output, f"{name} stopped")
bothWhole(output) : String → Bool ← whole(output, "a") and whole(output, "b")
"#;
    let program = Program::new(main, "check bothWhole(sim.stdout())");
    let output = program.sim(&["--schedules", "40"]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
}
