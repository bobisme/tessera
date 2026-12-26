//! `task.serve` and `clock.every` end when the program is asked to stop. All
//! times are in nanoseconds on an exact clock, in `tessera run`, in a stock build
//! and in packaged ones. `signals.rs` sends real signals.
#![cfg(all(target_os = "linux", target_env = "gnu", target_arch = "x86_64"))]

#[path = "support/engines.rs"]
mod engines;
#[cfg(feature = "native-cranelift")]
#[path = "support/same_clock.rs"]
mod same_clock;

use engines::{Engines, Outcome, STOPPED};
use tessera::modules::{OrderedPlan, Project};

const PRELUDE: &str = r#"use std.task as task
use std.task (Failed, Cancelled, Interrupted, Terminated, Disconnected, Requested)
use std.time as clock
use std.io (printOrFail as print)

rest(n) : Int → Unit ← clock.sleep(clock.nanoseconds(n))

busy(unit) : Unit → Unit ←
  _ ← clock.wallNow()
  ()

wait(n, unit) : Int × Unit → Int ←
  _ ← rest(n)
  n

bye(name, reason) ← match reason
  Interrupted → print(f"{name} interrupted")
  Terminated → print(f"{name} terminated")
  Disconnected → print(f"{name} disconnected")
  Requested → print(f"{name} requested")

work(name, n, item) : String × Int × Int → Unit ←
  _ ← print(f"{name} begins {item}")
  _ ← rest(n)
  print(f"{name} ends {item}")

loop(name, idle, n, unit) : String × Int × Int × Unit → Unit ←
  task.serve(wait(idle), work(name, n), bye(name))

undo(name, outcome) ← match outcome
  Ok(_) → print(f"{name} ok")
  Err(Failed) → print(f"{name} failed")
  Err(Cancelled) → print(f"{name} cancelled")

hold(name, body) ← task.bracket(name, body, undo)
"#;

const RIGHTS: &str = r#"["io.stdout", "time.timer", "time.monotonic", "time.wall"]"#;

/// Each case is an expression of type Unit. Expect its output when SIGTERM
/// comes at the given times. `end` means that the program ends normally, `!`
/// that SIGTERM ends it.
struct Cases<'a> {
    engines: Engines,
    #[cfg(feature = "native-cranelift")]
    native: Native,
    names: Vec<&'a str>,
}

/// The packaged builds of a program.
#[cfg(feature = "native-cranelift")]
struct Native {
    program: same_clock::Shipped,
    /// The same with times that several signals need; see [`same_clock::SLOW`].
    slow: std::cell::OnceCell<same_clock::Shipped>,
    source: String,
    packaged: same_clock::packaged::Packaged,
}

#[cfg(feature = "native-cranelift")]
impl Native {
    fn build(source: String) -> Self {
        let packaged = same_clock::packaged::Packaged::new();
        Self {
            program: same_clock::Shipped::native(&packaged, "serve", &source),
            slow: Default::default(),
            source,
            packaged,
        }
    }

    fn run_until(&self, input: &str, signals: &[i64]) -> Vec<(&'static str, Outcome)> {
        let program = if signals.len() < 2 {
            &self.program
        } else {
            self.slow.get_or_init(|| {
                let source = same_clock::slowly(&self.source);
                let mut slow = same_clock::Shipped::native(&self.packaged, "slow", &source);
                slow.unit = same_clock::SLOW;
                slow
            })
        };
        let runs = program.runs(input, signals).into_iter();
        runs.map(|(backend, seen)| (backend, seen.outcome()))
            .collect()
    }
}

#[cfg(feature = "native-cranelift")]
impl same_clock::Seen {
    fn outcome(self) -> Outcome {
        let mut stdout = self.stdout;
        let result = if self.ok {
            // The result is the last line that the program prints.
            let start = stdout.trim_end().rfind('\n').map_or(0, |end| end + 1);
            Ok(stdout.split_off(start).trim_end().to_owned())
        } else if self.stopped {
            Err(STOPPED.into())
        } else {
            Err(engines::without_lines(&self.stderr))
        };
        Outcome {
            stdout,
            result,
            printed: Vec::new(),
        }
    }
}

