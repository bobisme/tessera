//! `tessera run` and a stock Rust build must cancel tasks at the same points.
//! Both engines run here on a clock that moves only when a program waits or
//! does marked work, so every deadline, tie and timer order is exact.
//! `shipped` does the same with packaged builds, as far as they go.
#![cfg(all(target_os = "linux", target_env = "gnu", target_arch = "x86_64"))]

#[path = "support/engines.rs"]
mod engines;
#[cfg(feature = "native-cranelift")]
#[path = "support/shipped.rs"]
mod shipped;

use engines::{Engines, Outcome, STOPPED, grants};
use std::{fmt::Write as _, fs};
use tessera::{
    modules::{EffectBindings, OrderedPlan, Project, Timestamp, VirtualClock, VirtualProvider},
    simulation::{self, Budgets, Config, ProviderVersion, Stop, World},
};

const CASES: usize = 16;
/// Programs with brackets are larger.
const BRACKET_CASES: usize = 6;
/// The programs of the serve test that only take items.
const ITEM_CASES: usize = 4;
const DEFAULT_SEED: u64 = 0x9e37_79b9_7f4a_7c15;
/// A seed whose program is small but has every kind of outcome.
const BRACKET_SEED: u64 = 11;
const SERVE_SEED: u64 = 11;
/// Programs with serve loops end only because of SIGTERM. It comes by then.
const LAST_STOP: i64 = 30;

#[derive(Clone, Copy, PartialEq)]
enum Features {
    UntimedTasks,
    Tasks,
    Brackets,
    BracketsAndLoops,
}

const PRELUDE: &str = r#"use std.task as task
use std.time as clock
use std.io (printOrFail as print)

boom(n) : Int → Int ← quotient(1, n)

rest(n) ← clock.sleep(clock.nanoseconds(n))

soon(n) ← clock.after(clock.monotonicNow(), clock.nanoseconds(n))

maybe(n) ← if n > 3 then rest(n) else task.yield()

step(n) : Int → Int ←
  _ ← rest(n)
  _ ← print("step")
  n

got(value) : Option Int → Int ←
  match value
    Some(n) → n
    None → 1000

added(value) : (Int, Int) → Int ← value.0 + value.1

pairOr(value) : Option (Int, Int) → Int ←
  match value
    Some(both) → both.0 + both.1
    None → 2000

total(items) : Seq Int → Int ← fold((a, b) ↦ a + b, 0, items)

totalOr(value) : Option (Seq Int) → Int ←
  match value
    Some(items) → total(items)
    None → 3000

timed(r) : ⟨value: Option Int ∥ timedOut: Bool ∥ tied: Bool⟩ → Int ←
  got(r.value) + (if r.timedOut then 10000 else 0) + (if r.tied then 20000 else 0)

sent(value) : Result Unit Int → Int ←
  match value
    Ok(unit) → 0
    Err(n) → n
"#;

/// Helpers for programs with brackets.
const ENDED: &str = r#"
use std.task (Failed, Cancelled)

ended(label, outcome) ←
  match outcome
    Ok(value) → f"{label} ok {value}"
    Err(Failed) → f"{label} failed"
    Err(Cancelled) → f"{label} cancelled"
"#;

/// Helpers for programs with serve loops.
const SERVED: &str = r#"
use std.task (Interrupted, Terminated, Disconnected, Requested)

# A wait of a next function. It prints how late it ended.
await(n) : Int → Unit ←
  start ← clock.monotonicNow()
  _ ← rest(n)
  late ← clock.asNanoseconds(clock.since(clock.monotonicNow(), start)) - n
  print(f"awaited {late}")

# A yield is a wait as well.
awaitTurn(unit) : Unit → Unit ←
  _ ← task.yield()
  print("awaited 0")

served(label, reason) ←
  _ ← match reason
    Terminated → print(f"{label} terminated")
    Requested → print(f"{label} requested")
    Interrupted → print(f"{label} interrupted")
    Disconnected → print(f"{label} disconnected")
  2

# After this, a next function has its item. A stop never looks like one.
taken(value) : Option Int → Int ←
  _ ← match value
    Some(n) → print("taken")
    None → print("nothing")
  1

# That the time is up is an item as well.
takenBy(r) : ⟨value: Option Int ∥ timedOut: Bool ∥ tied: Bool⟩ → Int ←
  taken(if r.timedOut then Some(0) else r.value)

took(delay, unit) : Int × Unit → Int ←
  _ ← await(delay)
  taken(Some(delay))

worked(item) : Int → Unit ←
  _ ← print("worked")
  rest(2)

# Once this has sent everything or was cancelled, the channel ends.
closing(producer, sender, unit) ← task.bracket((), u ↦ producer(sender, ()), closes(sender))
closes(sender, unit, outcome) ← task.closeSend(sender)

# A task outside the loop, which others can run on top of.
turns(unit) : Unit → Int ← iterate(turn, 12, 0)
turn(n) : Int → Int ←
  _ ← clock.wallNow()
  _ ← task.yield()
  n + 1
