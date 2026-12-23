//! `tessera run` and a stock Rust build must cancel tasks at the same points.
//! Both engines run here on a clock that moves only when a program waits or
//! does marked work, so every deadline, tie and timer order is exact.
#![cfg(all(target_os = "linux", target_env = "gnu", target_arch = "x86_64"))]

use std::{
    fmt::Write as _,
    fs,
    io::Write as _,
    path::PathBuf,
    process::{Command, Stdio},
};
use tessera::{
    modules::{
        Capability, Duration, EffectBindings, EffectGrants, EffectProvider, Instant, Linked,
        OrderedPlan, Project, ProviderError, Timestamp, VirtualClock, VirtualProvider,
    },
    simulation::{self, Budgets, Config, ProviderVersion, Stop, World},
};

const CASES: usize = 16;
const DEFAULT_SEED: u64 = 0x9e37_79b9_7f4a_7c15;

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

const RIGHTS: &str = r#"["io.stdout", "time.timer", "time.monotonic", "time.wall"]"#;

/// Writes one function per task, scope or producer.
struct Generator {
    state: u64,
    source: String,
    functions: usize,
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
        Some(match self.below(if depth == 0 { 13 } else { 18 }) {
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
                writeln!(body, "  _ ← rest({delay})").unwrap();
                return None;
            }
            8 => {
                writeln!(body, "  _ ← task.yield()").unwrap();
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
                format!("pairOr(task.bothUntil({left}, {right}, {RIGHTS}, soon({limit})))")
            }
            _ => {
                let item = self.task(depth - 1);
                let (width, limit) = (1 + self.below(3), self.below(9));
                let call = format!("{width}, n ↦ n + {item}(()), [1, 2, 3], {RIGHTS}");
                if self.below(2) == 0 {
                    format!("total(task.mapConcurrent({call}))")
                } else {
                    format!("totalOr(task.mapConcurrentUntil({call}, soon({limit})))")
                }
            }
        })
    }

    fn task(&mut self, depth: usize) -> String {
        let (mut body, mut values) = (String::new(), 0);
        for _ in 0..1 + self.below(4) {
            if let Some(value) = self.common(depth, &mut body) {
                writeln!(body, "  v{values} ← {value}").unwrap();
                values += 1;
            }
        }
        self.function("unit", "Unit", &body, values)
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
            let pick = self.below(10);
            let value = match pick {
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
                            format!("timed(task.joinUntil(c{child}, soon({limit})))")
                        }
                    }
                }
                7 if channel => {
                    let limit = self.below(9);
                    format!("timed(task.receiveUntil(fifo.receiver, soon({limit})))")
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
            2 if channel => {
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

fn program(seed: u64) -> String {
    let mut generator = Generator {
        state: seed,
        source: PRELUDE.into(),
        functions: 0,
    };
    let names = (0..CASES)
        .map(|case| generator.scope(1 + case % 3))
        .collect::<Vec<_>>();
    let select = generator.select(&names, 0);
    write!(
        generator.source,
        "\nmain(case) : Int → (Int, Int) ←\n  start ← clock.monotonicNow()\n  value ← {select}\n  \
         (value, clock.asNanoseconds(clock.since(clock.monotonicNow(), start)))\n"
    )
    .unwrap();
    generator.source
}

/// Nanoseconds that reading the wall clock takes. It stands for work that
/// runs past a deadline without waiting.
const WORK: i64 = 3;

fn grants() -> EffectGrants {
    EffectGrants::default().stdout().monotonic_clock().timer()
}

struct ExactProvider {
    clock: VirtualClock,
    stdout: String,
}

impl EffectProvider for ExactProvider {
    fn supports(&self, capability: Capability) -> bool {
        matches!(
            capability,
            Capability::Stdout
                | Capability::MonotonicClock
                | Capability::WallClock
                | Capability::Timer
        )
    }

    fn print(&mut self, text: &str) -> Result<(), ProviderError> {
        self.stdout += text;
        self.stdout.push('\n');
        Ok(())
    }

    fn monotonic_now(&mut self) -> Result<Instant, ProviderError> {
        Ok(self.clock.monotonic_now())
    }

    fn wall_now(&mut self) -> Result<Timestamp, ProviderError> {
        self.clock.sleep(Duration::from_nanos(WORK))?;
        Ok(self.clock.wall_now()?)
    }

    fn sleep(&mut self, duration: Duration) -> Result<(), ProviderError> {
        Ok(self.clock.sleep(duration)?)
    }

    fn sleep_until(&mut self, deadline: &Instant) -> Result<(), ProviderError> {
        Ok(self.clock.sleep_until(deadline)?)
    }
}

/// `tessera run` and a stock build of the same program.
struct Engines {
    linked: Linked,
    binary: PathBuf,
    _dir: tempfile::TempDir,
}

struct Outcome {
    stdout: String,
    /// The result, or the message of the checked failure.
    result: Result<String, String>,
}

impl Engines {
    fn build(source: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("main.tes");
        fs::write(&path, source).unwrap();
        let linked = Project::load(&path).unwrap().link().unwrap();
        let rust = dir.path().join("main.rs");
        let binary = dir.path().join("main");
        let artifact = linked.scalar_plan().unwrap().cpu_artifact().unwrap();
        fs::write(&rust, exact_clock(&artifact.rust)).unwrap();
        let compiled = Command::new("rustc")
            .args(["--edition", "2024", "-Awarnings"])
            .arg(&rust)
            .arg("-o")
            .arg(&binary)
            .output()
            .unwrap();
        assert!(
            compiled.status.success(),
            "{}",
            String::from_utf8_lossy(&compiled.stderr)
        );
        Self {
            linked,
            binary,
            _dir: dir,
        }
    }

    fn plan(&self) -> OrderedPlan<'_> {
        self.linked.scalar_plan().unwrap()
    }

    fn run(plan: &OrderedPlan<'_>, case: usize) -> Outcome {
        let grants = grants().wall_clock();
        let mut provider = ExactProvider {
            clock: VirtualClock::new(Timestamp::from_unix_nanos(0)),
            stdout: String::new(),
        };
        let mut bindings = EffectBindings::new(&mut provider, &grants, &grants, &grants);
        let result = plan
            .run_entry(&case.to_string(), false, &mut bindings)
            .map(|(value, _)| value)
            .map_err(|failure| failure.to_string());
        Outcome {
            stdout: provider.stdout,
            result,
        }
    }

    fn stock(&self, case: usize) -> Outcome {
        let mut child = Command::new(&self.binary)
            .args(["--stdout", "--timer", "--clock-monotonic", "--clock-wall"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        input.write_all(case.to_string().as_bytes()).unwrap();
        drop(input);
        let output = child.wait_with_output().unwrap();
        let mut stdout = String::from_utf8(output.stdout).unwrap();
        let stderr = String::from_utf8(output.stderr).unwrap();
        let result = if output.status.success() {
            // The result is the last line that the program prints.
            let start = stdout.trim_end().rfind('\n').map_or(0, |end| end + 1);
            Ok(stdout.split_off(start).trim_end().to_owned())
        } else {
            Err(without_lines(&stderr))
        };
        Outcome { stdout, result }
    }
}

/// The production application and runtime, with only the clock replaced.
fn exact_clock(rust: &str) -> String {
    let clock = r#"mod modules {
#[derive(Default)]
struct ExactClock {
    domain: crate::time_values::ClockDomain,
    now: i64,
}
impl ExactClock {
    fn monotonic_now(&mut self) -> Result<crate::time_values::Instant, crate::NativeFailure> {
        Ok(self.domain.instant(self.now))
    }
    fn sleep_until(&mut self, deadline: &crate::time_values::Instant) -> Result<(), crate::NativeFailure> {
        self.now = self.now.max(self.domain.ticks(deadline)?);
        Ok(())
    }
}
"#;
    let work = format!("{{ self.clock.now += {WORK}; SystemClock::wall_now() }}");
    rust.replace("mod modules {\n", clock)
        .replace("clock: SystemClock", "clock: ExactClock")
        .replace("        SystemClock::wall_now()\n", &work)
}

/// A stock build puts `line N: ` before each failure.
fn without_lines(stderr: &str) -> String {
    let mut parts = stderr.trim_end().split("line ");
    let mut text = parts.next().unwrap().to_owned();
    for part in parts {
        let part = part.trim_start_matches(|c: char| c.is_ascii_digit());
        text += part.strip_prefix(": ").unwrap();
    }
    text
}

/// The first number of `⟨result: (sum, elapsed)⟩`. A child without a value
/// adds at least 1000, and nothing else comes close.
fn sum(value: &str) -> i64 {
    let digits = value.trim_start_matches(|c: char| !c.is_ascii_digit());
    digits.split(',').next().unwrap().parse().unwrap()
}

#[test]
fn random_programs_cancel_at_the_same_points() {
    // Set TESSERA_CANCEL_SEED to search other programs.
    let given = std::env::var("TESSERA_CANCEL_SEED").ok();
    let seed = given
        .as_ref()
        .map_or(DEFAULT_SEED, |seed| seed.parse().unwrap());
    let engines = Engines::build(&program(seed));
    let plan = engines.plan();
    let (mut finished, mut failed, mut cancelled) = (0, 0, 0);
    let mut different = String::new();
    for case in 0..CASES {
        let run = Engines::run(&plan, case);
        let stock = engines.stock(case);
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
    let summary = format!("{finished} finished, {failed} failed, {cancelled} lost a child");
    println!("{summary}");
    // The generator must keep producing every kind of outcome.
    assert!(
        given.is_some() || (finished > 5 && failed > 1 && cancelled > 2),
        "{summary}"
    );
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
            ("run", Engines::run(&live, case)),
            ("stock", engines.stock(case)),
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
            ("run", Engines::run(&plan, case)),
            ("stock", engines.stock(case)),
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
