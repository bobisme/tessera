//! `task.bracket` in packaged builds, against `tessera run` on one clock: what
//! only matters where the body and the release are functions of their own.
//! `task_bracket.rs` and `task_cancellation.rs` compare many more programs.
#![cfg(all(
    feature = "native-cranelift",
    target_os = "linux",
    target_env = "gnu",
    target_arch = "x86_64"
))]

#[path = "support/same_clock.rs"]
mod same_clock;

use same_clock::{
    BREAKS, GRANTS, SLOW, STILL, Shipped,
    packaged::{self, Packaged, call, text},
    slowly,
};
use std::process::Command;

const HEAD: &str = r#"use std.task as task
use std.task (Failed, Cancelled)
use std.time as clock
use std.seq as seq
use std.math (remainder)
use std.io (printOrFail as print)

pub type T ← Leaf | Node(T, Int, T)

rest(n) : Int → Unit ← clock.sleep(clock.nanoseconds(n))

said(outcome) ← match outcome
  Ok(_) → "ok"
  Err(Failed) → "failed"
  Err(Cancelled) → "cancelled"

undo(name, outcome) ←
  _ ← print(f"{name} {said(outcome)}")
  _ ← rest(3)
  print(f"{name} released")

got(value) : Option Int → Int ← match value
  Some(n) → n
  None → 1000

nap(name, n, unit) : String × Int × Unit → Int ←
  _ ← rest(n)
  _ ← print(name)
  n

top(t) : T → Int ← match t
  Leaf → 0
  Node(_, v, _) → v
"#;

const RIGHTS: &str = r#"["io.stdout", "time.timer", "time.monotonic"]"#;