"#;

const RIGHTS: &str = r#"["io.stdout", "time.timer", "time.monotonic", "time.wall"]"#;

/// Writes one function per task, scope or producer.
struct Generator {
    state: u64,
    source: String,
    functions: usize,
    brackets: bool,
    /// Whether to use the operations with a deadline. Without them the program
    /// has the same shape, and waits as long as it takes.
    timed: bool,
    serves: bool,
    /// Whether a stop cancels what is generated now, because it is part of the
    /// next function of a serve loop.
    in_next: bool,
}

impl Generator {
    fn below(&mut self, limit: usize) -> usize {
        self.state ^= self.state << 13;
        self.state ^= self.state >> 7;
        self.state ^= self.state << 17;
        (self.state % limit as u64) as usize
    }

    /// Emit `name(parameters)` whose result is the sum of its values.
    fn function(&mut self, parameters: &str, types: &str, body: &str, values: usize) -> String {
        let name = format!("f{}", self.functions);
        self.functions += 1;
        write!(
            self.source,
            "\n{name}({parameters}) : {types} → Int ←\n{body}  1"
        )
        .unwrap();
        for value in 0..values {
            write!(self.source, " + v{value}").unwrap();
        }
        self.source.push('\n');
        name
    }

    /// A statement that any task can run, or `None` for a plain effect that
    /// was written to `body`.
    fn common(&mut self, depth: usize, body: &mut String) -> Option<String> {
        let label = format!("f{}.{}", self.functions, body.lines().count());
        let kinds = match depth {
            0 => 13,
            _ if self.serves => 28,
            _ if self.brackets => 23,
            _ => 18,
        };
        Some(match self.below(kinds) {
            // Work without a wait. The clock moves 3 ns; see `WORK`.
            10 => {
                for _ in 0..1 + self.below(3) {
                    writeln!(body, "  _ ← clock.wallNow()").unwrap();
                }
                return None;
            }
            11 => {
                let delay = self.below(7);
                if self.below(2) == 0 {
                    writeln!(body, "  _ ← clock.sleepUntil(soon({delay}))").unwrap();
                } else {
                    writeln!(body, "  _ ← maybe({delay})").unwrap();
                }
                return None;
            }
            12 => format!("total(map(step, [{}, {}]))", self.below(4), self.below(4)),
            0..=3 => {
                writeln!(body, "  _ ← print(\"{label}\")").unwrap();
                return None;
            }
            4..=7 => {
                let delay = self.below(7);
                self.rest(delay, body);
                return None;
            }
            8 => {
                let turn = if self.in_next {
                    "awaitTurn(())"
                } else {
                    "task.yield()"
                };
                writeln!(body, "  _ ← {turn}").unwrap();
                return None;
            }
            9 => format!("boom({})", self.below(6)),
            13 | 14 => format!("task.scope({})", self.scope(depth - 1)),
            15 => {
                let (left, right) = (self.task(depth - 1), self.task(depth - 1));
                format!("added(task.both({left}, {right}, {RIGHTS}))")
            }
            16 => {
                let (left, right) = (self.task(depth - 1), self.task(depth - 1));
                let limit = self.below(9);
                if self.timed {
                    format!("pairOr(task.bothUntil({left}, {right}, {RIGHTS}, soon({limit})))")
                } else {
                    format!("added(task.both({left}, {right}, {RIGHTS}))")
                }
            }
            23.. => {
                let next = self.next(depth - 1);
                let work = self.work(depth - 1);
                let shutdown = format!("served(\"{label}\")");
                format!("task.serve({next}, {work}, {shutdown})")
            }
            18.. => {
                let (body, release) = (self.task(depth - 1), self.release(depth - 1));
                format!("task.bracket((), {body}, {release})")
            }
            _ => {
                let item = self.task(depth - 1);
                let (width, limit) = (1 + self.below(3), self.below(9));
                let call = format!("{width}, n ↦ n + {item}(()), [1, 2, 3], {RIGHTS}");
                if self.below(2) == 0 || !self.timed {
                    format!("total(task.mapConcurrent({call}))")
                } else {
                    format!("totalOr(task.mapConcurrentUntil({call}, soon({limit})))")
                }
            }
        })
    }

    fn rest(&self, delay: usize, body: &mut String) {
        let rest = if self.in_next { "await" } else { "rest" };
        writeln!(body, "  _ ← {rest}({delay})").unwrap();
    }

    fn task(&mut self, depth: usize) -> String {
        self.task_with(String::new(), depth)
    }

    /// The next function of a serve loop. It waits or works first, because the
    /// clock would not move otherwise.
    fn next(&mut self, depth: usize) -> String {
        let outer = std::mem::replace(&mut self.in_next, true);
        let mut body = String::new();
        match self.below(4) {
            0 => body += "  _ ← clock.wallNow()\n",
            delay => self.rest(delay * 2 - 1, &mut body),
        }
        let name = self.task_with(body, depth);
        self.in_next = outer;
        name
    }

