//! Tasks that sleep and read clocks: `tessera run`, a stock build and packaged
//! builds as they ship, all on one preloaded clock.
#[path = "network_launcher.rs"]
mod network_launcher;
#[path = "same_clock.rs"]
mod same_clock;

use same_clock::{
    BACKWARDS, GRANTS, MOVING, SLOW, STILL, Shipped,
    packaged::{self, Packaged},
    parse, slowly,
};
use serde_json::Value;
use std::{
    ops::Range,
    sync::atomic::{AtomicI64, Ordering::Relaxed},
};

#[test]
fn random_programs_wait_in_the_same_order() {
    compare_random_programs(super::Features::UntimedTasks, 0..super::CASES);
}

/// The same programs, with the operations that have a deadline.
#[test]
fn random_programs_stop_at_the_same_deadlines() {
    compare_random_programs(super::Features::Tasks, 0..super::CASES);
}

/// And with brackets, some of which hold older tasks. A stock build of all of
/// them takes too long for one test.
#[test]
fn random_programs_release_in_the_same_order() {
    compare_random_programs(super::Features::Brackets, 0..HALF);
}

#[test]
fn more_random_programs_release_in_the_same_order() {
    compare_random_programs(super::Features::Brackets, HALF..super::BRACKET_CASES);
}

const HALF: usize = super::BRACKET_CASES / 2;

/// And on the launcher of programs with sockets.
#[test]
fn the_network_launcher_stops_at_the_same_deadlines() {
    let variable = packaged::distribution::TEST_LAUNCHER;
    network_launcher::again(&["shipped::random_programs_stop"], variable);
}

/// Runs that go on side by side. Each has a process and a clock of its own.
const RUNS: usize = 8;

/// Send SIGTERM at each moment of a program, or at a third of them. A second one
/// comes soon after the first, while something may still be released.
fn stop_random_program(shipped: &Shipped, cases: Range<usize>, search: bool) {
    // No case ends later than when it was seen to end.
    let ends: Vec<_> = (0..cases.end).map(|_| AtomicI64::new(i64::MAX)).collect();
    let every = if search { 1 } else { 3 };
    let moments = |case| {
        (0..200)
            .skip(case % 3)
            .step_by(every)
            .map(move |stop| (case, stop))
    };
    let moments: Vec<_> = cases.flat_map(moments).collect();
    let runs = packaged::spread(&moments, RUNS, |&(case, stop)| {
        if stop > ends[case].load(Relaxed) {
            return [0; 3];
        }
        let run = shipped.compare_stopped(&case.to_string(), &[stop]);
        if !run.stopped {
            if run.ok {
                ends[case].fetch_min(stop, Relaxed);
            }
            return [0; 3];
        }
        let again = shipped.compare_stopped(&case.to_string(), &[stop, stop + 1 + stop % 5]);
        assert!(again.stopped && run.stdout.starts_with(&again.stdout));
        let releases = run.stdout.matches(" cancelled\n").count();
        [1, releases, usize::from(again.log != run.log)]
    });
    let [stopped, releases, cut] = total(runs);
    println!("stopped {stopped} times, {releases} releases, {cut} cut short");
    assert!(search || stopped > 15 && releases > 15 && cut > 5);
}

fn total<const N: usize>(counts: Vec<[usize; N]>) -> [usize; N] {
    let add = |all: [usize; N], one: [usize; N]| std::array::from_fn(|at| all[at] + one[at]);
    counts.into_iter().fold([0; N], add)
}

#[test]
fn random_programs_with_loops_take_the_same_signals() {
    let [ended, stopped, _, releases, _] = signal_loops(0..HALF);
    assert!(ended > 10 && stopped > 10 && releases > 5);
}

#[test]
fn more_random_programs_with_loops_take_the_same_signals() {
    let [ended, stopped, ..] = signal_loops(HALF..super::BRACKET_CASES);
    assert!(ended > 10 && stopped > 5);
}

#[test]
fn random_loops_lose_no_item_to_the_same_signals() {
    let cases = super::BRACKET_CASES..super::BRACKET_CASES + super::ITEM_CASES;
    let [_, _, items, releases, cut] = signal_loops(cases);
    assert!(items > 20 && releases > 5 && cut > 1);
}