/// A name, a program and the arguments that it runs with.
type Case<'a> = (&'a str, &'a str, &'static [&'static str]);

fn compare(cases: &[Case<'_>]) {
    let packaged = Packaged::new();
    packaged::each(cases, |&(name, body, inputs)| {
        let body = format!("{HEAD}{body}").replace("RIGHTS", RIGHTS);
        let program = Shipped::native(&packaged, name, &body);
        for input in inputs {
            program.compare(STILL, input, &GRANTS);
            program.compare(STILL, input, &[&GRANTS[..], &["--json"]].concat());
        }
    });
}

/// These programs open no scope. Values of every kind go into the body and the
/// release, and out again.
#[test]
fn brackets_work_without_tasks() {
    compare(&[
        (
            "values",
            r#"
use std.collections as c
made(scale, n, held) ← (seq.append(held.0, [scale.label]), ⟨a: held.1 * scale.by ∥ b: if n > 2 then Some(scale.label) else None()⟩, c.mapFromEntries([("n", n)]))
shown(scale, held, outcome) ← match outcome
  Ok(v) → print(f"{length(held.0)} of {length(v.0)}, {v.1.a}, {v.1.b}, {c.mapEntries(v.2)}, {scale.label}")
  Err(_) → print("no value")
main(n) : Int → (Seq String, ⟨a: Int ∥ b: Option String⟩, Map String Int) ←
  words ← map(i ↦ f"word {i}", seq.range(0, n))
  scale ← ⟨by: n + 1 ∥ label: "scaled"⟩
  task.bracket((words, n), made(scale, n), shown(scale))
"#,
            &["0", "3"],
        ),
        (
            "recursive",
            r#"
grow(n) : Int → T ← fold((t, i) ↦ if remainder(i, 2) = 0 then Node(t, i, Leaf()) else Node(Leaf(), i, t), Leaf(), seq.range(0, n))
shown(t, held, outcome) ← match outcome
  Ok(v) → print(f"{top(held)} in {top(v)} beside {top(t)}")
  Err(_) → print("no value")
main(n) : Int → (T, T) ←
  t ← grow(n)
  made ← task.bracket(t, held ↦ Node(held, n, held), shown(t))
  (made, t)
"#,
            &["0", "5"],
        ),
        (
            "in-a-loop",
            r#"
step(total, i) ← total + task.bracket(i, k ↦ quotient(12, 4 - k), undo2(f"step {i}"))
undo2(name, k, outcome) ← undo(f"{name} of {k}", outcome)
main(n) : Int → Int ← fold(step, 0, seq.range(0, n))
"#,
            &["0", "3", "6"],
        ),
        // The value of the body is used after the release, which has it too.
        (
            "shared-value",
            r#"
longer(n, unit, outcome) ← match outcome
  Ok(v) → print(f"{seq.append(v, [n])}")
  Err(_) → print("no value")
main(n) : Int → (Seq Int, Seq Int) ←
  xs ← task.bracket((), u ↦ seq.range(0, n), longer(n))
  (seq.append(xs, [7]), xs)
"#,
            &["0", "4"],
        ),
    ]);
}

/// Without a value, the release reads a row of zeros, also for the parts of a
/// recursive type. It can be compared and stored like any other. A Result is no
/// key, so nothing hashes it.
#[test]
fn releases_compare_and_store_their_outcome() {
    // The type of the value, the value for a number, and another one.
    let types = [
        (
            "box",
            "T",
            "Node(Leaf(), n, Node(Leaf(), 1, Leaf()))",
            "Leaf()",
        ),
        (
            "boxes",
            "Seq T",
            "[Node(Leaf(), n, Leaf()), Leaf()]",
            "[Leaf()]",
        ),
        ("below-a-seq", "J", "Arr([Null(), Arr([Num(n)])])", "Null()"),
    ];
    let programs = types.map(|(name, kind, value, other)| {
        let body = r#"
pub type J ← Null | Num(Int) | Arr(Seq J)
value(n) : Int → KIND ← VALUE
other(n) : Int → KIND ← OTHER
used(name, n, outcome) : String × Int × Result (KIND) task.Stopped → Unit ←
  same ← (outcome = Ok(value(n)), outcome = Ok(other(n)), outcome = Err(Failed()), outcome = Err(Cancelled()))
  all ← [outcome, Ok(value(n)), Err(Failed()), Err(Cancelled()), outcome]
  _ ← print(f"{name} {same} {map(x ↦ x = outcome, all)} {[all, all] = [all, [outcome]]}")
  print(f"{all[4]} {all = [outcome, Ok(value(n)), Err(Failed()), Err(Cancelled()), all[0]]} {seq.contains(outcome, all)}")
work(n, held) : Int × String → KIND ←
  _ ← rest(n)
  if quotient(6, 4 - n) = 0 then other(n) else value(n)
# The body of the inner bracket is cancelled inside the release of the outer one,
# with another type. The outer release uses its own outcome only after that.
inner(n, held, outcome) : Int × String × Result (Int, Seq T) task.Stopped → Unit ← print(f"{held} {outcome = Err(Cancelled())} {map(x ↦ x = outcome, [outcome, Err(Failed()), Ok((n, [Leaf()]))])}")
nested(name, n, held, outcome) ←
  child ← task.spawn(unit ↦ task.bracket("inner", late(n), inner(n)), RIGHTS)
  _ ← rest(2)
  _ ← task.cancel(child)
  _ ← print(f"{task.join(child)}")
  used(name, n, outcome)
late(n, held) : Int × String → (Int, Seq T) ←
  _ ← rest(50)
  (n, [Leaf()])
inTask(n, unit) : Int × Unit → KIND ← task.bracket("held", work(n), (held, outcome) ↦ used("task", n, outcome))
within(n, unit) : Int × Unit → KIND ← task.bracket("held", work(n), (held, outcome) ↦ task.scope(unit ↦ nested("nested", n, held, outcome)))
stopped(n, unit) ←
  a ← task.spawn(inTask(n), RIGHTS)
  b ← task.spawn(within(n), RIGHTS)
  _ ← rest(2)
  _ ← task.cancel(a)
  _ ← task.cancel(b)
  (task.join(a), task.join(b))
main(n) : Int → (Option (KIND), Option (KIND)) ←
  if n = 0 then (Some(inTask(n, ())), Some(within(n, ())))
  else if n = 4 then (Some(within(n, ())), None())
  else task.scope(stopped(n))
"#;
        let body = body.replace("KIND", kind);
        (name, body.replace("VALUE", value).replace("OTHER", other))
    });
    let cases = programs.each_ref().map(|(name, body)| -> Case<'_> {
        // It returns, is cancelled and fails.
        (name, body, &["0", "3", "4"])
    });
    compare(&cases);
}

/// `?` ends the body, not the function around the bracket.
#[test]
fn a_body_that_returns_early_is_released() {
    compare(&[(
        "early",
        r#"
even(n) : Int → Result Int String ← if remainder(n, 2) = 0 then Ok(n) else Err(f"{n} is odd")
half(n) : Int → Result Int String ←
  m ← even(n)?
  _ ← print("even")
  Ok(quotient(m, 2))
quarter(n) : Int → Result Int String ←
  h ← task.bracket("first", name ↦ half(n), undo)?
  _ ← print(f"half {h}")
  q ← task.bracket("second", name ↦ half(h), undo)?
  Ok(q)
main(n) : Int → Result Int String ← quarter(n)
"#,
        &["3", "6", "8"],
    )]);
}

/// The text of each failure, and which comes first when the release fails too.
#[test]
fn failures_print_in_the_same_order() {
    compare(&[
        (
            "alone",
            r#"
bad(what, n) : String × Int → Int ← quotient(n, length(what) - 3)
fails(what, name, outcome) ←
  _ ← print(f"{name} {said(outcome)}")
  _ ← rest(bad(what, 1))
  print(f"{name} released")
main(n) : Int → Int ←
  if n = 0 then task.bracket("body fails", x ↦ bad("abc", n), undo)
  else if n = 1 then task.bracket("release fails", x ↦ n, fails("abc"))
  else if n = 2 then task.bracket("both fail", x ↦ [1, 2][n], fails("abc"))
  else if n = 3 then task.bracket("outer", x ↦ task.bracket("inner", y ↦ [1, 2][n], fails("abc")), undo)
  else if n = 4 then task.bracket("outer", x ↦ task.bracket("inner", y ↦ [1, 2][n], fails("abc")), fails("abc"))
  else task.bracket("outer", x ↦ task.bracket("inner", y ↦ n, fails("four")), fails("four"))
"#,
            &["0", "1", "2", "3", "4", "5"],
        ),
        (
            "in-tasks",
            r#"
bad(what, n) : String × Int → Int ← quotient(n, length(what) - 3)
fails(what, name, outcome) ←
  _ ← print(f"{name} {said(outcome)}")
  _ ← rest(bad(what, 1))
  print(f"{name} released")
held(name, delay, unit) : String × Int × Unit → Int ← task.bracket(name, x ↦ nap(name, delay, ()), fails("abc"))
broken(delay, unit) : Int × Unit → Int ←
  _ ← rest(delay)
  bad("abc", delay)
cancels(unit) ←
  a ← task.spawn(held("a", 90), RIGHTS)
  b ← task.spawn(held("b", 90), RIGHTS)
  _ ← rest(2)
  _ ← task.cancel(a)
  got(task.join(a)) + got(task.join(b))
main(n) : Int → Int ←
  if n = 0 then task.both(held("left", 90), broken(4), RIGHTS).0
  else if n = 1 then task.both(held("left", 1), held("right", 1), RIGHTS).0
  else if n = 2 then task.scope(cancels)
  else task.bracket("around", x ↦ task.scope(cancels), fails("abc"))
"#,
            &["0", "1", "2", "3"],
        ),
    ]);
}

/// A body that stops closes the scopes and groups that it has opened, and none
/// around the bracket.
#[test]
fn a_body_closes_only_its_own_scopes() {
    compare(&[(
        "scopes",
        r#"
broken(n, unit) : Int × Unit → Int ←
  _ ← task.spawn(nap("inside", 2), RIGHTS)
  _ ← task.spawn(unit ↦ task.bracket("child", name ↦ nap("never", 90, ()), undo), RIGHTS)
  _ ← rest(4)
  if n = 0 then quotient(1, n) else n
# The older task still runs when the body has failed, and gives its value.
joins(older, name, outcome) ←
  _ ← print(f"{name} {said(outcome)}")
  print(f"joined {got(task.join(older))}")
run(n, unit) : Int × Unit → Int ←
  older ← task.spawn(nap("older", 9), RIGHTS)
  link ← task.channel(1, 0)
  _ ← discard(task.send(link.sender, 5))
  v ← task.bracket("body", name ↦ task.scope(broken(n)), joins(older))
  v + got(task.receive(link.receiver))
main(n) : Int → Int ← task.scope(run(n))
"#,
        &["0", "1"],
    )]);
}

/// A release protects the tasks that it starts, but only until it ends. If it
/// fails, the scope around it cancels them.
#[test]
fn a_failed_release_protects_nothing_any_more() {
    compare(&[(
        "left-behind",
        r#"
later(unit) : Unit → Int ←
  _ ← print("child begins")
  nap("child ends", 50, ())
fails(name, outcome) ←
  _ ← task.spawn(later, RIGHTS)
  _ ← rest(2)
  print(f"{quotient(1, 0)}")
main(n) : Int → Int ←
  if n = 0 then task.scope(unit ↦ task.bracket("a", x ↦ 1, fails))
  else task.bracket("outer", y ↦ task.scope(unit ↦ task.bracket("a", x ↦ 1, fails)), undo)
"#,
        &["0", "1"],
    )]);
}

/// Only a program that holds something goes on after a signal, to release it.
/// The signal comes while the program works, before its bracket or after it.
#[test]
fn a_signal_outside_brackets_ends_the_program_at_once() {
    let packaged = Packaged::new();
    let body = format!(
        "{HEAD}{}",
        r#"
work(name) ←
  _ ← clock.wallNow()
  print(f"{name} goes on")
close(name, outcome) ← print(f"{name} {said(outcome)}")
main(n) : Int → Int ←
  _ ← if n = 0 then work("before") else ()
  _ ← task.bracket("a", name ↦ print("body"), close)
  _ ← if n = 1 then work("after") else ()
  n
"#
    );
    let program = Shipped::native(&packaged, "outside", &body);
    for (input, printed) in [("0", ""), ("1", "body\na ok\n")] {
        let run = program.compare_stopped(input, &[2]);
        assert!(run.stopped, "{input}");
        assert_eq!(run.stdout, printed, "{input}");
    }
}

const SEVERAL: &str = r#"
slow(name, outcome) ←
  _ ← print(f"{name} {said(outcome)}")
  _ ← rest(20)
  print(f"{name} released")
held(name, unit) : String × Unit → Int ← task.bracket(name, x ↦ nap(x, 50, ()), slow)
main(n) : Int → Int ←
  if n = 0 then held("a", ())
  else if n = 1 then task.bracket("outer", x ↦ held("inner", ()), slow)
  else task.both(held("left"), held("right"), RIGHTS).0
"#;

/// The first signal cancels, and the next ends the program at once, also in the
/// middle of a release.
#[test]
fn a_second_signal_does_not_wait_for_a_release() {
    let packaged = Packaged::new();
    let body = format!("{HEAD}{SEVERAL}").replace("RIGHTS", RIGHTS);
    let mut program = Shipped::native(&packaged, "several", &slowly(&body));
    program.unit = SLOW;
    for (input, signals, releases) in [
        ("0", &[5][..], 1),
        ("0", &[5, 24], 0),
        ("0", &[5, 25], 0),
        ("0", &[5, 26], 1),
        ("0", &[5, 6, 7], 0),
        ("1", &[5, 24], 0),
        ("1", &[5, 26], 1),
        ("1", &[5, 44, 45], 1),
        ("1", &[5, 46], 2),
        ("2", &[5, 6], 0),
        ("2", &[5, 30], 2),
    ] {
        let run = program.compare_stopped(input, signals);
        let seen = run.stdout.matches(" released\n").count();
        assert!(run.stopped, "{input} {signals:?}");
        assert_eq!(seen, releases, "{input} {signals:?}\n{}", run.stdout);
    }
}

/// `timeout` and some script runners send one request twice. Less than 100 ms
/// after the last signal, another one is a repeat.
#[test]
fn a_repeat_of_a_signal_is_no_second_one() {
    let packaged = Packaged::new();
    let body = format!("{HEAD}{SEVERAL}")
        .replace("RIGHTS", RIGHTS)
        .replace("clock.nanoseconds(", "clock.milliseconds(50 * ");
    let mut program = Shipped::native(&packaged, "repeated", &body);
    program.unit = 1_000_000;
    // Each repeat counts from the one before it.
    for (signals, released) in [
        (&[200, 200][..], true),
        (&[200, 299], true),
        (&[200, 299, 398], true),
        (&[200, 300], false),
        (&[200, 299, 399], false),
    ] {
        let run = program.compare_stopped("0", signals);
        assert!(run.stopped, "{signals:?}");
        let seen = run.stdout.contains("a released\n");
        assert_eq!(seen, released, "{signals:?}\n{}", run.stdout);
    }
}

/// A task that releases can be cancelled, waits in every way that there is, and
/// its own deadlines count, but none from outside.
#[test]
fn a_release_can_wait_in_every_way() {
    compare(&[(
        "waits",
        r#"
soon(n) ← clock.after(clock.monotonicNow(), clock.nanoseconds(n))
give(to, unit) ←
  _ ← rest(2)
  _ ← discard(task.send(to, 1))
  _ ← print("given")
  task.closeSend(to)
inScope(unit) ←
  link ← task.channel(1, 0)
  _ ← task.spawn(give(link.sender), RIGHTS)
  a ← got(task.receive(link.receiver))
  slow ← task.spawn(nap("slow", 50), RIGHTS)
  late ← task.joinUntil(slow, soon(4))
  _ ← print(f"received {a}, {late.value}, {late.timedOut}")
  quick ← task.spawn(nap("quick", 1), RIGHTS)
  got(task.join(quick))
all(name, outcome) ←
  _ ← print(f"{name} {said(outcome)}")
  _ ← task.yield()
  _ ← rest(1)
  a ← task.scope(inScope)
  b ← task.both(nap("left", 3), nap("right", 2), RIGHTS)
  c ← task.bothUntil(nap("first", 1), nap("second", 60), RIGHTS, soon(5))
  d ← task.mapConcurrent(2, n ↦ nap(f"item {n}", n, ()), [3, 1, 2], RIGHTS)
  print(f"{name} released {a} {b} {c} {d}")
work(n, unit) : Int × Unit → Int ← task.bracket("work", name ↦ nap("worked", n, ()), all)
run(n, unit) : Int × Unit → Int ←
  child ← task.spawn(work(n), RIGHTS)
  late ← task.joinUntil(child, soon(6))
  _ ← print(f"goes on {late.value} {late.timedOut} {late.tied}")
  n
group(n, unit) : Int × Unit → Int ← match task.bothUntil(work(n), nap("beside", 3), RIGHTS, soon(6))
  Some(both) → both.0 + both.1
  None → 0
main(n) : Int → (Int, Int) ← (task.scope(run(n)), group(n, ()))
"#,
        &["1", "6", "40"],
    )]);
}

/// Whatever a bracket forgets would stay to the end. Each round has some 80 KB,
/// and all of them together do not fit in memory.
#[test]
fn brackets_leave_nothing_behind() {
    let source = r#"
size(outcome) : Result (Seq Int) task.Stopped → Int ← match outcome
  Ok(v) → length(v)
  Err(_) → 0
kept(i, held, outcome) ← if length(held) + size(outcome) + i < 0 then print("never") else ()
forever(i, unit) : Int × Unit → Int ← length(task.bracket(seq.range(i, i + 2000), held ↦ later(held), kept(i)))
later(held) : Seq Int → Seq Int ←
  _ ← rest(1000000000)
  held
once(i, unit) ←
  a ← task.bracket(seq.range(i, i + 2000), held ↦ seq.append(held, [i]), kept(i))
  child ← task.spawn(forever(i), RIGHTS)
  _ ← task.yield()
  _ ← task.cancel(child)
  length(a) + got(task.join(child))
main(n) : Int → Int ← fold((s, i) ↦ s + task.scope(once(i)), 0, seq.range(0, n))
"#;
    let packaged = Packaged::new();
    let body = format!("{HEAD}{source}").replace("RIGHTS", RIGHTS);
    let mut program = packaged.program("many", &body);
    program.effects = true;
    for backend in packaged::backends() {
        let (built, binary) = packaged.build(&program, backend);
        assert!(built.status.success(), "{backend}: {built:?}");
        let mut command = Command::new("sh");
        command.args([
            "-c",
            "ulimit -v 200000 && exec timeout -k 5 120 \"$0\" --stdout --timer",
        ]);
        let output = call(command.arg(&binary), "20000");
        assert!(output.status.success(), "{backend}: {output:?}");
        let expected = "⟨result: 60020000⟩\n";
        assert_eq!(text(&output.stdout), expected, "{backend}");
    }
}

/// A cancelled task has not ended while it releases something. Its channel stays
/// open, and its release receives what was sent (bn-15151).
#[test]
fn a_release_receives_after_the_task_was_cancelled() {
    let receives = r#"
free(receiver, outcome) ←
  _ ← print(f"release {said(outcome)} {task.receive(receiver)}")
  _ ← rest(3)
  print(f"release {task.receive(receiver)}")
body(receiver) ←
  _ ← print(f"body {task.receive(receiver)}")
  rest(90)
kid(receiver, unit) ← task.bracket(receiver, body, free)
runs(unit) ←
  link ← task.channel(2, 0)
  child ← task.spawn(kid(link.receiver), RIGHTS)
  _ ← print(f"sent {task.send(link.sender, 1)}")
  _ ← rest(20)
  _ ← print(f"sent {task.send(link.sender, 2)}")
  STOP
  print(f"sent {task.send(link.sender, 3)}")
main() : () → Unit ← task.scope(runs)
"#;
    let cancel = receives.replace("STOP", "_ ← task.cancel(child)");
    let late = receives.replace(
        "STOP",
        "_ ← task.joinUntil(child, clock.after(clock.monotonicNow(), clock.nanoseconds(5)))",
    );
    compare(&[
        ("cancelled-in-a-bracket", &cancel, &[""]),
        ("late-in-a-bracket", &late, &[""]),
    ]);
}

/// A channel closes when the task that receives from it has ended.
#[test]
fn a_channel_closes_when_its_receiver_has_ended() {
    compare(&[
        // The second message has no receiver, whether its sender waits or not.
        (
            "ended",
            r#"
once(receiver, unit) ← print(f"got {task.receive(receiver)}")
sends(sender, unit) ←
  _ ← print(f"sent {task.send(sender, 1)}")
  _ ← print(f"sent {task.send(sender, 2)}")
  print(f"sent {task.send(sender, 3)}")
runs(unit) ←
  link ← task.channel(1, 0)
  child ← task.spawn(once(link.receiver), RIGHTS)
  _ ← task.spawn(sends(link.sender), RIGHTS)
  _ ← task.join(child)
  print(f"sent {task.send(link.sender, 4)}")
main() : () → Unit ← task.scope(runs)
"#,
            &[""],
        ),
        // The scope fails. A release sends to a task that was cancelled with it.
        (
            "cancelled-with-its-scope",
            r#"
waits(receiver, unit) ← print(f"got {task.receive(receiver)}")
tells(sender, outcome) ←
  _ ← print(f"release sent {task.send(sender, 1)}")
  print(f"release sent {task.send(sender, 2)}")
kid(sender, unit) ← task.bracket(sender, s ↦ rest(90), tells)
runs(n, unit) ←
  link ← task.channel(1, 0)
  _ ← task.spawn(kid(link.sender), RIGHTS)
  _ ← task.spawn(waits(link.receiver), RIGHTS)
  _ ← rest(5)
  print(f"{quotient(1, n)}")
main(n) : Int → Unit ← task.scope(runs(n))
"#,
            &["0"],
        ),
    ]);
}

/// While two releases sleep, the clock goes back, so they are never due. A signal
/// makes the program look at the clock, which fails. Each cancelled task had its
/// one chance, so the program gives them up instead of trying for ever.
#[test]
fn releases_that_can_never_go_on_are_given_up() {
    let packaged = Packaged::new();
    let body = r#"
kid(name, unit) : String × Unit → Int ← task.bracket(name, s ↦ nap(s, 90, ()), undo)
runs(n, unit) ←
  _ ← task.spawn(kid("a"), RIGHTS)
  _ ← task.spawn(kid("b"), RIGHTS)
  _ ← rest(5)
  quotient(1, n)
main(n) : Int → Int ← task.scope(runs(n))
"#;
    let body = format!("{HEAD}{body}").replace("RIGHTS", RIGHTS);
    let program = Shipped::native(&packaged, "given-up", &body);
    let seen = program.compare_with(BREAKS, "0", &GRANTS, &[30]);
    assert_eq!(seen.stdout, "a cancelled\nb cancelled\n");
}

/// Refuses one allocation, counted from the line "armed".
const REFUSE: &str = include_str!("support/refuse.c");

/// Once a body has begun, its release begins too, whatever is refused. If the
/// memory for the values of the body is refused, the release still runs. Only
/// without the memory for its own values, nothing is released.
#[test]
fn a_refused_allocation_does_not_lose_a_release() {
    let packaged = Packaged::new();
    let library = packaged.preload("refuse", REFUSE);
    let body = r#"
held(n, xs) ←
  _ ← print("body")
  seq.append(xs, [n])
done(ys, xs, outcome) ←
  _ ← print("releasing")
  print(f"released {said(outcome)} {length(xs) + length(ys)}")
work(n, unit) : Int × Unit → Int ←
  xs ← seq.range(0, n)
  ys ← seq.range(1, n)
  _ ← print("armed")
  length(task.bracket(xs, held(n), done(ys)))
main(n) : Int → Int ← if n = 5 then work(n, ()) else task.both(work(n), unit ↦ 1, RIGHTS).0
"#;
    let body = format!("{HEAD}{body}").replace("RIGHTS", RIGHTS);
    let mut program = packaged.program("refused", &body);
    program.effects = true;
    for backend in packaged::backends() {
        let (built, binary) = packaged.build(&program, backend);
        assert!(built.status.success(), "{backend}: {built:?}");
        for input in ["5", "6"] {
            let mut seen = [0; 4];
            for refused in 0..60 {
                let mut command = Command::new(&binary);
                command.args(["--stdout", "--timer"]);
                command.env("LD_PRELOAD", &library);
                command.env("REFUSE", refused.to_string());
                let output = call(&mut command, input);
                let at = format!("{backend} {input} {refused}: {output:?}");
                let count = |line| text(&output.stdout).lines().filter(|l| *l == line).count();
                let kind = match (output.status.code(), count("body"), count("releasing")) {
                    // The runtime itself needs this memory, but never between
                    // a body and its release.
                    (None, 0, 0) | (None, 1, 1) => 3,
                    (Some(0 | 1), 1, 1) => 0,
                    (Some(1), 0, 1) => 1,
                    (Some(1), 0, 0) => 2,
                    _ => panic!("{at}"),
                };
                if kind == 1 {
                    assert!(text(&output.stdout).contains("released failed"), "{at}");
                }
                seen[kind] += 1;
            }
            println!("{backend} {input}: both, release alone, neither, ended: {seen:?}");
            assert!(seen[1] > 0 && seen[2] > 0, "{seen:?}");
        }
    }
}

/// The task that prints "works" gets a signal, and the handler reads down to
/// the guard of that task. The handler writes "!" to wake waits.
const OVERFLOW: &str = r#"
#define _GNU_SOURCE
#include <signal.h>
#include <string.h>
#include <sys/syscall.h>
#include <unistd.h>
static char *volatile deep;
ssize_t write(int file, const void *bytes, size_t n) {
    char here;
    if (deep && n == 1 && *(const char *)bytes == '!')
        for (volatile char *at = deep;; at -= 4096) (void)*at;
    ssize_t done = syscall(SYS_write, file, bytes, n);
    if (n > 4 && !memcmp(bytes, "works", 5)) {
        deep = &here;
        raise(SIGTERM);
    }
    return done;
}
"#;

/// A task that runs out of stack is reported on the stack that signal handlers
/// share. There is room for the report on top of a handler.
#[test]
fn an_overflow_is_reported_on_top_of_a_signal_handler() {
    let packaged = Packaged::new();
    let library = packaged.preload("overflow", OVERFLOW);
    let body = r#"
work(name) : String → Int ←
  _ ← print("works")
  nap("on", 5, ())
held(unit) : Unit → Int ← task.bracket("a", work, undo)
main(n) : Int → Int ← task.both(held, unit ↦ n, RIGHTS).0
"#;
    let body = format!("{HEAD}{body}").replace("RIGHTS", RIGHTS);
    let mut program = packaged.program("overflow", &body);
    program.effects = true;
    for backend in packaged::backends() {
        let (built, binary) = packaged.build(&program, backend);
        assert!(built.status.success(), "{backend}: {built:?}");
        let mut command = Command::new(&binary);
        command
            .args(["--stdout", "--timer"])
            .env("LD_PRELOAD", &library);
        let output = call(&mut command, "1");
        assert_eq!(output.status.code(), Some(1), "{backend}: {output:?}");
        assert_eq!(text(&output.stdout), "works\n");
        let message = "this task used all of its 1 MiB stack\n";
        assert_eq!(text(&output.stderr), message, "{backend}");
    }
}