    /// A next function that starts a task in the scope around the loop.
    fn spawning_next(&mut self, depth: usize) -> String {
        let delay = 1 + self.below(6);
        let joins = self.below(2) == 0;
        let outer = self.in_next;
        // If it does not join the child, a stop may find it on its own.
        self.in_next |= joins;
        let child = self.task(depth);
        self.in_next = true;
        let mut body = format!("  child ← task.spawn({child}, {RIGHTS})\n");
        self.rest(delay, &mut body);
        if joins {
            body += "  v0 ← got(task.join(child))\n";
        }
        self.in_next = outer;
        self.function("unit", "Unit", &body, joins.into())
    }

    /// A loop that takes items beside other tasks. After it has one, only the
    /// ends of tasks and releases are left to wait for.
    fn item_loop(&mut self, depth: usize) -> String {
        // The helpers end with the item, or they can go on.
        let scoped = self.below(3) > 0;
        self.in_next = scoped;
        let mut helpers = String::new();
        for _ in 0..1 + self.below(2) {
            let helper = self.task(depth);
            writeln!(helpers, "  _ ← task.spawn({helper}, {RIGHTS})").unwrap();
        }
        self.in_next = true;
        let delay = 1 + self.below(8);
        let item = match self.below(5) {
            0 | 1 => {
                let release = self.release(depth);
                format!("  v0 ← task.bracket((), took({delay}), {release})\n")
            }
            2 => {
                let mut producer = self.producer();
                if self.below(2) == 0 {
                    producer = format!("closing({producer}, link.sender)");
                } else {
                    producer += "(link.sender)";
                }
                format!(
                    "  link ← task.channel(1, 0)\n  \
                     _ ← task.spawn({producer}, {RIGHTS})\n  \
                     v0 ← taken(task.receive(link.receiver))\n"
                )
            }
            join => {
                let child = self.task(depth);
                let wait = match join {
                    3 => "taken(task.join(child))".to_owned(),
                    _ => format!("takenBy(task.joinUntil(child, soon({delay})))"),
                };
                format!("  child ← task.spawn({child}, {RIGHTS})\n  v0 ← {wait}\n")
            }
        };
        let mut next = self.function("unit", "Unit", &(helpers + &item), 1);
        if scoped {
            next = format!("u ↦ task.scope({next})");
        }
        self.in_next = false;
        let mut body = String::new();
        if self.below(2) == 0 {
            writeln!(body, "  _ ← task.spawn(turns, {RIGHTS})").unwrap();
        }
        writeln!(body, "  v0 ← task.serve({next}, worked, served(\"items\"))").unwrap();
        self.function("unit", "Unit", &body, 1)
    }

    /// A task that begins with `body`.
    fn task_with(&mut self, mut body: String, depth: usize) -> String {
        let mut values = 0;
        for _ in 0..1 + self.below(4) {
            if let Some(value) = self.common(depth, &mut body) {
                writeln!(body, "  v{values} ← {value}").unwrap();
                values += 1;
            }
        }
        self.function("unit", "Unit", &body, values)
    }

    /// What a serve loop does with an item. Sometimes that ends all loops.
    fn work(&mut self, depth: usize) -> String {
        let label = format!("w{}", self.functions);
        let mut body = format!("  _ ← print(f\"{label} begins {{item}}\")\n");
        for value in 0..self.below(3) {
            if let Some(call) = self.common(depth, &mut body) {
                writeln!(body, "  v{value} ← {call}").unwrap();
            }
        }
        if self.below(12) == 0 {
            body += "  _ ← print(\"asked\")\n  _ ← task.requestStop()\n";
        }
        let name = format!("f{}", self.functions);
        self.functions += 1;
        write!(
            self.source,
            "\n{name}(item) ←\n{body}  print(\"{label} ends\")\n"
        )
        .unwrap();
        name
    }

    /// A release function. It can do whatever a task can.
    fn release(&mut self, depth: usize) -> String {
        self.release_of("unit", "", depth)
    }

    /// `first` is what it does with its resource.
    fn release_of(&mut self, resource: &str, first: &str, depth: usize) -> String {
        let label = format!("r{}", self.functions);
        let in_next = std::mem::take(&mut self.in_next);
        let mut body = format!("  _ ← print(ended(\"{label}\", outcome))\n{first}");
        for value in 0..self.below(4) {
            if let Some(call) = self.common(depth, &mut body) {
                writeln!(body, "  v{value} ← {call}").unwrap();
            }
        }
        let name = format!("f{}", self.functions);
        self.functions += 1;
        write!(
            self.source,
            "\n{name}({resource}, outcome) ←\n{body}  print(\"{label} released\")\n"
        )
        .unwrap();
        self.in_next = in_next;
        name
    }

    fn producer(&mut self) -> String {
        let (before, after) = (self.below(6), self.below(4));
        let body = format!(
            "  _ ← rest({before})\n  v0 ← sent(task.send(sender, {before}))\n  _ ← print(\"sent {before}\")\n  \
             _ ← rest({after})\n  v1 ← sent(task.send(sender, 7))\n  _ ← print(\"sent again\")\n"
        );
        let name = format!("f{}", self.functions);
        self.functions += 1;
        write!(self.source, "\n{name}(sender, unit) ←\n{body}  v0 + v1\n").unwrap();
        name
    }