/// Serve loops with one, two and three signals. `task_cancellation.rs` asks both
/// engines to stop from inside; here the same signals reach both processes, at
/// a third of the moments, or at each if a seed is given. Count programs that
/// ended after one signal and were stopped by two, items, releases after two
/// signals, and those that a third one cut short.
fn signal_loops(cases: Range<usize>) -> [usize; 5] {
    let given = std::env::var("TESSERA_CANCEL_SEED").ok();
    let seed = (given.as_ref()).map_or(super::SERVE_SEED, |seed| seed.parse().unwrap());
    let packaged = Packaged::new();
    let program = super::program_of(seed, super::Features::BracketsAndLoops, cases.clone());
    // Native builds have no loops yet (bn-3irdr).
    let mut shipped = Shipped::stock(&packaged, "loops", &slowly(&program));
    (shipped.merged, shipped.unit) = (true, SLOW);
    let every = if given.is_some() { 1 } else { 3 };
    let moments = |case| {
        let moments = (0..=super::LAST_STOP).skip(case % every).step_by(every);
        moments.map(move |stop| (case, stop))
    };
    let moments: Vec<_> = cases.flat_map(moments).collect();
    let runs = packaged::spread(&moments, RUNS, |&(case, stop)| {
        let (later, last) = (stop + 1 + stop % 5, stop + 8 + stop % 7);
        let signals = [&[stop][..], &[stop, later], &[stop, later, last]];
        let runs = signals.map(|signals| shipped.compare_stopped(&case.to_string(), signals));
        let mut items = 0;
        if case >= super::BRACKET_CASES {
            for run in runs.iter().filter(|run| run.ok) {
                let [taken, worked] =
                    ["taken\n", "worked\n"].map(|line| run.stdout.matches(line).count());
                assert_eq!(taken, worked, "case {case}, stop at {stop}\n{}", run.stdout);
                items += taken;
            }
        }
        // A bracket still releases after the second signal, but not after the
        // third.
        let slept = runs.each_ref().map(|run| run.slept() / SLOW);
        let released = usize::from(slept[1] > later);
        let cut = usize::from(slept[2] < slept[1]);
        let ended = usize::from(runs[0].ok);
        [ended, usize::from(runs[1].stopped), items, released, cut]
    });
    let counts = total(runs);
    let [ended, stopped, items, releases, cut] = counts;
    println!("one signal: {ended} ended, {items} items");
    println!("two: {stopped} stopped, {releases} releases; three: {cut} cut short");
    // Another seed can have less of something.
    if given.is_some() {
        [usize::MAX; 5]
    } else {
        counts
    }
}

fn compare_random_programs(features: super::Features, cases: Range<usize>) {
    let brackets = features == super::Features::Brackets;
    let timed = features != super::Features::UntimedTasks;
    let seed = if brackets {
        super::BRACKET_SEED
    } else {
        super::DEFAULT_SEED
    };
    let given = std::env::var("TESSERA_CANCEL_SEED").ok();
    let seed = (given.as_ref()).map_or(seed, |seed| seed.parse().unwrap());
    let packaged = Packaged::new();
    let mut program = super::program_of(seed, features, cases.clone());
    if brackets {
        program = slowly(&program);
    }
    let mut shipped = Shipped::new(
        &packaged,
        match features {
            super::Features::UntimedTasks => "random",
            super::Features::Tasks => "timed",
            _ => "brackets",
        },
        &program,
    );
    shipped.merged = true;
    if brackets {
        shipped.unit = SLOW;
        stop_random_program(&shipped, cases.clone(), given.is_some());
    }
    let (mut finished, mut failed, mut waited, mut stopped) = (0, 0, 0, 0);
    let first = cases.start; // A limit ends children only in the first half.
    let cases: Vec<_> = cases.collect();
    let runs = packaged::spread(&cases, RUNS, |case| {
        shipped.compare(STILL, &case.to_string(), &GRANTS)
    });
    for run in runs {
        assert!(run.read);
        finished += usize::from(run.ok);
        failed += usize::from(!run.ok);
        stopped += usize::from(run.ok && super::sum(&run.stdout_result()) >= 1000);
        waited += (run.log.split('w'))
            .filter(|nanos| nanos.parse().is_ok_and(|nanos: i64| nanos > 0))
            .count();
    }
    let summary =
        format!("{finished} finished, {failed} failed, {stopped} stopped, {waited} waits");
    println!("{summary}");
    assert!(
        given.is_some()
            || brackets && failed > 0 && (stopped > 0 || first > 0)
            || finished > 4 && failed > 1 && waited > 50 && (!timed || stopped > 4),
        "{summary}"
    );
}

const HEAD: &str = r#"use std.task as task
use std.io (printOrFail as print)
use std.time (after, asNanoseconds, monotonicNow, nanoseconds, since, sleep, sleepUntil, unixNanoseconds, wallNow)

got(value) : Option Int → Int ←
  match value
    Some(n) → n
    None → 1000

nap(delay, name, unit) : Int × String × Unit → Int ←
  _ ← sleep(nanoseconds(delay))
  _ ← print(name)
  delay

work(times, name, unit) : Int × String × Unit → Int ←
  _ ← fold((t, i) ↦ t + unixNanoseconds(wallNow()), 0, filter(i ↦ i ≤ times, [1, 2, 3, 4]))
  _ ← print(name)
  0
"#;

/// A name, a body whose `run` is the owner of a scope, the log without the last
/// lines, and all lines with the result or the failure.
type Case = (&'static str, &'static str, &'static str, &'static str);

