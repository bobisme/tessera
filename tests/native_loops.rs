//! `task.serve` in packaged builds, against `tessera run` on one clock: what only
//! matters where the runtime calls `next` and `work`. `task_serve.rs` and
//! `task_cancellation.rs` compare many more programs.
#![cfg(all(
    feature = "native-cranelift",
    target_os = "linux",
    target_env = "gnu",
    target_arch = "x86_64"
))]

#[path = "support/same_clock.rs"]
mod same_clock;

use same_clock::{
    SLOW, Shipped,
    packaged::{self, Packaged, call, text},
    slowly,
};
use std::{
    io::{BufRead as _, BufReader, Read as _, Write as _},
    os::unix::process::ExitStatusExt as _,
    path::PathBuf,
    process::{Command, Output},
    time::Duration,
};

const HEAD: &str = r#"use std.task as task
use std.task (Failed, Cancelled)
use std.time as clock
use std.seq as seq
use std.collections as c
use std.math (remainder)
use std.io (printOrFail as print)

pub type T ← Leaf | Node(T, Int, T)

rest(n) : Int → Unit ← clock.sleep(clock.nanoseconds(n))
now(start) ← clock.asNanoseconds(clock.since(clock.monotonicNow(), start))
undo(name, outcome) ← match outcome
  Ok(_) → print(f"{name} ok")
  Err(Failed) → print(f"{name} failed")
  Err(Cancelled) → print(f"{name} cancelled")
"#;

const RIGHTS: &str = r#"["io.stdout", "time.timer", "time.monotonic"]"#;

fn source(body: &str) -> String {
    format!("{HEAD}{body}").replace("RIGHTS", RIGHTS)
}

/// The packaged builds of a program that may print.
fn build(packaged: &Packaged, name: &str, body: &str) -> Vec<(&'static str, PathBuf)> {
    let mut program = packaged.program(name, &source(body));
    program.effects = true;
    let build = |backend| {
        let (built, binary) = packaged.build(&program, backend);
        assert!(built.status.success(), "{name} {backend}: {built:?}");
        (backend, binary)
    };
    packaged::backends().into_iter().map(build).collect()
}

/// Items of every kind go from `next` to `work`, beside values that both
/// functions capture. Each round reads the captured ones again.
#[test]
fn items_of_every_kind_reach_work() {
    let packaged = Packaged::new();
    let cases = [
        (
            "values",
            r#"
next(start, words, unit) ←
  _ ← rest(3)
  n ← now(start)
  (seq.append(words, [f"at {n}"]), ⟨a: n * 2 ∥ b: if remainder(n, 2) = 0 then Some(words) else None()⟩, c.mapFromEntries([("n", n)]))
work(words, item) ←
  _ ← print(f"{item.0}, {item.1.a}, {item.1.b}, {c.mapEntries(item.2)}, {length(words)}")
  _ ← rest(2)
  print("done")
main(k) : Int → Seq String ←
  words ← map(i ↦ f"word {i}", seq.range(0, k))
  _ ← task.serve(next(clock.monotonicNow(), words), work(words), reason ↦ print(f"{length(words)}"))
  words
"#,
        ),
        (
            "recursive",
            r#"
top(t) : T → Int ← match t
  Leaf → 0
  Node(_, v, _) → v
grow(t, n) : T × Int → T ← fold((t, i) ↦ if remainder(i, 2) = 0 then Node(t, i, Leaf()) else Node(Leaf(), i, t), t, seq.range(0, n))
next(start, t, unit) ←
  _ ← rest(3)
  grow(t, now(start))
work(t, item) ←
  _ ← rest(2)
  print(f"{top(item)} on {top(t)}")
main(k) : Int → T ←
  t ← grow(Leaf(), k)
  _ ← task.serve(next(clock.monotonicNow(), t), work(t), reason ↦ print(f"{top(t)}"))
  t
"#,
        ),
        // Neither function captures anything, and the item is empty.
        (
            "nothing",
            r#"
next(unit) : Unit → Unit ← rest(3)
work(item) : Unit → Unit ← print(f"{item}")
main(k) : Int → Unit ← task.serve(next, work, reason ↦ print("end"))
"#,
        ),
    ];
    packaged::each(&cases, |(name, body)| {
        let program = Shipped::native(&packaged, name, &source(body));
        for input in ["0", "3"] {
            for stop in [0, 4, 10, 16] {
                let run = program.compare_stopped(input, &[stop]);
                assert!(run.ok, "{}", run.stderr);
            }
        }
    });
}