    fn scope(&mut self, depth: usize) -> String {
        let (mut body, mut values) = (String::new(), 0);
        let (mut open, mut children) = (Vec::new(), 0);
        let channel = self.below(3) == 0;
        if channel {
            let capacity = 1 + self.below(2);
            writeln!(body, "  fifo ← task.channel({capacity}, 0)").unwrap();
            let producer = self.producer();
            writeln!(body, "  _ ← task.spawn({producer}(fifo.sender), {RIGHTS})").unwrap();
        }
        for _ in 0..3 + self.below(4) {
            let picks = match (self.serves, self.brackets) {
                (true, _) => 14,
                (_, true) => 12,
                _ => 10,
            };
            let pick = self.below(picks);
            let value = match pick {
                12.. => {
                    let (next, work) = (self.spawning_next(depth), self.work(depth));
                    format!(
                        "task.serve({next}, {work}, served(\"s{}\"))",
                        self.functions
                    )
                }
                0..=3 => {
                    let child = self.task(depth);
                    writeln!(body, "  c{children} ← task.spawn({child}, {RIGHTS})").unwrap();
                    open.push(children);
                    children += 1;
                    continue;
                }
                4..=6 if !open.is_empty() => {
                    let index = self.below(open.len());
                    let child = open[index];
                    match pick {
                        4 => {
                            writeln!(body, "  _ ← task.cancel(c{child})").unwrap();
                            continue;
                        }
                        5 => {
                            open.remove(index);
                            format!("got(task.join(c{child}))")
                        }
                        _ => {
                            open.remove(index);
                            let limit = self.below(9);
                            if self.timed {
                                format!("timed(task.joinUntil(c{child}, soon({limit})))")
                            } else {
                                format!("got(task.join(c{child}))")
                            }
                        }
                    }
                }
                // The release joins a child that is older than it.
                10.. if !open.is_empty() => {
                    let child = open.remove(self.below(open.len()));
                    let limit = self.below(24);
                    let join = if limit < 9 {
                        format!("timed(task.joinUntil(older, soon({limit})))")
                    } else {
                        "got(task.join(older))".into()
                    };
                    let join = format!("  joined ← {join}\n  _ ← print(f\"joined {{joined}}\")\n");
                    let work = self.task(depth);
                    let release = self.release_of("older", &join, depth);
                    let hold = format!("f{}", self.functions);
                    self.functions += 1;
                    write!(self.source, "\n{hold}(older) ← {work}(())\n").unwrap();
                    format!("task.bracket(c{child}, {hold}, {release})")
                }
                7 if channel => {
                    let limit = self.below(9);
                    if self.timed {
                        format!("timed(task.receiveUntil(fifo.receiver, soon({limit})))")
                    } else {
                        "got(task.receive(fifo.receiver))".into()
                    }
                }
                _ => match self.common(depth, &mut body) {
                    Some(value) => value,
                    None => continue,
                },
            };
            writeln!(body, "  v{values} ← {value}").unwrap();
            values += 1;
        }
        // Otherwise a blocked sender can leave the scope without progress.
        match self.below(4) {
            0 | 1 if channel => {
                writeln!(body, "  _ ← task.closeReceive(fifo.receiver)").unwrap();
            }
            2 if channel && self.timed => {
                let limit = self.below(9);
                let drain = format!("task.drainUntil(fifo.receiver, soon({limit}))");
                writeln!(body, "  v{values} ← total({drain}.value)").unwrap();
                values += 1;
            }
            _ => {}
        }
        self.function("unit", "Unit", &body, values)
    }

    fn select(&mut self, names: &[String], first: usize) -> String {
        if let [name] = names {
            return format!("task.scope({name})");
        }
        let (left, right) = names.split_at(names.len() / 2);
        let middle = first + left.len();
        let (left, right) = (self.select(left, first), self.select(right, middle));
        format!("(if case < {middle} then {left} else {right})")
    }
}

fn program(seed: u64, features: Features) -> String {
    program_of(seed, features, 0..usize::MAX)
}

/// The same with only some of the cases, which keep their numbers.
fn program_of(seed: u64, features: Features, only: std::ops::Range<usize>) -> String {
    let serves = features == Features::BracketsAndLoops;
    let brackets = serves || features == Features::Brackets;
    let mut generator = Generator {
        state: seed,
        source: PRELUDE.to_owned()
            + if brackets { ENDED } else { "" }
            + if serves { SERVED } else { "" },
        functions: 0,
        brackets,
        timed: features != Features::UntimedTasks,
        serves,
        in_next: false,
    };
    let cases = if brackets { BRACKET_CASES } else { CASES };
    let mut names = (0..cases)
        .map(|case| generator.scope(1 + case % 3))
        .collect::<Vec<_>>();
    if serves {
        names.extend((0..ITEM_CASES).map(|case| generator.item_loop(case % 3)));
    }
    let only = only.start..only.end.min(names.len());
    let select = generator.select(&names[only.clone()], only.start);
    write!(
        generator.source,
        "\nmain(case) : Int → (Int, Int) ←\n  start ← clock.monotonicNow()\n  value ← {select}\n  \
         (value, clock.asNanoseconds(clock.since(clock.monotonicNow(), start)))\n"
    )
    .unwrap();
    generator.source
}