const CASES: &[Case] = &[
    // Both timers have ended when the work has. The later one comes first in
    // the scope. The last task was ready before either, and yields to it.
    (
        "due together",
        r#"run(unit) ←
  a ← task.spawn(nap(5, "five"), ALL)
  b ← task.spawn(nap(3, "three"), ALL)
  c ← task.spawn(work(3, "worked"), ALL)
  d ← task.spawn(patient, ALL)
  got(task.join(a)) + got(task.join(b)) + got(task.join(c)) + got(task.join(d))
patient(unit) : Unit → Int ←
  _ ← task.yield()
  _ ← print("patient")
  0"#,
        "",
        "worked,five,patient,three,⟨result: 8⟩",
    ),
    (
        "in order",
        r#"run(unit) ←
  a ← task.spawn(nap(5, "five"), ALL)
  b ← task.spawn(nap(3, "three"), ALL)
  c ← task.spawn(nap(3, "also"), ALL)
  d ← task.spawn(nap(0, "zero"), ALL)
  got(task.join(a)) + got(task.join(b)) + got(task.join(c)) + got(task.join(d))"#,
        "ws3wws2",
        "zero,three,also,five,⟨result: 11⟩",
    ),
    // The owner's time has come while a child worked. The other child is ready,
    // and the third one's timer ends later than the owner's.
    (
        "owner first",
        r#"run(unit) ←
  a ← task.spawn(work(2, "worked"), ALL)
  b ← task.spawn(unit ↦ say("other"), ALL)
  c ← task.spawn(nap(5, "nap"), ALL)
  _ ← sleep(nanoseconds(4))
  _ ← print("owner")
  got(task.join(a)) + got(task.join(b)) + got(task.join(c))
say(name) : String → Int ←
  _ ← print(name)
  0"#,
        "wwws5",
        "worked,owner,other,nap,⟨result: 5⟩",
    ),
    (
        "owner between timers",
        r#"run(unit) ←
  a ← task.spawn(nap(2, "two"), ALL)
  b ← task.spawn(nap(9, "nine"), ALL)
  c ← task.spawn(nap(4, "four"), ALL)
  start ← monotonicNow()
  _ ← sleepUntil(after(start, nanoseconds(4)))
  _ ← print("owner")
  _ ← sleepUntil(start)
  _ ← sleep(nanoseconds(0))
  _ ← print("again")
  asNanoseconds(since(monotonicNow(), start)) + got(task.join(b))"#,
        "s2ws2wwws5",
        "two,owner,again,four,nine,⟨result: 13⟩",
    ),
    // The work runs past the nap too, but the owner's wait ended before that. The
    // nap is over only at the next wait, behind the task that gets the message.
    (
        "owner before a later timer",
        r#"run(unit) ←
  ends ← task.channel(1, 0)
  a ← task.spawn(nap(5, "nap"), ALL)
  b ← task.spawn(taking(ends.receiver), ALL)
  c ← task.spawn(work(2, "worked"), ALL)
  _ ← sleep(nanoseconds(4))
  _ ← discard(task.send(ends.sender, 1))
  got(task.join(a)) + got(task.join(b)) + got(task.join(c))
taking(from, unit) ←
  n ← got(task.receive(from))
  _ ← print("message")
  n"#,
        "",
        "worked,message,nap,⟨result: 6⟩",
    ),
    // If the clock runs backwards, it fails in the child's sleep.
    (
        "until in a child",
        r#"run(unit) ←
  start ← monotonicNow()
  a ← task.spawn(unit ↦ until(after(start, nanoseconds(3))), ALL)
  got(task.join(a))
until(end) ←
  _ ← sleepUntil(end)
  _ ← print("until")
  1"#,
        "s3",
        "until,⟨result: 1⟩",
    ),
    // A cancelled sleep leaves no timer that could end a later wait.
    (
        "cancelled",
        r#"run(unit) ←
  a ← task.spawn(nap(3, "never"), ALL)
  b ← task.spawn(nap(10, "ten"), ALL)
  _ ← sleep(nanoseconds(1))
  _ ← task.cancel(a)
  got(task.join(a)) + got(task.join(b))"#,
        "s1s9",
        "ten,⟨result: 1010⟩",
    ),
    // The wait of an inner scope sees the timers of the outer one.
    (
        "nested",
        r#"run(unit) ←
  a ← task.spawn(nap(4, "outer"), ALL)
  b ← task.spawn(unit ↦ task.scope(inner), ALL)
  c ← task.spawn(nap(6, "last"), ALL)
  got(task.join(b)) + got(task.join(a)) + got(task.join(c))
inner(unit) ←
  a ← task.spawn(nap(5, "inner"), ALL)
  _ ← task.yield()
  got(task.join(a))"#,
        "s4s1wws6",
        "inner,outer,last,⟨result: 15⟩",
    ),
    // The limit passes while the only child yields, on top of the owner. The
    // owner stops too, at the end of its scope.
    (
        "limit in a yield",
        r#"run(unit) ←
  soon ← after(monotonicNow(), nanoseconds(4))
  late ← task.bothUntil(owner, unit ↦ 1, ALL, soon)
  child ← task.spawn(owner, ALL)
  join ← task.joinUntil(child, after(monotonicNow(), nanoseconds(4)))
  _ ← print(f"{late = None()} {join.timedOut}")
  7
owner(unit) : Unit → Int ←
  n ← task.scope(works)
  _ ← print("owner goes on")
  quotient(n, n - 1)
works(unit) : Unit → Int ←
  _ ← task.spawn(working, ALL)
  1
working(unit) : Unit → Int ←
  _ ← fold((t, i) ↦ t + unixNanoseconds(wallNow()), 0, [1, 2])
  _ ← print("worked")
  _ ← task.yield()
  _ ← print("child goes on")
  1"#,
        "",
        "worked,worked,true true,⟨result: 7⟩",
    ),
    // Yielding wakes a task whose time has come and never waits for one.
    (
        "yield",
        r#"run(unit) ←
  a ← task.spawn(nap(3, "three"), ALL)
  _ ← task.yield()
  _ ← task.yield()
  _ ← print("yielded")
  b ← unixNanoseconds(wallNow())
  _ ← task.yield()
  _ ← print("worked")
  got(task.join(a))"#,
        "",
        "yielded,three,worked,⟨result: 3⟩",
    ),
    (
        "channel",
        r#"run(unit) ←
  ends ← task.channel(1, 0)
  _ ← task.spawn(give(ends.sender), ALL)
  a ← got(task.receive(ends.receiver))
  _ ← print(f"got {a}")
  _ ← sleep(nanoseconds(7))
  b ← got(task.receive(ends.receiver))
  c ← got(task.receive(ends.receiver))
  a + 10 × b + 100 × c
give(to, unit) ←
  _ ← sleep(nanoseconds(2))
  _ ← discard(task.send(to, 1))
  _ ← discard(task.send(to, 2))
  _ ← discard(task.send(to, 3))
  _ ← print("sent")
  task.closeSend(to)"#,
        "s2ws7",
        "got 1,sent,⟨result: 321⟩",
    ),
    // Items sleep beside each other, also in a group that a task waits for.
    (
        "groups",
        r#"run(unit) ←
  a ← task.spawn(unit ↦ summed(task.mapConcurrent(2, item, [5, 2, 1, 4], ALL)), ALL)
  b ← task.spawn(nap(3, "beside"), ALL)
  got(task.join(a)) + got(task.join(b)) + added(task.both(nap(2, "left"), nap(1, "right"), ALL))
item(n) ← nap(n, f"item {n}", ())
summed(ns) : Seq Int → Int ← fold((t, n) ↦ t + n, 0, ns)
added(both) : (Int, Int) → Int ← both.0 + both.1"#,
        "s2ws1wws2ws2ws1ws1",
        "item 2,beside,item 1,item 5,item 4,right,left,⟨result: 18⟩",
    ),
    // Nothing below the inner wait sleeps, whatever sleeps outside.
    (
        "stuck",
        r#"run(unit) ←
  _ ← task.spawn(nap(50, "never"), ALL)
  b ← task.spawn(unit ↦ task.scope(inner), ALL)
  got(task.join(b))
inner(unit) ←
  ends ← task.channel(1, 0)
  got(task.receive(ends.receiver))"#,
        "",
        "task scope cannot make progress: no runnable tasks [task root/1] [task root/1]",
    ),
    (
        "failure",
        r#"run(unit) ←
  a ← task.spawn(nap(9, "never"), ALL)
  b ← task.spawn(fails, ALL)
  got(task.join(a))
fails(unit) : Unit → Int ←
  n ← nap(3, "failing", ())
  quotient(1, n - 3)"#,
        "s3",
        "failing,division by zero [task root/1]",
    ),
    (
        "left open",
        r#"run(unit) ←
  _ ← task.spawn(nap(9, "nine"), ALL)
  _ ← task.spawn(nap(3, "three"), ALL)
  0"#,
        "s3ws6",
        "three,nine,⟨result: 0⟩",
    ),
    // The end of a long sleep is out of range once the clock has moved.
    (
        "too long",
        r#"run(unit) ← got(task.join(task.spawn(long, ALL)))
long(unit) : Unit → Int ←
  _ ← sleep(nanoseconds(5))
  nap(9223372036854775807, "never", ())"#,
        "s5",
        "signed time nanoseconds overflow [task root/0]",
    ),
    (
        "too long in the owner",
        r#"run(unit) ←
  _ ← sleep(nanoseconds(5))
  nap(9223372036854775807, "never", ())"#,
        "s5",
        "signed time nanoseconds overflow [task root]",
    ),
    (
        "too long in a group",
        "run(unit) ← task.both(unit ↦ 1, unit ↦ nap(-1, \"never\", ()), ALL).0",
        "",
        "sleep duration is negative [task root/1] [task root]",
    ),
    // A right that is missing is reported before the duration.
    (
        "no right",
        "run(unit) ← got(task.join(task.spawn(nap(-1, \"never\"), [\"io.stdout\", \"time.monotonic\"])))",
        "",
        "sleep: Denied [task root/0]",
    ),
    (
        "no right to read",
        "run(unit) ←
  _ ← sleep(nanoseconds(1))
  _ ← task.join(task.spawn(unit ↦ monotonicNow(), [\"time.timer\", \"time.wall\"]))
  0",
        "s1",
        "monotonicNow: Denied [task root/0]",
    ),
    (
        "no right to the date",
        "run(unit) ←
  _ ← sleep(nanoseconds(1))
  got(task.join(task.spawn(unit ↦ unixNanoseconds(wallNow()), [\"time.timer\", \"time.monotonic\"])))",
        "s1",
        "wallNow: Denied [task root/0]",
    ),
];

/// Operations with a deadline. `show` prints how one ended.
const DEADLINES: &[Case] = &[
    // The child ends 1 ns before the deadline, at it and 1 ns after it.
    (
        "join tie",
        r#"run(unit) ← joining(4) + joining(5) + joining(6)
joining(n) ← show(task.joinUntil(task.spawn(nap(n, f"nap {n}"), ALL), soon(5)))"#,
        "s4wws5wws5",
        "nap 4,value 4 on time,nap 5,value 5 tied,no value late,⟨result: 1009⟩",
    ),
    (
        "receive tie",
        r#"run(unit) ← receiving(4) + receiving(5) + receiving(6)
receiving(n) ←
  ends ← task.channel(1, 0)
  _ ← task.spawn(giving(ends.sender, n), ALL)
  show(task.receiveUntil(ends.receiver, soon(5)))
giving(to, n, unit) ←
  _ ← sleep(nanoseconds(n))
  discard(task.send(to, n))"#,
        "s4ws5ws5ws1",
        "value 4 on time,value 5 tied,no value late,⟨result: 1009⟩",
    ),
    // A group that ends at its deadline is late.
    (
        "group tie",
        r#"run(unit) ← mapping(4) + mapping(5) + mapping(6) + pairing(4) + pairing(5) + pairing(6)
mapping(n) ← totalOr(task.mapConcurrentUntil(2, item, [1, n, 2], ALL, soon(5)))
pairing(n) ← pairOr(task.bothUntil(nap(n, f"left {n}"), nap(1, "right"), ALL, soon(5)))
item(n) ← nap(n, f"item {n}", ())"#,
        "s1ws2ws1ws1ws2ws2s1ws2ws2s1ws3ws1ws4s1ws4",
        "item 1,item 2,item 4,item 1,item 2,item 1,item 2,right,left 4,right,right,⟨result: 10012⟩",
    ),
    // Work moves the clock past a deadline. What was ready then is too late, and
    // a child that is ready beside it does not run.
    (
        "late work",
        r#"run(unit) ←
  a ← task.spawn(nap(2, "nap"), ALL)
  _ ← task.spawn(work(2, "worked"), ALL)
  b ← task.spawn(unit ↦ say("other"), ALL)
  show(task.joinUntil(a, soon(5))) + got(task.join(b))
say(name) : String → Int ←
  _ ← print(name)
  7"#,
        "",
        "worked,no value late,other,⟨result: 1007⟩",
    ),
    (
        "late message",
        r#"run(unit) ←
  ends ← task.channel(2, 0)
  _ ← discard(task.send(ends.sender, 8))
  first ← show(task.receiveUntil(ends.receiver, soon(0)))
  _ ← task.spawn(give(ends.sender), ALL)
  second ← show(task.receiveUntil(ends.receiver, soon(5)))
  third ← show(task.receiveUntil(ends.receiver, soon(5)))
  first + second + third + show(task.receiveUntil(ends.receiver, soon(5)))
give(to, unit) ←
  _ ← discard(task.send(to, 9))
  _ ← work(2, "worked", ())
  task.closeSend(to)"#,
        "",
        "value 8 tied,worked,no value late,value 9 on time,no value on time,⟨result: 2017⟩",
    ),
    // A deadline that has passed cancels a child before it starts, and a group
    // before it opens.
    (
        "passed",
        r#"run(unit) ←
  start ← monotonicNow()
  _ ← sleep(nanoseconds(3))
  a ← show(task.joinUntil(task.spawn(nap(0, "never"), ALL), after(start, nanoseconds(1))))
  b ← pairOr(task.bothUntil(nap(0, "never"), nap(0, "never"), ALL, monotonicNow()))
  c ← totalOr(task.mapConcurrentUntil(2, nap(0, "never"), [(), ()], ALL, start))
  a + b + c"#,
        "s3",
        "no value late,⟨result: 6000⟩",
    ),
    // Both deadlines are due at once. The inner operation ends by itself, and
    // its owner is done at the outer deadline.
    (
        "nested tie",
        r#"run(unit) ←
  end ← soon(5)
  show(task.joinUntil(task.spawn(unit ↦ task.scope(inner(end)), ALL), end))
inner(end, unit) ←
  n ← show(task.joinUntil(task.spawn(nap(9, "never"), ALL), end))
  _ ← print("inner")
  n"#,
        "s5",
        "no value late,inner,value 1000 tied,⟨result: 1000⟩",
    ),
    // The wait inside has no deadline, and both joins around it are due. The
    // outer one cancels its child, which contains the other.
    (
        "equal joins",
        r#"run(unit) ←
  end ← soon(5)
  show(task.joinUntil(task.spawn(unit ↦ task.scope(middle(end)), ALL), end))
middle(end, unit) ←
  n ← show(task.joinUntil(task.spawn(unit ↦ task.scope(inner), ALL), end))
  _ ← print("never")
  n
inner(unit) ← got(task.join(task.spawn(nap(9, "never"), ALL)))"#,
        "s5",
        "no value late,⟨result: 1000⟩",
    ),
    // The inner deadline comes first, and the outer one while its owner leaves.
    (
        "nested",
        r#"run(unit) ←
  a ← task.spawn(unit ↦ task.scope(inner), ALL)
  b ← task.spawn(nap(8, "beside"), ALL)
  show(task.joinUntil(a, soon(6))) + got(task.join(b))
inner(unit) ←
  _ ← task.spawn(nap(9, "never"), ALL)
  show(task.joinUntil(task.spawn(nap(9, "never"), ALL), soon(3)))"#,
        "s3ws3ws8",
        "no value late,no value late,beside,⟨result: 1008⟩",
    ),
    // The wait inside has a later deadline than the join around it.
    (
        "nested later",
        r#"run(unit) ← show(task.joinUntil(task.spawn(unit ↦ task.scope(inner), ALL), soon(5)))
inner(unit) ←
  n ← show(task.joinUntil(task.spawn(nap(20, "never"), ALL), soon(8)))
  _ ← print("never")
  n"#,
        "s5",
        "no value late,⟨result: 1000⟩",
    ),
    // Work inside passes the deadline of the join around it. A task that is
    // ready there does not run.
    (
        "nested late work",
        r#"run(unit) ← show(task.joinUntil(task.spawn(unit ↦ task.scope(inner), ALL), soon(5)))
inner(unit) ←
  _ ← task.spawn(work(2, "worked"), ALL)
  got(task.join(task.spawn(say, ALL)))
say(unit) : Unit → Int ←
  _ ← print("never")
  1"#,
        "",
        "worked,no value late,⟨result: 1000⟩",
    ),
    // The child is cancelled while it leaves its scope, and does not go on.
    (
        "late while leaving",
        r#"run(unit) ← show(task.joinUntil(task.spawn(leaving, ALL), soon(5)))
leaving(unit) : Unit → Int ←
  n ← task.scope(inner)
  _ ← print("never")
  n
inner(unit) ←
  _ ← task.spawn(nap(9, "never"), ALL)
  1"#,
        "s5",
        "no value late,⟨result: 1000⟩",
    ),
    // The deadline of a group passes while an item drives its own scope, joins
    // another group or receives.
    (
        "group of owners",
        r#"run(unit) ←
  a ← task.spawn(unit ↦ pairOr(task.bothUntil(unit ↦ task.scope(owner), grouped, ALL, soon(5))), ALL)
  b ← task.spawn(nap(7, "beside"), ALL)
  got(task.join(a)) + got(task.join(b))
owner(unit) ←
  ends ← task.channel(1, 0)
  _ ← task.spawn(nap(6, "never"), ALL)
  got(task.receive(ends.receiver))
grouped(unit) ← total(task.mapConcurrent(2, item, [1, 9, 2], ALL))
item(n) ← nap(n, f"item {n}", ())"#,
        "s5s7",
        "beside,⟨result: 2007⟩",
    ),
    (
        "group in a group",
        r#"run(unit) ←
  a ← task.spawn(unit ↦ pairOr(task.bothUntil(grouped, nap(3, "three"), ALL, soon(5))), ALL)
  b ← task.spawn(nap(7, "beside"), ALL)
  got(task.join(a)) + got(task.join(b))
grouped(unit) ← total(task.mapConcurrent(2, item, [1, 9, 2], ALL))
item(n) ← nap(n, f"item {n}", ())"#,
        "s1ws2wws2s2",
        "item 1,three,item 2,beside,⟨result: 2007⟩",
    ),
    // The earlier of a sleep, a join and a group decides, in either order.
    (
        "group in a join",
        r#"run(unit) ← bounded(5, 8) + bounded(8, 5)
bounded(outer, inner) ← show(task.joinUntil(task.spawn(unit ↦ grouping(inner), ALL), soon(outer)))
grouping(inner) ← pairOr(task.bothUntil(nap(6, "six"), nap(2, "two"), ALL, soon(inner)))"#,
        "s2ws3ws2ws3",
        "two,no value late,two,value 2000 on time,⟨result: 3000⟩",
    ),
    // A child that yields lets the owner look at its deadline.
    (
        "yielding",
        r#"run(unit) ←
  a ← task.spawn(patient, ALL)
  _ ← task.spawn(work(2, "worked"), ALL)
  show(task.joinUntil(a, soon(5)))
patient(unit) : Unit → Int ←
  _ ← task.yield()
  _ ← task.yield()
  _ ← print("patient")
  1"#,
        "",
        "worked,no value late,⟨result: 1000⟩",
    ),
    // So does one that the owner does not wait for.
    (
        "yielding beside",
        r#"run(unit) ←
  a ← task.spawn(nap(9, "never"), ALL)
  b ← task.spawn(patient, ALL)
  show(task.joinUntil(a, soon(5))) + got(task.join(b))
patient(unit) : Unit → Int ←
  _ ← work(2, "worked", ())
  _ ← task.yield()
  _ ← print("patient")
  1"#,
        "",
        "worked,no value late,patient,⟨result: 1001⟩",
    ),
    // Nothing sleeps here. A task beside the group works past its deadline, and
    // the items, which were ready, do not go on.
    (
        "group without sleepers",
        r#"run(unit) ←
  a ← task.spawn(unit ↦ pairOr(task.bothUntil(item, item, ALL, soon(5))), ALL)
  b ← task.spawn(work(2, "worked"), ALL)
  got(task.join(a)) + got(task.join(b))
item(unit) : Unit → Int ←
  _ ← task.yield()
  _ ← task.yield()
  _ ← print("never")
  1"#,
        "",
        "worked,⟨result: 2000⟩",
    ),
    // At the same instant, tasks that sleep go before the owners of groups.
    (
        "woken together",
        r#"run(unit) ←
  a ← task.spawn(grouping, ALL)
  b ← task.spawn(nap(5, "beside"), ALL)
  got(task.join(a)) + got(task.join(b))
grouping(unit) ←
  n ← pairOr(task.bothUntil(nap(9, "never"), nap(9, "never"), ALL, soon(5)))
  _ ← print("group")
  n"#,
        "s5",
        "beside,group,⟨result: 2005⟩",
    ),
    // `drainUntil` takes what is there, and closes both ends. A sender that
    // waits gets its message back.
    (
        "drain",
        r#"run(unit) ←
  ends ← task.channel(2, 0)
  a ← task.spawn(giving(ends.sender), ALL)
  _ ← task.yield()
  first ← drained(task.drainUntil(ends.receiver, soon(5)))
  second ← drained(task.drainUntil(ends.receiver, soon(5)))
  more ← task.channel(3, 0)
  _ ← discard(task.send(more.sender, 5))
  third ← drained(task.drainUntil(more.receiver, monotonicNow()))
  first + second + third + got(task.join(a))
giving(to, unit) ← sent(task.send(to, 1)) + sent(task.send(to, 2)) + sent(task.send(to, 3))"#,
        "",
        "[1, 2] in time,[] in time,[] late tied,⟨result: 6⟩",
    ),
    (
        "drain past the end",
        r#"run(unit) ←
  end ← monotonicNow()
  _ ← sleep(nanoseconds(2))
  ends ← task.channel(3, 0)
  _ ← discard(task.send(ends.sender, 5))
  drained(task.drainUntil(ends.receiver, end)) + got(task.receive(ends.receiver))"#,
        "s2",
        "[] late,⟨result: 1000⟩",
    ),
    // Values that own storage cross with the flags, and are released when a
    // group is late.
    (
        "texts",
        r#"use std.seq (concat)
run(unit) ←
  names ← task.joinUntil(task.spawn(unit ↦ spelled(2), ALL), soon(5))
  _ ← print(joined(names.value))
  late ← task.mapConcurrentUntil(1, spelled, [1, 2, 9], ALL, soon(5))
  _ ← print(flat(late))
  _ ← print(flat(task.mapConcurrentUntil(2, spelled, [1, 2], ALL, soon(5))))
  ends ← task.channel(3, ["sample"])
  _ ← discard(task.send(ends.sender, ["a", "bc"]))
  _ ← discard(task.send(ends.sender, []))
  all ← task.drainUntil(ends.receiver, soon(5))
  length(all.value) + length(concat(all.value))
spelled(n) : Int → Seq String ←
  _ ← nap(n, "spelling", ())
  [f"n = {n}", "and a longer text that owns its storage"]
flat(all) : Option (Seq (Seq String)) → String ←
  match all
    Some(all) → joined(Some(concat(all)))
    None → "none"
joined(names) : Option (Seq String) → String ←
  match names
    Some(names) → fold((a, b) ↦ f"{a}{b};", "", names)
    None → "nothing""#,
        "s2wws1ws2ws2ws1ws1",
        "spelling,n = 2;and a longer text that owns its storage;,spelling,spelling,none,spelling,spelling,n = 1;and a longer text that owns its storage;n = 2;and a longer text that owns its storage;,⟨result: 4⟩",
    ),
    // A failure wins over a deadline that has passed by then.
    (
        "failure in time",
        r#"run(unit) ← pairOr(task.bothUntil(fails, nap(9, "never"), ALL, soon(5)))
fails(unit) : Unit → Int ←
  _ ← work(2, "failing", ())
  quotient(1, length(""))"#,
        "",
        "failing,division by zero [task root/0] [task root]",
    ),
    (
        "no right",
        "run(unit) ← got(task.join(task.spawn(unit ↦ task.scope(inner), [\"time.monotonic\"])))
inner(unit) ← got(task.joinUntil(task.spawn(unit ↦ 1, []), monotonicNow()).value)",
        "",
        "joinUntil: Denied [task root/0] [task root/0]",
    ),
    (
        "no right to read",
        "run(unit) ←
  end ← soon(5)
  pairOr(task.both(unit ↦ pairOr(task.bothUntil(unit ↦ 1, unit ↦ 2, [], end)), unit ↦ 1, [\"time.timer\"]) → Some)",
        "",
        "bothUntil: Denied [task root/0] [task root]",
    ),
    (
        "not the owner",
        r#"run(unit) ←
  ends ← task.channel(1, 0)
  got(task.join(task.spawn(taking(ends.receiver), ALL)))
taking(from, unit) ← got(task.receiveUntil(from, soon(5)).value)"#,
        "",
        "receiveUntil requires a scope owned by the current task [task root/0]",
    ),
    (
        "taken receiver",
        r#"run(unit) ←
  ends ← task.channel(1, 0)
  _ ← task.spawn(unit ↦ got(task.receive(ends.receiver)), ALL)
  _ ← task.yield()
  got(task.receiveUntil(ends.receiver, soon(5)).value)"#,
        "",
        "deadline operation requires the scope's own receiver [task root]",
    ),
    (
        "used ticket",
        r#"run(unit) ←
  a ← task.spawn(nap(9, "never"), ALL)
  _ ← show(task.joinUntil(a, soon(5)))
  got(task.joinUntil(a, soon(5)).value)"#,
        "s5",
        "no value late,task ticket belongs to a different scope or has already been joined [task root]",
    ),
    (
        "no limit",
        r#"run(unit) ← totalOr(task.mapConcurrentUntil(0, nap(1, "never"), [()], ALL, monotonicNow()))"#,
        "",
        "task concurrency limit must be between 1 and 256 [task root]",
    ),
];

const ENDINGS: &str = r#"
soon(n) ← after(monotonicNow(), nanoseconds(n))

show(r) : ⟨value: Option Int ∥ timedOut: Bool ∥ tied: Bool⟩ → Int ←
  value ← match r.value
    Some(n) → f"value {n}"
    None → "no value"
  _ ← print(f"{value} {if r.timedOut then "late" else if r.tied then "tied" else "on time"}")
  got(r.value)

drained(r) : ⟨value: Seq Int ∥ timedOut: Bool ∥ tied: Bool⟩ → Int ←
  _ ← print(f"{r.value} {if r.timedOut then "late" else "in time"}{if r.tied then " tied" else ""}")
  total(r.value)

total(items) : Seq Int → Int ← fold((a, b) ↦ a + b, 0, items)

totalOr(value) : Option (Seq Int) → Int ←
  match value
    Some(items) → total(items)
    None → 3000

pairOr(value) : Option (Int, Int) → Int ←
  match value
    Some(both) → both.0 + both.1
    None → 2000

sent(value) : Result Unit Int → Int ←
  match value
    Ok(unit) → 0
    Err(n) → n
"#;

#[test]
fn deadlines_end_as_in_run() {
    compare_fixed(ENDINGS, DEADLINES);
}

/// Waits of every kind that end at the last instant. If the clock moves with
/// each reading, it is past that instant by then, and the wait fails.
const LAST: &str = r#"
main(n) : Int → Int ← task.scope(run(n))
long(unit) : Unit → Int ← nap(9223372036854775807, "slept", ())
child(n, unit) ← if n = 3 then 1 else if n = 4 then 1 else if n > 6 then 1 else long(())
last() ← after(monotonicNow(), nanoseconds(9223372036854775807))
paired(pair) : Option (Int, Int) → Int ←
  match pair
    Some(both) → both.0
    None → 0
run(n, unit) ←
  ends ← task.channel(1, 0)
  a ← task.spawn(child(n), ["time.timer", "io.stdout"])
  _ ← if n = 5 then discard(task.send(ends.sender, 1)) else ()
  if n = 0 then got(task.join(a))
  else if n = 1 then got(task.receive(ends.receiver))
  else if n = 2 then 2
  else if n = 3 then task.both(long, unit ↦ 1, ["time.timer", "io.stdout"]).0
  else if n = 4 then nap(9223372036854775807, "owner", ())
  else if n = 6 then got(task.joinUntil(a, last()).value)
  else if n = 7 then paired(task.bothUntil(long, unit ↦ 1, ["time.timer", "io.stdout"], last()))
  else if n = 8 then got(task.receiveUntil(ends.receiver, last()).value)
  else rest(ends.sender)
rest(to) ←
  _ ← discard(task.send(to, 2))
  5
"#;

fn compare_fixed(helpers: &str, cases: &[Case]) {
    let packaged = Packaged::new();
    let all = r#"["io.stdout", "time.timer", "time.monotonic", "time.wall"]"#;
    packaged::each(cases, |&(name, body, log, stdout)| {
        let body = format!("{HEAD}{helpers}\n{body}\nmain() : () → Int ← task.scope(run)\n");
        let body = body.replace("ALL", all);
        let shipped = Shipped::new(&packaged, &name.replace(' ', "-"), &body);
        let run = shipped.compare(STILL, "", &GRANTS);
        let shown = (run.stdout + &run.stderr).trim_end().replace('\n', ",");
        assert_eq!((shown.as_str(), run.log.as_str()), (stdout, log), "{name}");
        let json = [&GRANTS[..], &["--json"]].concat();
        shipped.compare(STILL, "", &json);
        // The clock fails at the second reading, wherever a program waits then.
        shipped.compare(BACKWARDS, "", &json);
        shipped.compare(BACKWARDS, "", &GRANTS);
        // Every set of grants fails, or not, at the same call.
        for missing in GRANTS {
            let some = json.iter().filter(|flag| **flag != missing);
            shipped.compare(STILL, "", &some.copied().collect::<Vec<_>>());
        }
    });
}

#[test]
fn tasks_and_owners_sleep_as_in_run() {
    compare_fixed("", CASES);
}

#[test]
fn waits_end_at_the_last_instant_as_in_run() {
    let packaged = Packaged::new();
    let last = Shipped::new(&packaged, "last", &format!("{HEAD}{LAST}"));
    for n in 0..9 {
        let input = n.to_string();
        let json = [&GRANTS[..], &["--json"]].concat();
        let still = last.compare(STILL, &input, &json);
        // Nothing is ever sent or received.
        assert_eq!(still.ok, n != 1 && n != 5, "{n}: {}", still.stderr);
        // Only the sleep itself names what fails at the end of the range. The
        // clock has moved already where the program took a deadline first.
        let sleeps = matches!(n, 4 | 6 | 7);
        let end = if sleeps { "sleep".into() } else { Value::Null };
        for (start, operation, message) in [
            (MOVING, end, "signed time nanoseconds overflow"),
            (
                BACKWARDS,
                "time.monotonic".into(),
                "system monotonic clock regressed",
            ),
        ] {
            let run = last.compare(start, &input, &json);
            let failure = parse(&run.stderr);
            assert_eq!(failure["operation"], operation, "{n}: {failure}");
            let found = failure["message"].as_str().unwrap();
            assert!(found.starts_with(message), "{n}: {failure}");
        }
    }
}
