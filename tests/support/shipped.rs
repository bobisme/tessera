//! Tasks that sleep and read clocks: `tessera run`, a stock build and packaged
//! builds as they ship, all on one preloaded clock. It moves only when a program
//! waits, and by 3 ns with each reading of the wall clock, which stands for work.
#[path = "fake_clock.rs"]
mod fake_clock;
#[path = "packaged.rs"]
mod packaged;

use fake_clock::FakeClock;
use packaged::{Packaged, call, distribution::llvm_helper, limited, text};
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

/// How far the monotonic clock moves with each reading. The engines read it a
/// different number of times, so it stands still, or fails at the second one.
const STILL: &str = "5 0 0";
const BACKWARDS: &str = "5 0 -1";
/// Near the end of the range of an instant, each reading counts.
const MOVING: &str = "5 0 1";

struct Shipped {
    source: PathBuf,
    /// The backend and the executable.
    builds: Vec<(&'static str, PathBuf)>,
    clock: FakeClock,
    root: PathBuf,
    /// Compare how long a program waits, and not in how many pieces. `run`
    /// also stops at the end of a wait that an outer owner is in.
    merged: bool,
}

struct Seen {
    ok: bool,
    /// Whether the program read the monotonic clock, which it does only here.
    read: bool,
    /// Sleeps with their nanoseconds, and lines written, in order.
    log: String,
    stdout: String,
    stderr: String,
}

impl Shipped {
    fn new(packaged: &Packaged, name: &str, body: &str) -> Self {
        let mut program = packaged.program(name, body);
        program.effects = true;
        let backends = ["rust"].into_iter().chain(llvm_helper::backends());
        let build = |backend| {
            let (built, binary) = packaged.build(&program, backend);
            assert!(built.status.success(), "{name} {backend}: {built:?}");
            (backend, binary)
        };
        let builds: Vec<_> = backends.map(build).collect();
        let source = program.source.clone();
        let root = source.with_extension("clock");
        fs::create_dir(&root).unwrap();
        Self {
            clock: FakeClock::new(&root),
            source,
            builds,
            root,
            merged: false,
        }
    }

    fn on(&self, start: &str, mut command: Command, input: &str, flags: &[&str]) -> Seen {
        command.args(flags);
        self.clock.set(&mut command, "7 0");
        command
            .env("FAKE_MONOTONIC", start)
            .env("FAKE_WORK", "3")
            .current_dir(&self.root);
        let output = call(&mut command, input);
        let log = self.clock.log();
        let read = log.contains('m');
        let mut log = log.replace(['m', 'r'], "");
        if self.merged {
            log = merged(&log);
        } else if start == MOVING {
            log.clear(); // How long a sleep takes depends on the readings.
        }
        Seen {
            ok: output.status.success(),
            read,
            log: log.trim_end_matches('w').to_owned(),
            stdout: text(&output.stdout).to_owned(),
            stderr: text(&output.stderr).to_owned(),
        }
    }