/// `next` has its item and is in a release when the stop comes. That cancels a
/// task that `next` started. While that releases what it holds, nothing wakes at
/// the time when its wait would have ended. The runs also compare each sleep.
#[test]
fn a_stop_forgets_the_timers_of_the_tasks_that_it_cancels() {
    let packaged = Packaged::new();
    let body = r#"
next(unit) : Unit → Int ←
  _ ← task.spawn(sleeps, RIGHTS)
  task.bracket("r", name ↦ 1, slowly)
sleeps(unit) : Unit → Unit ← task.bracket("s", waits, releases)
waits(name) : String → Unit ←
  _ ← rest(20)
  print("slept")
releases(name, outcome) ← rest(25)
slowly(name, outcome) ← rest(50)
work(item) ← print(f"item {item + 0}")
loop(unit) : Unit → Unit ← task.serve(next, work, reason ↦ print("stops"))
main(k) : Int → Unit ← task.scope(loop)
"#;
    let program = Shipped::native(&packaged, "timers", &source(body));
    for (stop, slept) in [(5, false), (19, false), (30, true)] {
        let run = program.compare_stopped("0", &[stop]);
        assert!(run.ok, "{}", run.stderr);
        assert_eq!(
            run.stdout.contains("slept"),
            slept,
            "{stop}: {}",
            run.stdout
        );
        assert!(
            run.stdout.contains("item 1\nstops\n"),
            "{stop}: {}",
            run.stdout
        );
    }
}

/// One loop in a bracket and one beside it, in different tasks. The first signal
/// asks both, the second cancels both and releases, and the third ends the
/// process.
#[test]
fn two_loops_take_one_two_and_three_signals() {
    let packaged = Packaged::new();
    let body = r#"
next(name, n, unit) ←
  _ ← rest(n)
  _ ← print(f"{name} taken")
  1
work(name, n, item) ←
  _ ← print(f"{name} works")
  _ ← rest(n)
  print(f"{name} worked")
loop(name, idle, n) ← task.serve(next(name, idle), work(name, n), reason ↦ print(f"{name} stops"))
slowUndo(name, outcome) ←
  _ ← undo(name, outcome)
  _ ← rest(6)
  print(f"{name} released")
held(unit) : Unit → Unit ← task.bracket("held", name ↦ loop(name, 4, 9), slowUndo)
free(unit) : Unit → Unit ← loop("free", 3, 7)
spawned(unit) : Unit → Unit ←
  _ ← task.spawn(held, RIGHTS)
  _ ← task.spawn(free, RIGHTS)
  print("both run")
main(case) : Int → Unit ← if case = 0 then task.both(held, free, RIGHTS).0 else task.scope(spawned)
"#;
    let mut program = Shipped::native(&packaged, "two", &slowly(&source(body)));
    program.unit = SLOW;
    let cases: Vec<_> = (0..2)
        .flat_map(|case| (0..24).map(move |at| (case, at)))
        .collect();
    let seen = packaged::spread(&cases, 8, |&(case, at)| {
        let input = case.to_string();
        let mut released = [false; 3];
        for later in [1, 4] {
            let signals = [at, at + later, at + later + 3];
            let [one, two, three] =
                [1, 2, 3].map(|count| program.compare_stopped(&input, &signals[..count]));
            let count = |run: &same_clock::Seen, line: &str| run.stdout.matches(line).count();
            assert!(one.ok, "{signals:?}\n{}", one.stdout);
            for name in ["free", "held"] {
                let of = |what| count(&one, &format!("{name} {what}\n"));
                assert_eq!(of("taken"), of("worked"), "{signals:?}\n{}", one.stdout);
                assert_eq!(of("stops"), 1, "{signals:?}\n{}", one.stdout);
            }
            assert!(count(&one, "held ok\n") == 1 && count(&one, "held released\n") == 1);
            released[0] |= two.stopped && count(&two, "held cancelled\nheld released\n") == 1;
            released[1] |= two.stopped && count(&two, "free stops\n") == 0;
            released[2] |= three.stopped && count(&three, "held released\n") == 0;
        }
        released
    });
    // A second signal cancels both loops, and a third one a release.
    for at in 0..3 {
        assert!(seen.iter().any(|seen| seen[at]), "{at}");
    }
}