/// The first number of `⟨result: (sum, elapsed)⟩`. A child without a value
/// adds at least 1000, and nothing else comes close.
fn sum(value: &str) -> i64 {
    let digits = value.trim_start_matches(|c: char| !c.is_ascii_digit());
    digits.split(',').next().unwrap().parse().unwrap()
}

#[test]
fn random_programs_cancel_at_the_same_points() {
    compare_random_programs(false);
}

#[test]
fn random_programs_serve_until_they_are_stopped() {
    let given = std::env::var("TESSERA_CANCEL_SEED").ok();
    let seed = given
        .as_ref()
        .map_or(SERVE_SEED, |seed| seed.parse().unwrap());
    let engines = Engines::build(&program(seed, Features::BracketsAndLoops));
    let plan = engines.plan();
    let (mut stopped, mut ended, mut failed, mut items) = (0, 0, 0, 0);
    for case in BRACKET_CASES..BRACKET_CASES + ITEM_CASES {
        for stop in 0..=LAST_STOP {
            let run = compare_stopped(&engines, &plan, seed, case, &[stop]);
            if run.result.is_ok() {
                let [taken, worked] =
                    ["taken\n", "worked\n"].map(|line| run.stdout.matches(line).count());
                assert!(
                    taken == worked && !run.stdout.contains("nothing\n"),
                    "seed {seed}, case {case}, stop at {stop}: an item was lost\n{}",
                    run.stdout
                );
                items += taken;
            }
        }
    }
    for case in 0..BRACKET_CASES {
        for stop in 0..=LAST_STOP {
            // The second signal cancels, and the third ends the process.
            let (later, last) = (stop + 1 + stop % 5, stop + 8 + stop % 7);
            for signals in [&[stop][..], &[stop, later], &[stop, later, last]] {
                let outcome = compare_stopped(&engines, &plan, seed, case, signals);
                match outcome.result {
                    Ok(_) => ended += 1,
                    Err(failure) if failure == STOPPED => stopped += 1,
                    Err(_) => failed += 1,
                }
            }
        }
    }
    let summary = format!("{ended} ended, {stopped} stopped, {failed} failed, {items} items");
    println!("{summary}");
    let every_kind = ended > 20 && stopped > 20 && failed > 0 && items > 20;
    assert!(given.is_some() || every_kind, "{summary}");
}

/// Send SIGTERM at these times, and expect the same from both engines.
fn compare_stopped(
    engines: &Engines,
    plan: &OrderedPlan<'_>,
    seed: u64,
    case: usize,
    signals: &[i64],
) -> Outcome {
    let input = case.to_string();
    let run = Engines::run_until(plan, &input, signals);
    let stock = engines.stock_until(&input, signals);
    assert!(
        (&run.stdout, &run.result) == (&stock.stdout, &stock.result),
        "seed {seed}, case {case}, stops {signals:?}\n--- run\n{}{:?}\n--- stock\n{}{:?}",
        run.stdout,
        run.result,
        stock.stdout,
        stock.result
    );
    check_waits(&run, signals[0], &format!("seed {seed}, case {case}"));
    run
}

/// No wait of a next function completes if it was to end after the stop. Both
/// engines could agree on something else. At the same moment, it can.
fn check_waits(run: &Outcome, signal: i64, program: &str) {
    let lines = || run.stdout.lines().zip(&run.printed);
    // The loops of a program that asks first can end before the signal.
    let asked = lines().find(|(line, _)| *line == "asked");
    let stop = asked.map_or(signal, |(_, &at)| signal.min(at));
    for (line, at) in lines() {
        if let Some(late) = line.strip_prefix("awaited ") {
            let due = at - late.parse::<i64>().unwrap();
            assert!(
                due <= stop,
                "{program}, stop at {signal}: a wait until {due} was completed\n{}",
                run.stdout
            );
        }
    }
}

#[test]
fn random_programs_release_in_the_same_order() {
    compare_random_programs(true);
}