    /// Compare every build with `tessera run`, and return what that did.
    fn compare(&self, start: &str, input: &str, flags: &[&str]) -> Seen {
        let json = flags.contains(&"--json");
        let mut reference = limited(Path::new(env!("CARGO_BIN_EXE_tessera")));
        reference.arg("run").arg(&self.source).arg("-");
        let run = self.on(start, reference, input, flags);
        for (backend, binary) in &self.builds {
            let seen = self.on(start, limited(binary), input, flags);
            let at = format!("{:?} {backend} {input} {start} {flags:?}", self.source);
            assert_eq!(
                (seen.ok, seen.read, &seen.stdout, &seen.log),
                (run.ok, run.read, &run.stdout, &run.log),
                "{at}\n{}\n{}",
                seen.stderr,
                run.stderr
            );
            if *backend != "rust" {
                assert_eq!(seen.stderr, run.stderr, "{at}");
            } else if json && !run.ok {
                // Stock text names lines, and stock always names the operation
                // that waits when the clock fails (bn-382g0).
                let [mut seen, mut run] = [&seen, &run].map(|seen| parse(&seen.stderr));
                let message = run["message"].as_str().unwrap();
                if message.contains("regressed") || run["operation"].is_null() {
                    seen["operation"].take();
                    run["operation"].take();
                }
                // Stock does not read the clock when a child calls `sleepUntil`,
                // so it reports the next wait here (bn-382g0).
                if start == BACKWARDS && self.source.ends_with("until-in-a-child.tes") {
                    assert_eq!(seen["class"], run["class"], "{at}");
                    continue;
                }
                assert_eq!(seen, run, "{at}");
            }
        }
        run
    }
}

/// Add up sleeps with nothing between them.
fn merged(log: &str) -> String {
    let pieces = log.split_inclusive('w').map(|piece| {
        let (sleeps, line) = match piece.strip_suffix('w') {
            Some(sleeps) => (sleeps, "w"),
            None => (piece, ""),
        };
        let total: i64 = (sleeps.split('s').skip(1))
            .map(|nanos| nanos.parse::<i64>().unwrap())
            .sum();
        format!("{total}{line}")
    });
    pieces.collect()
}

fn parse(json: &str) -> Value {
    serde_json::from_str(json).unwrap_or_else(|error| panic!("{error}: {json}"))
}

const GRANTS: [&str; 4] = ["--stdout", "--timer", "--clock-monotonic", "--clock-wall"];

#[test]
fn random_programs_wait_in_the_same_order() {
    let given = std::env::var("TESSERA_CANCEL_SEED").ok();
    let seed = (given.as_ref()).map_or(super::DEFAULT_SEED, |seed| seed.parse().unwrap());
    let packaged = Packaged::new();
    let program = super::program(seed, super::Features::UntimedTasks);
    let mut shipped = Shipped::new(&packaged, "random", &program);
    shipped.merged = true;
    let (mut finished, mut failed, mut waited) = (0, 0, 0);
    for case in 0..super::CASES {
        let run = shipped.compare(STILL, &case.to_string(), &GRANTS);
        assert!(run.read);
        finished += usize::from(run.ok);
        failed += usize::from(!run.ok);
        waited += (run.log.split('w'))
            .filter(|nanos| nanos.parse().is_ok_and(|nanos: i64| nanos > 0))
            .count();
    }
    let summary = format!("{finished} finished, {failed} failed, {waited} waits");
    println!("{summary}");
    assert!(
        given.is_some() || finished > 4 && failed > 2 && waited > 50,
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

/// Waits of every kind that end at the last instant. If the clock moves with
/// each reading, it is past that instant by then, and the wait fails.
const LAST: &str = r#"
main(n) : Int → Int ← task.scope(run(n))
long(unit) : Unit → Int ← nap(9223372036854775807, "slept", ())
child(n, unit) ← if n = 3 then 1 else if n = 4 then 1 else long(())
run(n, unit) ←
  ends ← task.channel(1, 0)
  a ← task.spawn(child(n), ["time.timer", "io.stdout"])
  _ ← if n > 4 then discard(task.send(ends.sender, 1)) else ()
  if n = 0 then got(task.join(a))
  else if n = 1 then got(task.receive(ends.receiver))
  else if n = 2 then 2
  else if n = 3 then task.both(long, unit ↦ 1, ["time.timer", "io.stdout"]).0
  else if n = 4 then nap(9223372036854775807, "owner", ())
  else rest(ends.sender)
rest(to) ←
  _ ← discard(task.send(to, 2))
  5
"#;

#[test]
fn tasks_and_owners_sleep_as_in_run() {
    let packaged = Packaged::new();
    let all = r#"["io.stdout", "time.timer", "time.monotonic", "time.wall"]"#;
    packaged::each(CASES, |&(name, body, log, stdout)| {
        let body = format!("{HEAD}\n{body}\nmain() : () → Int ← task.scope(run)\n");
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

    let last = Shipped::new(&packaged, "last", &format!("{HEAD}{LAST}"));
    for n in 0..6 {
        let input = n.to_string();
        let json = [&GRANTS[..], &["--json"]].concat();
        let still = last.compare(STILL, &input, &json);
        // Nothing is ever sent or received.
        assert_eq!(still.ok, n != 1 && n != 5, "{n}: {}", still.stderr);
        // Only the sleep itself names what fails at the end of the range.
        let end = if n == 4 { "sleep".into() } else { Value::Null };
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