/// Whatever a round forgets would stay to the end. Each has some 80 KB, and all
/// of them together do not fit in memory.
#[test]
fn rounds_leave_nothing_behind() {
    let packaged = Packaged::new();
    let body = r#"
next(xs, unit) ← seq.append(xs, [length(xs)])
work(end, xs, item) ← if clock.reached(clock.monotonicNow(), end) then task.requestStop() else if length(item) = length(xs) + 1 then () else print("wrong")
# The same with a task for each item, which ends with it.
started(xs, unit) ← task.both(unit ↦ length(xs), unit ↦ xs, []).1
count(xs, unit) ←
  _ ← task.yield()
  length(xs)
counted(link, item) ← match task.receive(link)
  Some(n) → if n + item < 0 then print("never") else ()
  None → task.requestStop()
feed(link, n, unit) ←
  _ ← fold((s, i) ↦ isOk(task.send(link, i)), true, seq.range(0, n))
  task.closeSend(link)
many(n, unit) ←
  xs ← seq.range(0, 2000)
  link ← task.channel(16, 0)
  _ ← task.spawn(feed(link.sender, n), RIGHTS)
  task.serve(count(xs), counted(link.receiver), reason ↦ print("counted"))
main(n) : Int → Unit ← task.scope(many(n))
"#;
    // The first two functions are used by the program with large items.
    let large = body.replace(
        "main(n) : Int → Unit ← task.scope(many(n))",
        "main(n) : Int → Unit ←
  xs ← seq.range(0, 10000)
  end ← clock.after(clock.monotonicNow(), clock.milliseconds(n))
  _ ← task.serve(next(xs), work(end, xs), reason ↦ print(\"large\"))
  print(\"end\")",
    );
    // Each round cancels a loop whose work has begun, and the program goes on.
    let cut = r#"
next(xs, unit) ← seq.append(xs, [length(xs)])
work(link, item) ←
  _ ← task.send(link, length(item))
  clock.sleep(clock.seconds(1000))
round(xs, unit) ←
  link ← task.channel(1, 0)
  t ← task.spawn(u ↦ task.serve(next(xs), work(link.sender), reason ↦ print("never")), RIGHTS)
  _ ← task.receive(link.receiver)
  task.cancel(t)
main(n) : Int → Unit ←
  xs ← seq.range(0, 10000)
  _ ← fold((s, i) ↦ task.scope(round(xs)), (), seq.range(0, n))
  print("cut")
"#;
    for (name, body, input, expected) in [
        ("cut", cut, "4000", "cut\n⟨result: ()⟩\n"),
        ("many", body, "100000", "counted\n⟨result: ()⟩\n"),
        ("large", &large, "1500", "large\nend\n⟨result: ()⟩\n"),
    ] {
        for (backend, binary) in build(&packaged, name, body) {
            let mut command = Command::new("sh");
            let limit = "ulimit -v 200000 && exec timeout -s KILL 60 \"$0\" --stdout --timer --clock-monotonic";
            let output = call(command.args(["-c", limit]).arg(&binary), input);
            assert!(output.status.success(), "{name} {backend}: {output:?}");
            assert_eq!(text(&output.stdout), expected, "{name} {backend}");
        }
    }
}

/// The limit of a join or a group cancels a loop at each moment, alone or around
/// the time of a signal. An item that `next` has returned still reaches `work`,
/// which is then cancelled like any other task.
#[test]
fn a_limit_loses_no_item() {
    let packaged = Packaged::new();
    let body = r#"
next(unit) ←
  _ ← rest(3)
  _ ← task.bracket("r", name ↦ 1, slowly)
  _ ← print("taken")
  1
slowly(name, outcome) ← rest(2)
work(item) ←
  _ ← print("begun")
  _ ← rest(4)
  print("worked")
loop(unit) : Unit → Unit ← task.serve(next, work, reason ↦ print("stops"))
held(unit) : Unit → Unit ← task.bracket("held", name ↦ loop(()), undo)
joined(n, unit) : Int × Unit → Unit ←
  child ← task.spawn(held, RIGHTS)
  r ← task.joinUntil(child, clock.after(clock.monotonicNow(), clock.nanoseconds(n)))
  print(f"timed out {r.timedOut}, tied {r.tied}")
grouped(n) ←
  both ← task.bothUntil(held, loop, RIGHTS, clock.after(clock.monotonicNow(), clock.nanoseconds(n)))
  print(f"late {both = None()}")
main(n) : Int → Unit ← if n < 100 then task.scope(joined(n)) else grouped(n - 100)
"#;
    let program = Shipped::native(&packaged, "limit", &source(body));
    let cases: Vec<_> = (0..24).chain(100..124).collect();
    let seen = packaged::spread(&cases, 8, |limit: &i64| {
        let at = limit % 100;
        let mut seen = [0; 2];
        for signals in [vec![], vec![at], vec![(at - 2).max(0)], vec![at + 2]] {
            let run = program.compare_stopped(&limit.to_string(), &signals);
            let count = |line: &str| run.stdout.lines().filter(|l| *l == line).count();
            assert!(run.ok, "{limit} {signals:?}\n{}", run.stderr);
            assert_eq!(count("taken"), count("begun"), "{limit} {signals:?}");
            seen[0] += count("taken");
            seen[1] += count("begun") - count("worked");
        }
        seen
    });
    let [items, cut] = [0, 1].map(|at| seen.iter().map(|seen| seen[at]).sum::<usize>());
    println!("{items} items, {cut} cut short");
    assert!(items > 100 && cut > 20, "{items} {cut}");
}

/// From the line "armed" on, count the calls that allocate, free or write. At the
/// one with the number `AT`, do what `STEP` says: refuse the memory, or send
/// SIGTERM before the call or after it. A signal that has not come by then comes
/// just before the first wait.
const STEP: &str = r#"
#define _GNU_SOURCE
#include <errno.h>
#include <poll.h>
#include <signal.h>
#include <stdlib.h>
#include <string.h>
#include <sys/syscall.h>
#include <unistd.h>
extern void *__libc_malloc(size_t);
extern void *__libc_calloc(size_t, size_t);
extern void *__libc_realloc(void *, size_t);
extern void *__libc_memalign(size_t, size_t);
extern void __libc_free(void *);
static long left = -1;
static char what;
static int now(char step) {
    return what == step && left == 0;
}
static int begin(void) {
    if (now('b')) { left = -1; raise(SIGTERM); }
    if (now('r')) { left = -1; errno = ENOMEM; return 1; }
    return 0;
}
static void end(void) {
    if (now('a')) { left = -1; raise(SIGTERM); }
    if (left > 0) left--;
}
#define CALL(call) if (begin()) return 0; void *p = call; end(); return p;
void *malloc(size_t n) { CALL(__libc_malloc(n)) }
void *calloc(size_t n, size_t m) { CALL(__libc_calloc(n, m)) }
void *realloc(void *p0, size_t n) { CALL(__libc_realloc(p0, n)) }
void *aligned_alloc(size_t a, size_t n) { CALL(__libc_memalign(a, n)) }
int posix_memalign(void **p, size_t a, size_t n) {
    if (begin()) return ENOMEM;
    *p = __libc_memalign(a, n);
    end();
    return *p ? 0 : ENOMEM;
}
void free(void *p) {
    if (what != 'r') begin();
    __libc_free(p);
    if (what != 'r') end();
}
int ppoll(struct pollfd *watched, nfds_t n, const struct timespec *limit, const sigset_t *mask) {
    struct timespec given = limit ? *limit : (struct timespec){0, 0};
    if (left >= 0 && what != 'r') { left = -1; raise(SIGTERM); }
    return syscall(SYS_ppoll, watched, n, limit ? &given : 0, mask, 8);
}
ssize_t write(int file, const void *bytes, size_t n) {
    ssize_t done = syscall(SYS_write, file, bytes, n);
    if (file == 1 && what != 'r') end();
    if (n > 4 && !memcmp(bytes, "armed", 5)) {
        left = atol(getenv("AT"));
        what = *getenv("STEP");
    }
    return done;
}
"#;

fn step(binary: &std::path::Path, library: &PathBuf, input: &str, step: &str, at: u32) -> Output {
    // A program that has lost a signal would wait for an hour.
    let mut command = Command::new("timeout");
    command.args(["-s", "KILL", "20"]).arg(binary);
    command.args(["--stdout", "--timer", "--clock-monotonic"]);
    command.env("LD_PRELOAD", library).env("STEP", step);
    call(command.env("AT", at.to_string()), input)
}

/// A signal comes at each step of the start of a loop, whose first item would
/// come after an hour. Before the loop counts, the signal ends the process, or
/// cancels the program if a bracket is open. After that, it stops the loop. It is
/// never forgotten.
#[test]
fn a_signal_while_a_loop_begins_is_not_lost() {
    let packaged = Packaged::new();
    let library = packaged.preload("step", STEP);
    let body = r#"
next(unit) : Unit → Int ←
  _ ← clock.sleep(clock.seconds(3600))
  1
loop(unit) : Unit → Unit ←
  _ ← print("armed")
  task.serve(next, item ↦ print("an item"), reason ↦ print("stops"))
held(unit) : Unit → Unit ← task.bracket("held", name ↦ loop(()), undo)
child(unit) : Unit → Unit ←
  _ ← task.spawn(loop, RIGHTS)
  ()
main(case) : Int → Unit ← if case = 0 then loop(()) else if case = 1 then held(()) else task.scope(child)
"#;
    for (backend, binary) in build(&packaged, "begins", body) {
        for input in ["0", "1", "2"] {
            let mut seen = [0; 3];
            // The last ones come just before the wait.
            for (when, at) in ["b", "a"]
                .into_iter()
                .flat_map(|w| (0..12).map(move |at| (w, at)))
            {
                let output = step(&binary, &library, input, when, at);
                let signal = output.status.signal();
                let lines = text(&output.stdout).lines().collect::<Vec<_>>().join(" / ");
                let kind = match (input, signal, &*lines) {
                    // The loop has begun, so it stops.
                    ("0" | "2", None, "armed / stops / ⟨result: ()⟩")
                    | ("1", None, "armed / stops / held ok / ⟨result: ()⟩") => 0,
                    // It has not.
                    ("0" | "2", Some(libc::SIGTERM), "armed") => 1,
                    ("1", Some(libc::SIGTERM), "armed / held cancelled") => 2,
                    _ => panic!("{backend} {input} {when}{at}: {lines}, {output:?}"),
                };
                seen[kind] += 1;
            }
            println!("{backend} {input}: stopped, ended, cancelled: {seen:?}");
            assert!(seen[0] > 0 && seen[1] + seen[2] > 0, "{seen:?}");
        }
    }
}

/// An item that `next` has returned reaches `work`, or else the program says that
/// it failed. If memory for the runtime itself is refused, the process ends, but
/// never between the two functions.
#[test]
fn a_refused_allocation_does_not_lose_an_item() {
    let packaged = Packaged::new();
    let library = packaged.preload("step", STEP);
    let body = r#"
next(start, words, unit) ←
  _ ← task.yield()
  n ← length(words) + 1
  item ← seq.append(words, [f"item {n}"])
  _ ← print("taken")
  item
work(words, item) ←
  _ ← print("begun")
  more ← seq.append(item, words)
  _ ← print(f"worked {length(more)}")
  if length(item) > 0 then task.requestStop() else ()
loop(k, unit) ←
  words ← map(i ↦ f"word {i}", seq.range(0, k))
  _ ← print("armed")
  task.serve(next(clock.monotonicNow(), words), work(words), reason ↦ print("stops"))
main(k) : Int → Unit ← if k = 3 then loop(k, ()) else task.both(loop(k), unit ↦ (), RIGHTS).0
"#;
    for (backend, binary) in build(&packaged, "refused", body) {
        for input in ["3", "4"] {
            let mut seen = [0; 4];
            for at in 0..90 {
                let output = step(&binary, &library, input, "r", at);
                let context = format!("{backend} {input} {at}: {output:?}");
                let count = |line| text(&output.stdout).lines().filter(|l| *l == line).count();
                let kind = match (output.status.code(), count("taken"), count("begun")) {
                    (Some(0), 1, 1) if count("stops") == 1 => 0,
                    // An ordinary failure, also for the item itself.
                    (Some(1), taken, begun) if taken >= begun => {
                        let failure = text(&output.stderr);
                        assert!(failure.contains("refused"), "{context}");
                        1 + usize::from(taken > begun)
                    }
                    // The runtime itself needs this memory.
                    (None, taken, begun) if taken == begun => 3,
                    _ => panic!("{context}"),
                };
                seen[kind] += 1;
            }
            println!("{backend} {input}: whole, failed, item refused, ended: {seen:?}");
            assert!(seen[0] > 0 && seen[1] > 0 && seen[2] > 0, "{seen:?}");
        }
    }
}

/// Real signals at any moment, also while `next` or `work` calculates. Every item
/// is worked on, and the program ends normally.
#[test]
fn a_signal_at_any_moment_loses_no_item() {
    let packaged = Packaged::new();
    let body = r#"
next(name, unit) ←
  _ ← task.yield()
  _ ← print(f"{name} taken")
  1
work(name, item) ← print(f"{name} worked")
loop(name, unit) ← task.serve(next(name), work(name), reason ↦ print(f"{name} stops"))
main(n) : Int → Unit ← if n = 0 then loop("a", ()) else task.both(loop("a"), loop("b"), RIGHTS).0
"#;
    for (backend, binary) in build(&packaged, "moments", body) {
        let runs: Vec<_> = (0..60).collect();
        packaged::spread(&runs, 6, |run| {
            // A program that never stops is killed after 20 s.
            let mut command = Command::new("timeout");
            command.args(["-s", "KILL", "20"]).arg(&binary);
            command.args(["--stdout", "-"]);
            let mut child = packaged::start(&mut command);
            let mut stdin = child.stdin.take().unwrap();
            write!(stdin, "{}", run % 2).unwrap();
            drop(stdin);
            let mut stdout = BufReader::new(child.stdout.take().unwrap());
            let mut lines = String::new();
            stdout.read_line(&mut lines).unwrap(); // Now a loop runs.
            std::thread::sleep(Duration::from_micros(run * 97));
            let children = format!("/proc/{0}/task/{0}/children", child.id());
            let program = std::fs::read_to_string(children).unwrap();
            let program = program.trim().parse().unwrap();
            assert_eq!(unsafe { libc::kill(program, libc::SIGTERM) }, 0);
            stdout.read_to_string(&mut lines).unwrap();
            assert!(child.wait().unwrap().success(), "{backend} {run}");
            for name in ["a", "b"].into_iter().take(1 + (*run % 2) as usize) {
                let count = |what| lines.matches(&format!("{name} {what}\n")).count();
                assert_eq!(count("taken"), count("worked"), "{backend} {run}");
                assert_eq!(count("stops"), 1, "{backend} {run}");
            }
            assert!(lines.ends_with("⟨result: ()⟩\n"), "{backend} {run}");
        });
    }
}