fn compare_random_programs(brackets: bool) {
    // Set TESSERA_CANCEL_SEED to search other programs.
    let given = std::env::var("TESSERA_CANCEL_SEED").ok();
    let seed = given
        .as_ref()
        .map_or(if brackets { BRACKET_SEED } else { DEFAULT_SEED }, |seed| {
            seed.parse().unwrap()
        });
    let features = if brackets {
        Features::Brackets
    } else {
        Features::Tasks
    };
    let engines = Engines::build(&program(seed, features));
    let plan = engines.plan();
    let (mut finished, mut failed, mut cancelled) = (0, 0, 0);
    let mut endings = [" ok ", " failed\n", " cancelled\n"].map(|ending| (ending, 0));
    let mut different = String::new();
    for case in 0..if brackets { BRACKET_CASES } else { CASES } {
        let run = Engines::run(&plan, &case.to_string());
        let stock = engines.stock(&case.to_string());
        for (ending, count) in &mut endings {
            *count += run.stdout.matches(*ending).count();
        }
        match &run.result {
            Ok(value) => {
                finished += 1;
                cancelled += usize::from(sum(value) >= 1000);
            }
            Err(_) => failed += 1,
        }
        if (&run.stdout, &run.result) != (&stock.stdout, &stock.result) {
            write!(different, "case {case}").unwrap();
            for (engine, outcome) in [("run", run), ("stock", stock)] {
                write!(
                    different,
                    "\n--- {engine}\n{}{:?}\n",
                    outcome.stdout, outcome.result
                )
                .unwrap();
            }
        }
    }
    assert!(different.is_empty(), "seed {seed}\n{different}");
    if brackets {
        stop_random_program(&engines, &plan, seed, given.is_some());
    }
    let summary =
        format!("{finished} finished, {failed} failed, {cancelled} lost a child, {endings:?}");
    println!("{summary}");
    // The generator must keep producing every kind of outcome.
    assert!(
        given.is_some()
            || if brackets {
                failed > 0 && cancelled > 0 && endings.iter().all(|(_, count)| *count > 1)
            } else {
                finished > 5 && failed > 1 && cancelled > 2
            },
        "{summary}"
    );
}

/// Whenever SIGTERM arrives, both engines release the same things.
fn stop_random_program(engines: &Engines, plan: &OrderedPlan<'_>, seed: u64, search: bool) {
    let (mut stopped, mut releases) = (0, 0);
    for case in 0..BRACKET_CASES {
        let mut stop = 0;
        loop {
            let run = compare_stopped(engines, plan, seed, case, &[stop]);
            if run.result.as_ref().is_err_and(|failure| failure == STOPPED) {
                stopped += 1;
                releases += run.stdout.matches(" cancelled\n").count();
            } else if run.result.is_ok() || stop > 200 {
                break; // It ended before that time.
            }
            stop += 1;
        }
    }
    println!("stopped {stopped} times, {releases} releases");
    assert!(search || (stopped > 100 && releases > 100));
}

/// Each case has a child that prints around a wait, and a reason to stop it.
const NAMED: &str = r#"use std.task as task
use std.time as clock
use std.io (printOrFail as print)

after(n) ← clock.after(clock.monotonicNow(), clock.nanoseconds(n))

got(value) : Option Int → Int ←
  match value
    Some(n) → n
    None → 0

ship(unit) : Unit → Int ←
  _ ← print("reserve")
  _ ← clock.sleep(clock.nanoseconds(30))
  _ ← print("confirm")
  1

spawned(unit) : Unit → Int ←
  child ← task.spawn(ship, RIGHTS)
  got(task.join(child))

nested(unit) : Unit → Int ← task.scope(spawned)

deep(unit) : Unit → Int ←
  value ← got(task.join(task.spawn(nested, RIGHTS)))
  _ ← print("joined")
  value

deeper(unit) : Unit → Int ← task.scope(deep)

group(unit) : Unit → Int ← task.both(ship, unit ↦ 7, RIGHTS).0

queued(unit) : Unit → Int ←
  _ ← print("next")
  1

crowded(unit) : Unit → Int ←
  _ ← task.spawn(nested, RIGHTS)
  _ ← task.spawn(queued, RIGHTS)
  1

busy(unit) : Unit → Int ← task.scope(crowded)

failing(unit) : Unit → Int ← task.both(broken, unit ↦ 7, RIGHTS).0

doomed(unit) : Unit → Int ←
  _ ← task.spawn(failing, RIGHTS)
  _ ← task.spawn(nested, RIGHTS)
  1

doomedScope(unit) : Unit → Int ← task.scope(doomed)

joined(body, limit, unit) ←
  child ← task.spawn(body, RIGHTS)
  result ← task.joinUntil(child, after(limit))
  _ ← print(if result.timedOut then "late" else if result.tied then "tied" else "on time")
  got(result.value)

paired(body, limit) ←
  match task.bothUntil(body, unit ↦ 7, RIGHTS, after(limit))
    Some(pair) → pair.0
    None → 0

later(unit) : Unit → Int ←
  _ ← clock.sleep(clock.nanoseconds(8))
  _ ← print("too late")
  1

mixed(unit) : Unit → Int ← task.both(nested, later, RIGHTS).0

lingering(unit) ←
  value ← joined(mixed, 5, unit)
  _ ← clock.sleep(clock.nanoseconds(50))
  value

steps(unit) : Unit → Int ←
  _ ← print("reserve")
  _ ← print("confirm")
  1

broken(unit) : Unit → Int ← quotient(1, length(""))