impl<'a> Cases<'a> {
    fn new(definitions: &str, cases: &[(&'a str, &str)]) -> Self {
        let mut source = format!("{PRELUDE}{definitions}\nrun(case) : Int → Unit ←\n");
        for (index, (_, body)) in cases.iter().enumerate() {
            source += &format!("  if case = {index} then {body} else\n");
        }
        source += "  print(\"no such case\")\n\nmain(case) : Int → Int ←\n";
        source += "  _ ← run(case)\n  _ ← print(\"end\")\n  0\n";
        let source = source.replace("RIGHTS", RIGHTS);
        Self {
            engines: Engines::build(&source),
            #[cfg(feature = "native-cranelift")]
            native: Native::build(source),
            names: cases.iter().map(|(name, _)| *name).collect(),
        }
    }

    /// What `tessera run`, a stock build and the packaged ones do.
    fn outputs(
        &self,
        plan: &OrderedPlan<'_>,
        case: usize,
        signals: &[i64],
    ) -> (Outcome, Vec<(&'static str, Outcome)>) {
        let input = case.to_string();
        let run = Engines::run_until(plan, &input, signals);
        #[allow(unused_mut)] // It is alone without the packaged builds.
        let mut builds = vec![("stock", self.engines.stock_until(&input, signals))];
        #[cfg(feature = "native-cranelift")]
        builds.extend(self.native.run_until(&input, signals));
        (run, builds)
    }

    #[track_caller]
    fn check(&self, name: &str, signals: &[i64], expected: &str) {
        let case = self.names.iter().position(|case| *case == name).unwrap();
        let (run, builds) = self.outputs(&self.engines.plan(), case, signals);
        for (engine, outcome) in std::iter::once(("run", run)).chain(builds) {
            let mut text = outcome.stdout.trim_end().replace('\n', " / ");
            match outcome.result {
                Err(failure) if failure == STOPPED => text += " !",
                Err(failure) => text += &format!(" ! {failure}"),
                Ok(_) => {}
            }
            assert_eq!(text.trim_start(), expected, "{engine}: {name} {signals:?}");
        }
    }
}

#[test]
fn a_stop_ends_the_wait_and_not_the_work() {
    let cases = Cases::new(
        r#"
# It never waits for an item.
backlog(unit) : Unit → Int ← 1
handle(item) : Int → Unit ←
  _ ← busy(())
  print("handled")

# The wait is over, so the item must not be lost.
slowly(unit) : Unit → Int ←
  _ ← rest(10)
  _ ← busy(())
  7

twice(unit) : Unit → Unit ←
  _ ← loop("a", 10, 5, ())
  loop("b", 10, 5, ())
"#,
        &[
            ("loop", r#"loop("a", 10, 5, ())"#),
            ("backlog", r#"task.serve(backlog, handle, bye("backlog"))"#),
            ("slowly", r#"task.serve(slowly, work("a", 5), bye("a"))"#),
            ("twice", "twice(())"),
        ],
    );
    let one = "a begins 10 / a ends 10";
    cases.check("loop", &[4], "a terminated / end");
    cases.check("loop", &[12], &format!("{one} / a terminated / end"));
    cases.check("loop", &[16], &format!("{one} / a terminated / end"));
    // The stop comes first if the wait ends at the same moment.
    cases.check("loop", &[10], "a terminated / end");
    cases.check(
        "backlog",
        &[4],
        "handled / handled / backlog terminated / end",
    );
    cases.check(
        "slowly",
        &[12],
        "a begins 7 / a ends 7 / a terminated / end",
    );
    cases.check("slowly", &[9], "a terminated / end");
    // A loop that starts later ends at once.
    cases.check("twice", &[4], "a terminated / b terminated / end");
}

#[test]
fn later_signals_cancel_the_work_and_then_end_the_process() {
    let cases = Cases::new(
        r#"
slowUndo(name, outcome) ←
  _ ← undo(name, outcome)
  _ ← rest(50)
  print(f"{name} released")

held(name) : String → Unit ← loop(name, 10, 100, ())

# Nothing served before the signal, and the program asks as well.
idle(name) : String → Unit ← rest(100)
askAndServe(name, outcome) ←
  _ ← undo(name, outcome)
  _ ← task.requestStop()
  loop(name, 10, 5, ())

# The first reason counts, although a signal follows.
askAndWait(unit) : Unit → Unit ←
  _ ← task.requestStop()
  _ ← rest(100)
  loop("a", 10, 5, ())
"#,
        &[
            ("asks later", r#"task.bracket("a", idle, askAndServe)"#),
            ("asks first", "askAndWait(())"),
            ("free", r#"loop("a", 10, 100, ())"#),
            ("held", r#"task.bracket("a", held, slowUndo)"#),
        ],
    );
    cases.check("free", &[20, 30], "a begins 10 !");
    let finished = "a begins 10 / a ends 10 / a terminated / a ok / a released / end";
    cases.check("held", &[20], finished);
    cases.check("asks later", &[20], "a cancelled / a terminated !");
    cases.check("asks first", &[20], "a requested / end");
    let released = "a begins 10 / a cancelled / a released !";
    cases.check("held", &[20, 30], released);
    cases.check("held", &[20, 30, 40], "a begins 10 / a cancelled !");
}

#[test]
fn every_loop_stops_and_the_other_tasks_finish() {
    let cases = Cases::new(
        r#"
pair(unit) : Unit → Unit ←
  _ ← task.both(loop("a", 10, 5), loop("b", 7, 1), RIGHTS)
  ()

# What the loop has sent is still handled.
receiveAll(inbox, unit) ←
  iterateWhile(inbox)

take(inbox, open) ← match open
  false → false
  true → match task.receive(inbox)
    Some(item) → handled(item)
    None → false

handled(item) : Int → Bool ←
  _ ← rest(20)
  _ ← print(f"stored {item}")
  true

iterateWhile(inbox) ←
  _ ← iterate(take(inbox), 8, true)
  print("drained")

send(outbox, item) ←
  _ ← task.send(outbox, item)
  print(f"sent {item}")

closed(outbox, reason) ←
  _ ← bye("intake", reason)
  task.closeSend(outbox)

pipeline(unit) : Unit → Unit ← task.scope(stages)
stages(unit) ←
  orders ← task.channel(4, 0)
  store ← task.spawn(receiveAll(orders.receiver), RIGHTS)
  _ ← task.serve(wait(6), send(orders.sender), closed(orders.sender))
  _ ← task.join(store)
  print("joined")

# The owner of a scope serves while its children run.
mixed(unit) : Unit → Unit ← task.scope(owner)
owner(unit) ←
  _ ← task.spawn(loop("child", 9, 2), RIGHTS)
  _ ← task.spawn(plain, RIGHTS)
  loop("owner", 4, 1, ())

plain(unit) : Unit → Unit ←
  _ ← rest(30)
  print("plain is done")
"#,
        &[
            ("pair", "pair(())"),
            ("pipeline", "pipeline(())"),
            ("mixed", "mixed(())"),
        ],
    );
    cases.check(
        "pair",
        &[12],
        "b begins 7 / b ends 7 / a begins 10 / b terminated / a ends 10 / a terminated / end",
    );
    cases.check("pair", &[3], "a terminated / b terminated / end");
    cases.check(
        "pipeline",
        &[20],
        "sent 6 / sent 6 / sent 6 / intake terminated / stored 6 / stored 6 / stored 6 / \
         drained / joined / end",
    );
    cases.check(
        "mixed",
        &[6],
        "owner begins 4 / owner ends 4 / owner terminated / child terminated / \
         plain is done / end",
    );
}

#[test]
fn a_stop_cancels_everything_that_next_started() {
    let cases = Cases::new(
        r#"
child(name, unit) : String × Unit → Int ← hold(name, waiting)
waiting(name) : String → Int ←
  _ ← print(f"{name} waits")
  _ ← rest(100)
  1

inBracket(unit) : Unit → Int ← hold("b", waiting)

inScope(unit) : Unit → Int ← task.scope(joined)
joined(unit) ←
  t ← task.spawn(child("c"), RIGHTS)
  match task.join(t)
    Some(value) → value
    None → 99

inGroup(unit) : Unit → Int ←
  both ← task.both(child("left"), child("right"), RIGHTS)
  both.0

untilLater(unit) : Unit → Int ← task.scope(joinedUntil)
joinedUntil(unit) ←
  t ← task.spawn(child("u"), RIGHTS)
  joined ← task.joinUntil(t, clock.after(clock.monotonicNow(), clock.nanoseconds(500)))
  match joined.value
    Some(value) → value
    None → 99

groupUntil(unit) : Unit → Int ←
  limit ← clock.after(clock.monotonicNow(), clock.nanoseconds(500))
  both ← task.bothUntil(child("left"), child("right"), RIGHTS, limit)
  match both
    Some(values) → values.0
    None → 99

yields(unit) : Unit → Int ← iterate(yielding, 1000000, 0)
yielding(n) : Int → Int ←
  _ ← busy(())
  _ ← task.yield()
  n + 1

serving(next, unit) ← task.serve(next, work("w", 5), bye("a"))
beside(next) ←
  _ ← task.both(serving(next), plain, RIGHTS)
  ()
plain(unit) : Unit → Unit ←
  _ ← rest(40)
  print("plain is done")
"#,
        &[
            ("bracket", "serving(inBracket, ())"),
            ("bracket in a task", "beside(inBracket)"),
            ("scope", "serving(inScope, ())"),
            ("scope in a task", "beside(inScope)"),
            ("group", "serving(inGroup, ())"),
            ("group in a task", "beside(inGroup)"),
            ("timed join", "serving(untilLater, ())"),
            ("timed group", "serving(groupUntil, ())"),
            ("timed group in a task", "beside(groupUntil)"),
            ("yields", "serving(yields, ())"),
            ("yields in a task", "beside(yields)"),
        ],
    );
    let end = "a terminated / end";
    let with_plain = "a terminated / plain is done / end";
    cases.check("bracket", &[5], &format!("b waits / b cancelled / {end}"));
    let expected = format!("b waits / b cancelled / {with_plain}");
    cases.check("bracket in a task", &[5], &expected);
    cases.check("scope", &[5], &format!("c waits / c cancelled / {end}"));
    let pair = "left waits / right waits / left cancelled / right cancelled";
    cases.check("group", &[5], &format!("{pair} / {end}"));
    cases.check("group in a task", &[5], &format!("{pair} / {with_plain}"));
    cases.check(
        "timed join",
        &[5],
        &format!("u waits / u cancelled / {end}"),
    );
    cases.check("timed group", &[5], &format!("{pair} / {end}"));
    let expected = format!("{pair} / {with_plain}");
    cases.check("timed group in a task", &[5], &expected);
    cases.check("yields", &[5], end);
    cases.check("yields in a task", &[5], with_plain);
}

/// The stop comes when the read has its result, but before `next` goes on. A
/// stock build cannot read standard input; `a_server_replies_before_it_stops`
/// has the same case for a connection.
#[test]
fn a_completed_read_is_not_lost() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("main.tes");
    let source = r#"
use std.task as task
use std.io (readText, printOrFail as print)
next(unit) : Unit → String ← match readText(9)
  Ok(text) → text
  Err(_) → "nothing"
main(n) : Int → Unit ←
  task.serve(next, item ↦ print(f"got {item}"), reason ↦ print("bye"))
"#;
    std::fs::write(&path, source).unwrap();
    let linked = Project::load(&path).unwrap().link().unwrap();
    for (signal, expected) in [(1, "got item\nbye\n"), (4, "got item\ngot item\nbye\n")] {
        let run = Engines::run_until(&linked.scalar_plan().unwrap(), "0", &[signal]);
        assert_eq!(
            run.stdout, expected,
            "SIGTERM at {signal}: {:?}",
            run.result
        );
    }
}

/// Also if `next` runs in a release, which nothing cancels from outside, and if
/// it starts tasks in the scope around the loop.
#[test]
fn a_stop_finds_the_tasks_of_next_wherever_they_run() {
    let cases = Cases::new(
        r#"
long(unit) : Unit → Int ← hold("long", waiting)
waiting(name) : String → Int ←
  _ ← print(f"{name} waits")
  _ ← rest(100)
  _ ← print(f"{name} is done")
  1
joins(body, unit) ←
  t ← task.spawn(body, RIGHTS)
  match task.join(t)
    Some(value) → value
    None → 99
deep(unit) : Unit → Int ← task.scope(joins(long))
deeper(unit) : Unit → Int ← task.scope(joins(deep))
sides(unit) : Unit → Int ←
  both ← task.both(long, deep, RIGHTS)
  both.0
yielding(unit) : Unit → Int ← iterate(turn, 1000000, 0)
turn(n) : Int → Int ←
  _ ← busy(())
  _ ← task.yield()
  n + 1
yields(unit) : Unit → Int ← task.scope(joins(yielding))

lasting(next, name, outcome) ← task.serve(next, work("w", 5), bye("a"))
nothing(name) : String → Unit ← ()
releasing(next) ← task.bracket("r", nothing, lasting(next))

around(unit) : Unit → Unit ← task.scope(looping)
looping(unit) ← task.serve(joins(long), work("w", 5), bye("a"))

# What an earlier next started is not cancelled. It is not part of a wait.
begin(unit) : Unit → Unit ← task.scope(beginning)
beginning(unit) ← task.serve(starts, work("w", 5), bye("a"))
starts(unit) ←
  _ ← task.spawn(brief, RIGHTS)
  _ ← rest(10)
  1
brief(unit) : Unit → Unit ←
  _ ← rest(18)
  print("brief is done")

# A release in next waits for a task that next started before. The stop cancels
# that task, but next has its item already.
older(unit) : Unit → Unit ← task.scope(olders)
olders(unit) ←
  _ ← task.spawn(brief, RIGHTS)
  task.serve(held, work("w", 5), bye("a"))
held(unit) ←
  t ← task.spawn(long, RIGHTS)
  task.bracket(t, ignores, joining)
ignores(t) ← 1
joining(t, outcome) ← match task.join(t)
  Some(_) → print("joined it")
  None → print("it was cancelled")

# A loop in a release waits in the scope of a task that is older than the
# release. A stop ends the loop, and not that task.
elder(unit) : Unit → Unit ← task.scope(elders)
elders(unit) ←
  _ ← task.spawn(brief, RIGHTS)
  task.bracket("r", nothing, waitsOn)
waitsOn(name, outcome) ← task.serve(waits, work("w", 5), bye("a"))
waits(unit) : Unit → Int ←
  _ ← rest(12)
  1

# A task waits for its group, which still has something to release.
grouping(unit) : Unit → Unit ← task.scope(spawning)
spawning(unit) ←
  _ ← task.spawn(serving, RIGHTS)
  ()
serving(unit) : Unit → Unit ← task.serve(pairs, work("w", 5), bye("a"))
pairs(unit) : Unit → Int ←
  limit ← clock.after(clock.monotonicNow(), clock.nanoseconds(50))
  both ← task.bothUntil(lingering, long, RIGHTS, limit)
  1
lingering(unit) : Unit → Int ← task.bracket("slow", waiting, slowly)
slowly(name, outcome) ←
  _ ← rest(20)
  print("slow released")

# One of the group releases something, and has a task of its own meanwhile. The
# stop cancels the group, so that one ends after its release, also if both
# happen at the same moment.
grouped(unit) : Unit → Unit ← task.scope(servesGroup)
servesGroup(unit) ← task.serve(joins(both), work("w", 5), bye("a"))
both(unit) : Unit → Int ←
  pair ← task.both(u ↦ task.scope(goesOn), long, RIGHTS)
  pair.0
goesOn(unit) : Unit → Int ←
  _ ← task.spawn(u ↦ rest(1), RIGHTS)
  one ← task.bracket("slow", name ↦ 1, slowly)
  _ ← print("it goes on")
  one
"#,
        &[
            ("deep", "releasing(deeper)"),
            ("sides", "releasing(sides)"),
            ("yields", "releasing(yields)"),
            ("around", "around(())"),
            ("earlier", "begin(())"),
            ("older", "older(())"),
            ("elder", "elder(())"),
            ("grouping", "grouping(())"),
            ("grouped", "grouped(())"),
        ],
    );
    let end = "a terminated / end";
    let long = "long waits / long cancelled";
    cases.check("deep", &[5], &format!("{long} / {end}"));
    cases.check(
        "sides",
        &[5],
        &format!("long waits / long waits / long cancelled / long cancelled / {end}"),
    );
    cases.check("yields", &[5], end);
    // The loop does not wait for the release of a task that it does not own.
    cases.check(
        "around",
        &[5],
        "long waits / a terminated / long cancelled / end",
    );
    // At 17, the first `brief` is at work for the item before, and the second
    // one belongs to the `next` that the stop ends.
    cases.check(
        "earlier",
        &[17],
        "w begins 1 / w ends 1 / a terminated / brief is done / end",
    );
    cases.check(
        "older",
        &[5],
        "long waits / long cancelled / it was cancelled / \
         w begins 1 / w ends 1 / a terminated / brief is done / end",
    );
    cases.check("elder", &[5], "a terminated / brief is done / end");
    cases.check(
        "elder",
        &[13],
        "w begins 1 / w ends 1 / a terminated / brief is done / end",
    );
    cases.check(
        "grouping",
        &[5],
        "slow waits / long waits / long cancelled / slow released / a terminated / end",
    );
    for stop in [5, 20] {
        cases.check("grouped", &[stop], &format!("slow released / {end}"));
    }
}

/// Many shapes of `next`, stopped at every moment. When one of them has an
/// item, only the end of its scope or a release is left, so the item must reach
/// `work`. That must hold whatever other tasks `next` has started, and those
/// must not hold up the end. What a stop has cancelled is never an item.
///
/// `around` says where the loops run.
fn check_items(around: fn(&str) -> String) {
    const NEXTS: [&str; 32] = [
        "bracketed",
        "watched",
        "leaving",
        "releasing",
        "received",
        "joined",
        "timed",
        "limited",
        "mapped",
        "nested",
        "scoped",
        "acknowledged",
        "waiting",
        "spawning",
        "left",
        "closed",
        "refused",
        "grouped",
        "starting",
        "looped",
        "logged",
        "waitingBusy",
        "waitingLater",
        "closedBusy",
        "closedLater",
        "refusedBusy",
        "refusedLater",
        "refusedTaken",
        "refusedParked",
        "finished",
        "lastWait",
        "acknowledgedInside",
    ];
    let bodies: Vec<_> = NEXTS
        .iter()
        .map(|next| around(&format!("looping({next})")))
        .collect();
    let cases: Vec<_> = bodies.iter().map(|body| (&**body, &**body)).collect();
    let cases = Cases::new(
        r#"
soon(n) ← clock.after(clock.monotonicNow(), clock.nanoseconds(n))
discarded(result) : Result Unit Int → Unit ← match result
  Ok(_) → ()
  Err(_) → ()
nothing(name) : String → Unit ← ()
looping(next, unit) ← task.serve(next, work("a", 5), bye("a"))
childOwner(body, unit) ←
  _ ← task.spawn(body, RIGHTS)
  ()
child(body) ← task.scope(childOwner(body))
besideOwner(body, unit) ←
  _ ← task.spawn(turns, RIGHTS)
  body(())
beside(body) ← task.scope(besideOwner(body))
turns(unit) : Unit → Int ← iterate(turn, 20, 0)
turn(n) : Int → Int ←
  _ ← busy(())
  _ ← task.yield()
  n + 1
releases(body, name, outcome) ← body(())
settles(body, name, outcome) ← body(())
released(body) ← task.bracket("r", nothing, releases(body))

# From here on, next has an item.
has(n) : Int → Int ←
  _ ← print("has it")
  n
gets(value) ← match value
  Some(n) → has(n)
  None → missing(())
missing(unit) ←
  _ ← print("got none")
  0
make(unit) : Unit → Int ←
  _ ← rest(10)
  7
slowly(name, outcome) ← rest(20)
helper(unit) : Unit → Int ←
  _ ← rest(1000)
  1
holder(unit) : Unit → Int ← task.bracket("r", name ↦ helper(()), slowly)

# It is running when the stop comes after 11 to 18, and then begins to wait. So
# it is the first to notice the stop, and next only sees that it has ended.
busyHelper(unit) : Unit → Int ←
  _ ← rest(10)
  _ ← busy(())
  _ ← busy(())
  _ ← busy(())
  helper(())

item(name) : String → Int ← has(make(()))
bracketed(unit) : Unit → Int ← task.bracket("r", item, slowly)

watched(unit) : Unit → Int ← task.scope(watchedIn)
watchedIn(unit) ←
  t ← task.spawn(helper, RIGHTS)
  x ← task.bracket("r", item, slowly)
  _ ← task.cancel(t)
  x

leaving(unit) : Unit → Int ← task.scope(leavingIn)
leavingIn(unit) ←
  _ ← task.spawn(holder, RIGHTS)
  has(make(()))

# The release waits in a scope of its own, beside a helper that has one too.
releasing(unit) : Unit → Int ← task.scope(releasingIn)
releasingIn(unit) ←
  _ ← task.spawn(u ↦ task.scope(ownerOf(holder)), RIGHTS)
  task.bracket("r", item, settles(u ↦ task.scope(ownerOf(shortly))))
ownerOf(body, unit) ←
  t ← task.spawn(body, RIGHTS)
  match task.join(t)
    Some(_) → ()
    None → ()
shortly(unit) : Unit → Int ←
  _ ← rest(8)
  1

received(unit) : Unit → Int ← task.scope(receivedIn)
receivedIn(unit) ←
  link ← task.channel(1, 0)
  _ ← task.spawn(helper, RIGHTS)
  _ ← task.spawn(sender(link.sender), RIGHTS)
  gets(task.receive(link.receiver))
sender(link, unit) ←
  _ ← rest(10)
  _ ← discarded(task.send(link, 7))
  _ ← task.yield()
  rest(1000)

joined(unit) : Unit → Int ← task.scope(joinedIn)
joinedIn(unit) ←
  _ ← task.spawn(holder, RIGHTS)
  t ← task.spawn(make, RIGHTS)
  gets(task.join(t))

timed(unit) : Unit → Int ← task.scope(timedIn)
timedIn(unit) ←
  _ ← task.spawn(holder, RIGHTS)
  t ← task.spawn(make, RIGHTS)
  r ← task.joinUntil(t, soon(100))
  gets(r.value)

# The first result counts, and then the other task releases something.
limited(unit) : Unit → Int ←
  both ← task.bothUntil(holder, make, RIGHTS, soon(10))
  has(7)

mapped(unit) : Unit → Int ← task.scope(mappedIn)
mappedIn(unit) ←
  _ ← task.spawn(helper, RIGHTS)
  all ← task.mapConcurrent(2, n ↦ n + make(()), [1, 2, 3], RIGHTS)
  has(all[0])

# Only a stop ends the inner loop, and then the outer next as well.
nested(unit) : Unit → Int ← task.scope(nestedIn)
nestedIn(unit) ←
  _ ← task.spawn(helper, RIGHTS)
  _ ← task.serve(helper, work("inner", 5), bye("inner"))
  has(7)

scoped(unit) : Unit → Int ← task.scope(scopedIn)
scopedIn(unit) ←
  _ ← task.spawn(u ↦ task.scope(ownerOf(helper)), RIGHTS)
  has(make(()))

# A task that next started acknowledges the item, in the release of next.
acknowledged(unit) : Unit → Int ← task.scope(acknowledgedIn)
acknowledgedIn(unit) ←
  _ ← task.spawn(helper, RIGHTS)
  task.bracket("r", item, settles(acknowledge))
acknowledge(unit) ←
  t ← task.spawn(shortly, RIGHTS)
  match task.join(t)
    Some(_) → print("acknowledged")
    None → print("not acknowledged")

# What a stop cancels never looks like a result.
waiting(unit) : Unit → Int ← task.scope(waitingIn(holder))
waitingBusy(unit) : Unit → Int ← task.scope(waitingIn(busyHelper))
waitingIn(body, unit) ←
  t ← task.spawn(body, RIGHTS)
  awaited(t)
# The task is cancelled while next releases, before next waits for it.
waitingLater(unit) : Unit → Int ← task.scope(waitingLaterIn)
waitingLaterIn(unit) ←
  t ← task.spawn(helper, RIGHTS)
  _ ← task.bracket("r", n ↦ 1, slowly)
  awaited(t)
awaited(t) ←
  r ← task.joinUntil(t, soon(40))
  match r.value
    Some(n) → has(n)
    None → if r.timedOut then has(7) else missing(())

# The release starts a task and leaves it behind.
spawning(unit) : Unit → Int ← task.scope(spawningIn)
spawningIn(unit) ←
  _ ← task.bracket("r", nothing, leavesOne)
  has(make(()))
leavesOne(name, outcome) ←
  _ ← task.spawn(helper, RIGHTS)
  ()

# It leaves a group behind, and there is a scope in that.
left(unit) : Unit → Int ← task.scope(leftIn)
leftIn(unit) ←
  _ ← task.bracket("r", nothing, leavesGroup)
  has(make(()))
leavesGroup(name, outcome) ←
  _ ← task.spawn(u ↦ task.both(scoped, holder, RIGHTS), RIGHTS)
  task.yield()

# The channel ends when its producer has been cancelled.
closed(unit) : Unit → Int ← task.scope(closedIn(helper))
closedBusy(unit) : Unit → Int ← task.scope(closedIn(busyHelper))
closedIn(body, unit) ←
  link ← task.channel(1, 0)
  _ ← task.spawn(produces(body, link.sender), RIGHTS)
  gets(task.receive(link.receiver))
# The channel has ended before next receives.
closedLater(unit) : Unit → Int ← task.scope(closedLaterIn)
closedLaterIn(unit) ←
  link ← task.channel(1, 0)
  _ ← task.spawn(produces(helper, link.sender), RIGHTS)
  _ ← task.bracket("r", n ↦ 1, slowly)
  gets(task.receive(link.receiver))
produces(body, link, unit) ← task.bracket("r", name ↦ body(()), closes(link))
closes(link, name, outcome) ← task.closeSend(link)

# This channel ended before the stop. That a cancelled task closes it again
# changes nothing, so next goes on with its item.
finished(unit) : Unit → Int ← task.scope(finishedIn)
finishedIn(unit) ←
  link ← task.channel(1, 0)
  _ ← task.spawn(closesTwice(link.sender), RIGHTS)
  n ← task.bracket("r", item, slowly)
  match task.receive(link.receiver)
    Some(more) → n + more
    None → n
closesTwice(link, unit) ← task.bracket("r", closesOnce(link), closes(link))
closesOnce(link, name) ←
  _ ← task.closeSend(link)
  helper(())

# A task of next only waits for its own task to end.
lastWait(unit) : Unit → Int ← task.scope(lastWaitIn)
lastWaitIn(unit) ←
  _ ← task.spawn(u ↦ task.scope(startsHelper), RIGHTS)
  has(make(()))
startsHelper(unit) ←
  _ ← task.spawn(helper, RIGHTS)
  1

# A task of next releases something, with a task that it starts for that.
acknowledgedInside(unit) : Unit → Int ← task.scope(acknowledgedInsideIn)
acknowledgedInsideIn(unit) ←
  _ ← task.spawn(u ↦ task.scope(acknowledges), RIGHTS)
  has(make(()))
acknowledges(unit) ← task.bracket("r", n ↦ 1, settles(acknowledge))

# A helper that waits for a group, which has nothing to release.
grouped(unit) : Unit → Int ← task.scope(groupedIn)
groupedIn(unit) ←
  _ ← task.spawn(u ↦ task.both(helper, helper, RIGHTS), RIGHTS)
  has(make(()))

# What the next of an inner loop starts is part of the outer one after that.
starting(unit) : Unit → Int ← task.scope(startingIn)
startingIn(unit) ←
  _ ← task.serve(startsOne, work("inner", 5), bye("inner"))
  has(7)
startsOne(unit) : Unit → Int ←
  _ ← task.spawn(helper, RIGHTS)
  make(())

# A producer that is a loop as well.
looped(unit) : Unit → Int ← task.scope(loopedIn)
loopedIn(unit) ←
  link ← task.channel(1, 0)
  _ ← task.spawn(feeds(link.sender), RIGHTS)
  gets(task.receive(link.receiver))
feeds(link, unit) ← task.serve(helper, puts(link), ends(link))
puts(link, item) ← discarded(task.send(link, item))
ends(link, reason) ← task.closeSend(link)

# The receiver is cancelled while next has its item. The message comes back at
# once, so next goes on.
logged(unit) : Unit → Int ← task.scope(loggedIn)
loggedIn(unit) ←
  link ← task.channel(8, 0)
  _ ← task.spawn(takes(helper, link.receiver), RIGHTS)
  n ← task.bracket("r", item, slowly)
  _ ← discarded(task.send(link.sender, n))
  n

# A message comes back when its receiver has been cancelled.
refused(unit) : Unit → Int ← task.scope(refusedIn(helper))
refusedBusy(unit) : Unit → Int ← task.scope(refusedIn(busyHelper))
refusedIn(body, unit) ←
  link ← task.channel(1, 0)
  _ ← task.spawn(takes(body, link.receiver), RIGHTS)
  _ ← discarded(task.send(link.sender, 1))
  match task.send(link.sender, 2)
    Ok(_) → has(3)
    Err(_) → missing(())

# next waits because the channel is full. The receiver takes a message, and is
# cancelled before next goes on.
refusedTaken(unit) : Unit → Int ← task.scope(refusedTakenIn)
refusedTakenIn(unit) ←
  link ← task.channel(1, 0)
  _ ← task.spawn(takesFirst(link.receiver), RIGHTS)
  match second(link.sender)
    Ok(_) → has(3)
    Err(_) → missing(())
second(link) ←
  _ ← discarded(task.send(link, 1))
  task.send(link, 2)
takesFirst(link, unit) ←
  _ ← rest(10)
  _ ← task.receive(link)
  _ ← busy(())
  _ ← busy(())
  _ ← busy(())
  task.scope(ownerOf(helper))

# The same for a task that next leaves behind. Only that task ends.
refusedParked(unit) : Unit → Int ← task.scope(refusedParkedIn)
refusedParkedIn(unit) ←
  link ← task.channel(1, 0)
  _ ← task.spawn(takesFirst(link.receiver), RIGHTS)
  _ ← task.spawn(sendsSecond(link.sender), RIGHTS)
  has(5)
sendsSecond(link, unit) ← match second(link)
  Ok(_) → 3
  Err(_) → missing(())

# The channel is full, and its receiver is cancelled while next releases.
refusedLater(unit) : Unit → Int ← task.scope(refusedLaterIn)
refusedLaterIn(unit) ←
  link ← task.channel(1, 0)
  _ ← task.spawn(takes(helper, link.receiver), RIGHTS)
  _ ← discarded(task.send(link.sender, 1))
  _ ← task.bracket("r", n ↦ 1, slowly)
  match task.send(link.sender, 2)
    Ok(_) → has(3)
    Err(_) → missing(())
takes(body, link, unit) ←
  _ ← body(())
  task.receive(link)
"#,
        &cases,
    );
    let plan = cases.engines.plan();
    for (index, body) in bodies.iter().enumerate() {
        // Something happens every 5 ns, and also after 18.
        for stop in [0, 5, 10, 11, 15, 16, 18, 19, 20, 25, 30, 35, 40] {
            let (run, builds) = cases.outputs(&plan, index, &[stop]);
            let program = format!("{body}, stop at {stop}");
            for (engine, build) in builds {
                assert_eq!(run.stdout, build.stdout, "{engine}: {program}");
                assert_eq!(run.result, build.result, "{engine}: {program}");
            }
            let count = |text| run.stdout.matches(text).count();
            assert_eq!(
                count("has it"),
                count("a begins"),
                "{program}\n{}",
                run.stdout
            );
            assert_eq!(count("a terminated"), 1, "{program}\n{}", run.stdout);
            for wrong in ["got none", "not acknowledged"] {
                assert_eq!(count(wrong), 0, "{program}\n{}", run.stdout);
            }
            let end = *run.printed.last().unwrap();
            assert!(
                end <= stop + 80,
                "{program}: ended at {end}\n{}",
                run.stdout
            );
        }
    }
}

/// The interpreter needs a large stack if it is not optimized.
fn with_large_stack(test: fn()) {
    let thread = std::thread::Builder::new().stack_size(16 << 20);
    thread.spawn(test).unwrap().join().unwrap();
}

#[test]
fn no_item_is_lost() {
    with_large_stack(|| check_items(|body| format!("{body}(())")));
}

#[test]
fn no_item_is_lost_in_a_child() {
    with_large_stack(|| check_items(|body| format!("child({body})")));
}

#[test]
fn no_item_is_lost_in_a_release() {
    with_large_stack(|| check_items(|body| format!("released({body})")));
}

/// The other task can run its siblings on top of itself.
#[test]
fn no_item_is_lost_beside_another_task() {
    with_large_stack(|| check_items(|body| format!("beside({body})")));
}

/// A loop takes turns with other tasks before each item, also if it has items
/// without waiting.
#[test]
fn a_loop_that_never_waits_leaves_time_for_others() {
    let cases = Cases::new(
        r#"
ready(unit) : Unit → Int ← 1
handle(item) : Int → Unit ← busy(())
endless(name, unit) : String × Unit → Unit ← task.serve(ready, handle, bye(name))

limited(unit) : Unit → Unit ← task.scope(joining)
joining(unit) ←
  t ← task.spawn(endless("a"), RIGHTS)
  r ← task.joinUntil(t, clock.after(clock.monotonicNow(), clock.nanoseconds(20)))
  print(f"timed out {r.timedOut}")

grouped(unit) : Unit → Unit ←
  limit ← clock.after(clock.monotonicNow(), clock.nanoseconds(20))
  both ← task.bothUntil(endless("a"), endless("b"), RIGHTS, limit)
  print(f"timed out {both = None()}")

asker(unit) : Unit → Unit ←
  _ ← rest(20)
  _ ← print("asker")
  task.requestStop()

# More loops than the 64 frames that may be active at once.
crowd(unit) : Unit → Unit ← task.scope(crowded)
crowded(unit) ←
  _ ← map(n ↦ start(endless("a")), 0..<70)
  _ ← task.spawn(asker, RIGHTS)
  print("started")
start(body) ←
  _ ← task.spawn(body, RIGHTS)
  0

# The loop runs in the owner of the scope.
owner(unit) : Unit → Unit ← task.scope(owning)
owning(unit) ←
  _ ← task.spawn(asker, RIGHTS)
  endless("a", ())
"#,
        &[
            ("joinUntil", "limited(())"),
            ("bothUntil", "grouped(())"),
            ("crowd", "crowd(())"),
            ("owner", "owner(())"),
        ],
    );
    cases.check("joinUntil", &[], "timed out true / end");
    cases.check("bothUntil", &[], "timed out true / end");
    let all = "a requested / ".repeat(70);
    cases.check("crowd", &[], &format!("started / asker / {all}end"));
    cases.check("owner", &[], "asker / a requested / end");
}

/// After a stop, the failure of a sibling cancels a task. A release then joins
/// it, and starts another one before the scope has cleaned up the first.
#[test]
fn a_release_can_join_a_cancelled_task_and_start_another() {
    let cases = Cases::new(
        r#"
quick(unit) : Unit → Unit ← ()
fails(unit) : Unit → Int ←
  _ ← task.requestStop()
  quotient(1, 0)
pair(unit) : Unit → Unit ←
  _ ← task.both(fails, wait(20), RIGHTS)
  ()
next(unit) : Unit → Unit ←
  _ ← task.spawn(pair, RIGHTS)
  rest(5)
ignore(unit) : Unit → Unit ← ()

release(ticket, outcome) ←
  _ ← task.serve(next, ignore, bye("a"))
  _ ← task.yield()
  gone ← task.join(ticket)
  _ ← print(f"cancelled {gone = None()}")
  _ ← task.spawn(quick, [])
  _ ← task.yield()
  print("released")
body(ticket) ← ()
owner(unit) ←
  ticket ← task.spawn(wait(10), RIGHTS)
  task.bracket(ticket, body, release)
"#,
        &[("release", "task.scope(owner)")],
    );
    let expected = "a requested / cancelled true / released ! \
                    division by zero [task root/1/0] [task root]";
    cases.check("release", &[], expected);
}

/// About a thousand items, with a task for each. The scope has room for 256 at a
/// time, so tasks that have ended must not count.
#[test]
fn a_loop_can_spawn_a_task_for_each_item() {
    let cases = Cases::new(
        r#"
answer(item, unit) : Int × Unit → Int ←
  _ ← rest(3)
  item
handle(item) : Int → Unit ←
  _ ← task.spawn(answer(item), RIGHTS)
  ()
stuck(item) : Int → Unit ←
  _ ← task.spawn(wait(5000), RIGHTS)
  ()

asker(unit) : Unit → Unit ←
  _ ← rest(1000)
  _ ← print("asker")
  task.requestStop()

serving(work, unit) ←
  _ ← task.spawn(asker, RIGHTS)
  task.serve(wait(1), work, bye("a"))
"#,
        &[
            ("quick", "task.scope(serving(handle))"),
            ("stuck", "task.scope(serving(stuck))"),
        ],
    );
    cases.check("quick", &[], "asker / a requested / end");
    let full = "task scope permits at most 256 tasks at a time; \
                one that has ended counts until its ticket is joined [task root]";
    cases.check("stuck", &[], &format!("! {full}"));
}

/// Only `work` reads the ticket, which reaches it as the item of the loop. Nothing
/// reads the result of the loop.
#[test]
fn an_item_can_be_a_ticket() {
    let cases = Cases::new(
        r#"
answer(item, unit) : Int × Unit → Int ←
  _ ← rest(3)
  item
starts(unit) ← task.spawn(answer(7), RIGHTS)
joins(ticket) ←
  value ← task.join(ticket)
  _ ← print(f"joined {value = Some(7)}")
  task.requestStop()
serving(unit) ←
  _ ← task.serve(starts, joins, bye("a"))
  ()
"#,
        &[("ticket", "task.scope(serving)")],
    );
    cases.check("ticket", &[], "joined true / a requested / end");
}

/// Each item is the ticket of a task that `next` started. `work` waits, starts
/// others in the same scope, and joins it only then. After 300 rounds the scope
/// has forgotten many tasks, but never one that the loop still asks for. A stop
/// comes at each part of a round.
#[test]
fn a_ticket_outlives_the_tasks_that_a_scope_forgets() {
    let cases = Cases::new(
        r#"
answer(unit) : Unit → Int ←
  _ ← rest(1)
  7
quick(unit) : Unit → Unit ← ()
unread(unit) ←
  _ ← task.spawn(quick, [])
  ()
starts(unit) ←
  _ ← unread(())
  ticket ← task.spawn(answer, RIGHTS)
  _ ← rest(2)
  _ ← unread(())
  ticket
joins(ticket) ←
  _ ← task.yield()
  _ ← unread(())
  _ ← unread(())
  _ ← rest(1)
  _ ← unread(())
  value ← task.join(ticket)
  if value = Some(7) then () else print("lost")
serving(unit) ← task.serve(starts, joins, bye("a"))
held(name) : String → Unit ← task.scope(serving)
"#,
        &[
            ("scope", "task.scope(serving)"),
            ("bracket", r#"hold("t", held)"#),
        ],
    );
    for stop in [0, 1, 2, 3, 4, 5, 900, 901, 902, 903] {
        cases.check("scope", &[stop], "a terminated / end");
    }
    cases.check("bracket", &[901], "a terminated / t ok / end");
}

#[test]
fn other_ends_of_a_loop() {
    let cases = Cases::new(
        r#"
asks(name, item) : String × Int → Unit ←
  _ ← work(name, 5, item)
  task.requestStop()
asking(unit) : Unit → Unit ← task.serve(wait(10), asks("a"), bye("a"))

besideAsking(unit) : Unit → Unit ←
  _ ← task.both(loop("b", 100, 1), asking, RIGHTS)
  ()

# Nobody asked the program to stop, so shutdown does not run.
cancelled(unit) : Unit → Unit ← task.scope(cancels)
cancels(unit) ←
  t ← task.spawn(loop("t", 10, 5), RIGHTS)
  _ ← rest(12)
  _ ← task.cancel(t)
  print("cancelled")

# The program goes on without the loop, so a signal ends it at once.
outlived(unit) : Unit → Unit ← task.scope(outlives)
outlives(unit) ←
  _ ← cancels(())
  rest(20)

# A release is not cancelled, but its loop ends.
endsWith(name, outcome) ← loop(name, 10, 5, ())
inRelease(unit) : Unit → Int ← task.bracket("r", waits, endsWith)
waits(name) : String → Int ←
  _ ← rest(3)
  1
released(unit) : Unit → Unit ←
  _ ← inRelease(())
  print("released")
"#,
        &[
            ("asks", "asking(())"),
            ("asks beside another loop", "besideAsking(())"),
            ("is cancelled", "cancelled(())"),
            ("is outlived", "outlived(())"),
            ("in a release", "released(())"),
        ],
    );
    cases.check("asks", &[], "a begins 10 / a ends 10 / a requested / end");
    // One request is enough. The next one cancels.
    cases.check("asks", &[17], "a begins 10 / a ends 10 / a requested / end");
    cases.check(
        "asks beside another loop",
        &[],
        "a begins 10 / a ends 10 / a requested / b requested / end",
    );
    cases.check("is cancelled", &[], "t begins 10 / cancelled / end");
    cases.check("is outlived", &[], "t begins 10 / cancelled / end");
    cases.check("is outlived", &[20], "t begins 10 / cancelled !");
    cases.check(
        "in a release",
        &[15],
        "r begins 10 / r ends 10 / r terminated / released / end",
    );
}

/// A stop at the same time as something else.
#[test]
fn a_stop_beside_other_events() {
    let cases = Cases::new(
        r#"
# The task is cancelled before its loop can end.
cancelled(unit) : Unit → Unit ← task.scope(cancels)
cancels(unit) ←
  t ← task.spawn(u ↦ hold("t", looping), RIGHTS)
  _ ← rest(5)
  _ ← task.requestStop()
  _ ← task.cancel(t)
  print("cancelled")
looping(name) : String → Unit ← loop(name, 10, 5, ())

failing(unit) : Unit → Unit ← task.serve(breaks, work("a", 5), bye("a"))
breaks(unit) : Unit → Int ← task.bracket("r", waits, fails)
waits(name) : String → Int ← wait(100, ())
fails(name, outcome) ←
  _ ← print("fails")
  _ ← quotient(1, 0)
  ()

# The intake has ended, and then the task is cancelled before it goes on.
together(unit) : Unit → Unit ←
  _ ← task.both(u ↦ hold("t", looping), asksAndFails, RIGHTS)
  ()
asksAndFails(unit) : Unit → Unit ←
  _ ← rest(5)
  _ ← task.requestStop()
  _ ← task.yield()
  _ ← quotient(1, 0)
  ()

# The same with a deadline. So shutdown does not begin, and does not close the
# channel.
expiring(unit) : Unit → Unit ← task.scope(expires)
expires(unit) ←
  link ← task.channel(1, 0)
  _ ← task.spawn(listens(link.receiver), RIGHTS)
  t ← task.spawn(u ↦ hold("t", closesAtEnd(link.sender)), RIGHTS)
  _ ← task.spawn(asksAndWorks, RIGHTS)
  _ ← task.joinUntil(t, clock.after(clock.monotonicNow(), clock.nanoseconds(10)))
  _ ← rest(5)
  _ ← print("owner closes")
  task.closeSend(link.sender)
asksAndWorks(unit) : Unit → Unit ←
  _ ← rest(8)
  _ ← task.requestStop()
  _ ← task.yield()
  busy(())
closesAtEnd(link, name) ← task.serve(wait(100), work("a", 5), reason ↦ task.closeSend(link))
listens(link, unit) ← match task.receive(link)
  Some(n) → print(f"got {n + 0}")
  None → print("closed")

# The task has not begun when the intake ends.
unborn(unit) : Unit → Unit ← task.scope(bears)
bears(unit) ← task.serve(asksAndStarts, work("a", 5), bye("a"))
asksAndStarts(unit) : Unit → Int ←
  _ ← task.requestStop()
  _ ← task.spawn(speaks, RIGHTS)
  wait(100, ())
speaks(unit) : Unit → Unit ←
  _ ← rest(50)
  print("it lives")

# The stop comes in a release, when next has its item. The task has not begun.
late(unit) : Unit → Unit ← task.scope(startsLate)
startsLate(unit) ← task.serve(hasOne, work("a", 5), bye("a"))
hasOne(unit) : Unit → Int ←
  _ ← task.spawn(u ↦ task.bracket("late", one, undone), RIGHTS)
  task.bracket("r", one, asksAndRests)
one(name) : String → Int ← 1
# The same if the first thing that the task would do is no wait.
silent(unit) : Unit → Unit ← task.scope(startsSilent)
startsSilent(unit) ← task.serve(hasOneToo, work("a", 5), bye("a"))
hasOneToo(unit) : Unit → Int ←
  _ ← task.spawn(u ↦ print("it lives"), RIGHTS)
  task.bracket("r", one, asksAndRests)
asksAndRests(name, outcome) ←
  _ ← task.requestStop()
  rest(50)

# A yield that begins after the stop ends the loop at once, before the other
# task has its turn, which is ready.
unyielding(unit) : Unit → Unit ← task.scope(yieldsLate)
yieldsLate(unit) ←
  link ← task.channel(1, 0)
  _ ← task.spawn(other(link.receiver), RIGHTS)
  task.serve(asksAndYields(link.sender), work("a", 5), bye("a"))
other(link, unit) ←
  _ ← task.receive(link)
  print("other turn")
asksAndYields(link, unit) ←
  _ ← task.requestStop()
  _ ← task.send(link, 1)
  _ ← task.yield()
  1

# The yield before next is a wait as well.
yielding(unit) : Unit → Unit ←
  _ ← task.both(u ↦ task.serve(yields, work("a", 5), bye("a")), long, RIGHTS)
  ()
yields(unit) : Unit → Int ←
  _ ← print("goes on")
  wait(100, ())
long(unit) : Unit → Unit ←
  _ ← busy(())
  _ ← busy(())
  _ ← busy(())
  rest(20)

# next has its item. A task that it started releases something when the stop
# comes. That takes its time, in a scope with other tasks too, and does not
# cancel the task, so the bracket around it gets Ok.
releasing(body, unit) : (Unit → Int) × Unit → Unit ← task.serve(held(body), work("a", 5), bye("a"))
held(body, unit) ← task.scope(heldIn(body))
heldIn(body, unit) ←
  _ ← task.spawn(body, RIGHTS)
  1
plain(unit) : Unit → Int ← task.bracket("outer", inside, undone)
undone(name, outcome) ← match outcome
  Ok(_) → print(f"{name} ok")
  Err(_) → print(f"{name} did not return")
inside(name) : String → Int ← task.bracket(clock.monotonicNow(), start ↦ 1, slowly)
slowly(start, outcome) ←
  _ ← rest(20)
  passed ← clock.asNanoseconds(clock.since(clock.monotonicNow(), start))
  print(f"released after {passed}")
beside(unit) : Unit → Int ← task.scope(besideIn)
besideIn(unit) ←
  _ ← task.spawn(wait(100), RIGHTS)
  plain(())

# What an inner next started belongs to the outer one when that goes on. The
# stop comes in a later inner next.
passedOn(unit) : Unit → Unit ← task.scope(passesOn)
passesOn(unit) ← task.serve(innerStarts, work("a", 5), bye("a"))
innerStarts(unit) ←
  _ ← task.serve(startsOne, work("inner", 5), bye("inner"))
  1
startsOne(unit) ←
  _ ← task.spawn(speaks, RIGHTS)
  _ ← rest(10)
  1

# next and work get the same map each time, also if it is a field. So nothing
# may update it in place.
type Known ← ⟨names: Map Int Int⟩
mapping(unit) : Unit → Unit ←
  known ← ⟨names: mapInsert(1, 10, mapFromEntries([(0, 0)]))⟩
  loose ← mapInsert(3, 30, mapFromEntries([(2, 20)]))
  task.serve(growing(loose), grown(known), reason ↦ print(f"{length(known.names)} {length(loose)}"))
growing(loose, unit) ←
  _ ← rest(10)
  length(mapInsert(length(loose) + 100, 1, loose))
grown(known, item) : Known × Int → Unit ←
  more ← ⟨known ∥ names: mapInsert(length(known.names) + 100, 1, known.names)⟩
  print(f"{item} {length(more.names)}")

# The outer next waits only in the inner loop.
nested(unit) : Unit → Unit ← task.serve(inner, work("a", 5), bye("a"))
inner(unit) : Unit → Int ←
  _ ← task.serve(quick, spend, bye("inner"))
  1
quick(unit) : Unit → Int ←
  _ ← busy(())
  1
spend(item) : Int → Unit ← busy(())

# No loop is left when the signal comes, but the program is finishing.
asks(item) : Int → Unit ← task.requestStop()
after(unit) : Unit → Unit ←
  _ ← task.serve(wait(10), asks, bye("a"))
  _ ← rest(20)
  print("after")

# The deadline of a join comes at the same moment.
joining(unit) : Unit → Unit ← task.scope(joins)
joins(unit) ←
  t ← task.spawn(loop("t", 10, 5), RIGHTS)
  r ← task.joinUntil(t, clock.after(clock.monotonicNow(), clock.nanoseconds(5)))
  print(f"timed out {r.timedOut}, tied {r.tied}")
"#,
        &[
            ("cancelled", "cancelled(())"),
            ("failing", "failing(())"),
            ("together", "together(())"),
            ("expiring", "expiring(())"),
            ("unborn", "unborn(())"),
            ("late", "late(())"),
            ("silent", "silent(())"),
            ("unyielding", "unyielding(())"),
            ("yielding", "yielding(())"),
            ("releasing", "releasing(plain, ())"),
            ("releasing in a scope", "releasing(beside, ())"),
            ("passed on", "passedOn(())"),
            ("mapping", "mapping(())"),
            ("nested", "nested(())"),
            ("after", "after(())"),
            ("joining", "joining(())"),
        ],
    );
    cases.check("cancelled", &[], "cancelled / t cancelled / end");
    cases.check("failing", &[5], "fails ! division by zero");
    let failed = "t cancelled ! division by zero [task root/1]";
    cases.check("together", &[], failed);
    let expired = "t cancelled / owner closes / closed / end";
    cases.check("expiring", &[], expired);
    cases.check("unborn", &[], "a requested / end");
    let late = "a begins 1 / a ends 1 / a requested / end";
    cases.check("late", &[], late);
    cases.check("silent", &[], late);
    cases.check("unyielding", &[], "a requested / other turn / end");
    cases.check("yielding", &[1], "a terminated / end");
    let released = "released after 20 / outer ok / a begins 1 / a ends 1 / a terminated / end";
    cases.check("releasing", &[5], released);
    cases.check("releasing in a scope", &[5], released);
    cases.check("mapping", &[35], "3 3 / 3 3 / 3 3 / 2 2 / end");
    let passed = "inner begins 1 / inner ends 1 / a terminated / end";
    cases.check("passed on", &[17], passed);
    for stop in 10..20 {
        cases.check("nested", &[stop], "a terminated / end");
    }
    cases.check("after", &[20], "a requested / after / end");
    cases.check(
        "joining",
        &[5],
        "t terminated / timed out false, tied true / end",
    );
}

#[test]
fn every_keeps_its_times_and_skips_missed_ones() {
    let cases = Cases::new(
        r#"
now(start) ← clock.asNanoseconds(clock.since(clock.monotonicNow(), start))

tick(start, n, unit) ←
  at ← now(start)
  _ ← print(f"tick {at}")
  rest(n)

ticks(every, n) ← clock.every(clock.nanoseconds(every), tick(clock.monotonicNow(), n), bye("a"))
"#,
        &[
            ("short work", "ticks(10, 3)"),
            ("long work", "ticks(10, 25)"),
            ("zero", "ticks(0, 1)"),
            ("negative", "ticks(-5, 1)"),
        ],
    );
    let expected = "tick 10 / tick 20 / tick 30 / a terminated / end";
    cases.check("short work", &[35], expected);
    let expected = "tick 10 / tick 40 / tick 70 / a terminated / end";
    cases.check("long work", &[72], expected);
    for name in ["zero", "negative"] {
        cases.check(name, &[], "! division by zero");
    }
}

#[track_caller]
fn refused(main: &str, expected: &str) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("main.tes");
    std::fs::write(&path, format!("{PRELUDE}{main}")).unwrap();
    let linked = Project::load(&path).unwrap().link().unwrap();
    let error = match linked.scalar_plan() {
        Ok(_) => panic!("accepted:\n{main}"),
        Err(error) => error.to_string(),
    };
    assert!(error.contains(expected), "{error}");
}

#[test]
fn next_can_use_channels_that_it_opens() {
    let cases = Cases::new(
        r#"
fill(sender, unit) ←
  _ ← rest(5)
  _ ← task.send(sender, 4)
  ()
first(unit) ←
  link ← task.channel(1, 0)
  _ ← task.spawn(fill(link.sender), RIGHTS)
  match task.receive(link.receiver)
    Some(item) → item
    None → 0
# Sending to a channel of the program is also allowed.
next(log, unit) ←
  _ ← task.send(log.sender, 1)
  task.scope(first)
body(unit) ←
  log ← task.channel(8, 0)
  _ ← task.serve(next(log), work("a", 3), bye("a"))
  _ ← task.closeSend(log.sender)
  last ← task.receive(log.receiver)
  print(f"logged {last = Some(1)}")
"#,
        &[("log", "task.scope(body)")],
    );
    let one = "a begins 4 / a ends 4";
    let end = "a terminated / logged true / end";
    cases.check("log", &[3], end);
    cases.check("log", &[6], &format!("{one} / {end}"));
    cases.check("log", &[14], &format!("{one} / {one} / {end}"));
}

#[test]
fn loops_that_cannot_end_well_are_refused() {
    let lost = "messages would be lost when the program stops";
    refused(
        r#"
got(inbox, unit) ← task.receive(inbox)
drop(item) ← ()
body(unit) ←
  numbers ← task.channel(1, 0)
  task.serve(got(numbers.receiver), drop, bye("a"))
main() : () → Unit ← task.scope(body)
"#,
        lost,
    );
    // Through a field, inside a scope of its own.
    refused(
        r#"
got(numbers, unit) ← task.scope(within(numbers))
within(numbers, unit) ← task.receive(numbers.receiver)
drop(item) ← ()
body(unit) ←
  numbers ← task.channel(1, 0)
  task.serve(got(numbers), drop, bye("a"))
main() : () → Unit ← task.scope(body)
"#,
        lost,
    );
    // In a value of another type.
    for got in [
        "match Some(numbers.receiver)\n  Some(inbox) → task.receive(inbox)\n  None → None()",
        "map(inbox ↦ task.receive(inbox), [numbers.receiver])",
        "task.receive(if true then numbers.receiver else numbers.receiver)",
    ] {
        let source = format!(
            r#"
got(numbers, unit) ← {got}
drop(item) ← ()
body(unit) ←
  numbers ← task.channel(1, 0)
  task.serve(got(numbers), drop, bye("a"))
main() : () → Unit ← task.scope(body)
"#
        );
        refused(&source, lost);
        // The message leads with the line of the program itself.
        refused(&source, "main.tes:line");
    }
    refused(
        r#"
count(item) : Int → Int ← item + 1
main() : () → Unit ← task.serve(wait(1), count, bye("a"))
"#,
        "the work function of serve must return Unit, got Int",
    );
}