main(case) : Int → Int ←
  if case = 0 then task.scope(joined(ship, 5))
  else if case = 1 then task.scope(joined(nested, 5))
  else if case = 2 then task.scope(joined(deeper, 5))
  else if case = 3 then task.scope(joined(group, 5))
  else if case = 4 then task.scope(joined(nested, 30))
  else if case = 5 then paired(ship, 5)
  else if case = 6 then paired(nested, 5)
  else if case = 7 then paired(deeper, 5)
  else if case = 8 then paired(group, 5)
  else if case = 9 then pairSum(task.both(steps, broken, RIGHTS))
  else if case = 10 then pairSum(task.both(ship, broken, RIGHTS))
  else if case = 11 then paired(busy, 5)
  else if case = 12 then paired(doomedScope, 5)
  else task.scope(lingering)

pairSum(pair) : (Int, Int) → Int ← pair.0 + pair.1
"#;

#[test]
fn a_cancelled_task_stops_at_its_wait_in_every_engine() {
    let source = NAMED.replace("RIGHTS", RIGHTS);
    let engines = Engines::build(&source);
    // The outputs a simulation can have. `run` and stock have the first one.
    let stopped: &[&str] = &["reserve\n"];
    let late: &[&str] = &["reserve\nlate\n"];
    let cases: [(&[&str], Result<&str, &str>); 14] = [
        // A timed join.
        (late, Ok("⟨result: 0⟩")),
        (late, Ok("⟨result: 0⟩")),
        (late, Ok("⟨result: 0⟩")),
        (late, Ok("⟨result: 0⟩")),
        // The nested sleep ends exactly at the deadline, so its task goes on.
        (&["reserve\nconfirm\ntied\n"], Ok("⟨result: 1⟩")),
        // A timed group.
        (stopped, Ok("⟨result: 0⟩")),
        (stopped, Ok("⟨result: 0⟩")),
        (stopped, Ok("⟨result: 0⟩")),
        (stopped, Ok("⟨result: 0⟩")),
        // A sibling fails. A task without a wait has finished by then.
        (
            &["reserve\nconfirm\n", ""],
            Err("division by zero [task root/1]"),
        ),
        (&["reserve\n", ""], Err("division by zero [task root/1]")),
        // The scope of a cancelled task starts no more of its children.
        (&["reserve\n", "next\nreserve\n"], Ok("⟨result: 0⟩")),
        // A child fails, and the deadline cancels its owner before it notices.
        (
            &["reserve\n", ""],
            Err("division by zero [task root/0/0/0] [task root/0]"),
        ),
        // The deadline cancels a group whose child waits for its own child.
        // The other child must not go on while the owner of the join waits.
        (late, Ok("⟨result: 0⟩")),
    ];
    let live = engines.plan();
    let plan = simulation::compile(&engines.linked).unwrap();
    let grants = grants();
    for (case, (stdouts, result)) in cases.iter().enumerate() {
        for (engine, outcome) in [
            ("run", Engines::run(&live, &case.to_string())),
            ("stock", engines.stock(&case.to_string())),
        ] {
            assert_eq!(outcome.stdout, stdouts[0], "case {case}, {engine}");
            let actual = match &outcome.result {
                Ok(value) => Ok(value.as_str()),
                Err(failure) => Err(failure.as_str()),
            };
            assert_eq!(actual, *result, "case {case}, {engine}");
        }
        for seed in 0..8 {
            let mut config = Config::new(
                seed,
                Budgets {
                    fuel: 10_000,
                    events: 100,
                    horizon: 100,
                },
            );
            config.providers.insert(ProviderVersion::StdoutV1);
            config.providers.insert(ProviderVersion::VirtualMonotonicV1);
            let mut world = World::new(config);
            let outcome = world.run(&plan, &case.to_string(), false, &grants, &grants, &grants);
            match (&outcome, result) {
                (Ok((value, _)), Ok(expected)) => assert_eq!(value, expected),
                // Another order can reach the deadline before a child fails.
                (Ok((value, _)), Err(_)) => assert_eq!(value, "⟨result: 0⟩"),
                (Err(Stop::Failed(failure)), Err(_)) => {
                    assert!(failure.message.contains("division by zero"), "{failure}");
                }
                _ => panic!("case {case}, seed {seed}: {outcome:?}"),
            }
            assert!(
                stdouts.contains(&world.stdout()),
                "case {case}, seed {seed}: {}",
                world.stdout()
            );
        }
    }
}

/// Each case has a child that works past the end of another task's sleep.
const WORKING: &str = r#"use std.task as task
use std.time as clock
use std.io (printOrFail as print)

got(value) : Option Int → Int ←
  match value
    Some(n) → n
    None → 0

work(unit) : Unit → Int ←
  _ ← clock.wallNow()
  _ ← clock.wallNow()
  _ ← clock.wallNow()
  _ ← print("worked")
  1

napping(delay, unit) : Int × Unit → Int ←
  _ ← clock.sleep(clock.nanoseconds(delay))
  _ ← print("awake")
  1

owner(delay, unit) ←
  _ ← task.spawn(work, RIGHTS)
  napping(delay, ())

owning(delay, unit) : Int × Unit → Int ← task.scope(owner(delay))

cancelling(unit) ←
  _ ← task.spawn(work, RIGHTS)
  other ← task.spawn(napping(0), RIGHTS)
  _ ← clock.sleep(clock.nanoseconds(1))
  _ ← task.cancel(other)
  got(task.join(other))

joined(body, unit) ←
  child ← task.spawn(body, RIGHTS)
  _ ← task.spawn(work, RIGHTS)
  result ← task.joinUntil(child, clock.after(clock.monotonicNow(), clock.nanoseconds(5)))
  _ ← print(if result.timedOut then "late" else "on time")
  got(result.value)

main(case) : Int → Int ←
  if case = 0 then task.scope(cancelling)
  else if case = 1 then task.scope(joined(owning(5)))
  else if case = 2 then task.scope(joined(owning(6)))
  else if case = 3 then task.scope(joined(napping(5)))
  else task.scope(joined(napping(6)))
"#;

#[test]
fn work_past_a_deadline_cancels_the_same_waits() {
    let engines = Engines::build(&WORKING.replace("RIGHTS", RIGHTS));
    let plan = engines.plan();
    let cases = [
        // The sleep is over when the child stops working, so no other child
        // starts before the owner cancels it.
        "worked\n",
        // The joined task's own child works past the deadline. Its sleep was
        // over by then in the first case, so it goes on to its next wait.
        "worked\nawake\nlate\nworked\n",
        "worked\nlate\nworked\n",
        // A sibling works past the deadline while the joined task waits.
        "worked\nlate\n",
        "worked\nlate\n",
    ];
    for (case, stdout) in cases.iter().enumerate() {
        for (engine, outcome) in [
            ("run", Engines::run(&plan, &case.to_string())),
            ("stock", engines.stock(&case.to_string())),
        ] {
            assert_eq!(outcome.stdout, *stdout, "case {case}, {engine}");
            assert_eq!(
                outcome.result.as_deref(),
                Ok("⟨result: 0⟩"),
                "case {case}, {engine}"
            );
        }
    }
}

/// A task that yields inside a file callback runs its siblings on top of
/// itself. Its deadline must not cancel them. Stock builds have no file
/// callbacks.
#[test]
fn a_deadline_leaves_a_sibling_on_top_of_its_target_alone() {
    let source = r#"use std.task as task
use std.time as clock
use std.fs as fs
use std.io (printOrFail as print)

reading(file) ←
  _ ← task.yield()
  bytes ← fs.readUpTo(1, file)?
  Ok(length(bytes))

target(unit) : Unit → Int ←
  _ ← discard(fs.withFile("data.txt", ReadOnly, reading))
  1

sleeper(unit) : Unit → Int ←
  _ ← clock.sleep(clock.nanoseconds(40))
  _ ← print("slept")
  5

inner(unit) : Unit → Int ←
  match task.join(task.spawn(sleeper, ["io.stdout", "time.timer"]))
    Some(n) → n
    None → 0

bystander(unit) : Unit → Int ← task.scope(inner)

run(unit) ←
  start ← clock.monotonicNow()
  child ← task.spawn(target, ["io.stdout", "time.timer", "fs.readFile"])
  other ← task.spawn(bystander, ["io.stdout", "time.timer"])
  _ ← task.joinUntil(child, clock.after(start, clock.nanoseconds(10)))
  task.join(other)

main() : () → Option Int ← task.scope(run)
"#;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("main.tes");
    fs::write(&path, source).unwrap();
    let linked = Project::load(&path).unwrap().link().unwrap();
    let grants = grants().read("data.txt");

    let plan = linked.scalar_plan().unwrap();
    let mut provider = VirtualProvider::default()
        .with_file("data.txt", "hello")
        .with_clock(VirtualClock::new(Timestamp::from_unix_nanos(0)));
    let mut bindings = EffectBindings::new(&mut provider, &grants, &grants, &grants);
    let result = plan.run_entry("", false, &mut bindings).unwrap().0;
    assert_eq!(result, "⟨result: Some(5)⟩");
    assert_eq!(provider.stdout(), "slept\n");

    let plan = simulation::compile(&linked).unwrap();
    for seed in 0..20 {
        let mut config = Config::new(
            seed,
            Budgets {
                fuel: 10_000,
                events: 100,
                horizon: 100,
            },
        );
        for provider in [
            ProviderVersion::StdoutV1,
            ProviderVersion::VirtualMonotonicV1,
            ProviderVersion::ReadFilesV1,
        ] {
            config.providers.insert(provider);
        }
        config.files.insert("data.txt".into(), "hello".into());
        let mut world = World::new(config);
        let result = world.run(&plan, "", false, &grants, &grants, &grants);
        assert_eq!(result.unwrap().0, "⟨result: Some(5)⟩", "seed {seed}");
        assert_eq!(world.stdout(), "slept\n", "seed {seed}");
    }
}
