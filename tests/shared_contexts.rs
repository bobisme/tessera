//! A helper that is worth sharing, in every construct that lowers a body in its
//! own context: tasks, groups, contracts, closures, joined loops and files. Run
//! this after a change to the native lowering. The interpreter decides what is
//! right. The larger rounds are ignored:
//! `cargo nextest run --test shared_contexts --run-ignored only`, with the
//! features of the native backends. `SEEDS=100..500` selects programs.
#![cfg(all(
    feature = "native-cranelift",
    target_os = "linux",
    target_env = "gnu",
    target_arch = "x86_64"
))]

#[path = "support/packaged.rs"]
mod packaged;

use packaged::{Packaged, each};
use std::{
    fmt::Write,
    fs,
    ops::Range,
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

/// Name, text and call. WORK is enough steps that a body is worth sharing.
const HELPERS: [(&str, &str, &str); 5] = [
    (
        "straight",
        "work(x, k) : Int × Int → Int ← WORK + k",
        "work({}, 3)",
    ),
    (
        "loop",
        "work(x, k) : Int × Int → Int ← fold((t, i) ↦ t + i * x, k, seq.range(0, 5)) + WORK",
        "work({}, 3)",
    ),
    (
        "list",
        "work(x, k) : Int × Int → Seq Int ←
  y ← WORK
  map(i ↦ i + y, seq.append(seq.range(0, 3), [k, x]))
total(v) : Seq Int → Int ← fold((t, i) ↦ t + i, 0, v)",
        "total(work({}, 3))",
    ),
    (
        "text",
        r#"work(x, k) : Int × Int → String ←
  y ← WORK
  fold((t, i) ↦ f"{t}{i + y},", f"{k}", [x, 1])"#,
        "length(work({}, 3))",
    ),
    (
        "untyped",
        "work(x, k) ←
  y ← WORK
  map(i ↦ i + y, map(i ↦ i * x, [k, 1, 2]))
total(v) : Seq Int → Int ← fold((t, i) ↦ t + i, 0, v)",
        "total(work({}, 3))",
    ),
];

/// Name, text, result of `go`, and whether it has effects. `C[x]` is a call of
/// the helper.
type Construct = (&'static str, &'static str, &'static str, bool);

const CONSTRUCTS: &[Construct] = &[
    ("plain", "go(n) : Int → Int ← C[n] + C[n + 1]", "Int", false),
    (
        "spawn",
        "use std.task as task
run(n, unit) ←
  a ← task.spawn(unit ↦ C[n], [])
  b ← task.spawn(unit ↦ C[n + 1], [])
  y ← task.join(b)
  x ← task.join(a)
  (x, y)
go(n) : Int → (Option Int, Option Int) ← task.scope(run(n))",
        "(Option Int, Option Int)",
        true,
    ),
    (
        "spawn and parent",
        "use std.task as task
run(n, unit) ←
  a ← task.spawn(unit ↦ C[n], [])
  p ← C[n + 2]
  x ← task.join(a)
  (x, p)
go(n) : Int → (Option Int, Int) ← task.scope(run(n))",
        "(Option Int, Int)",
        true,
    ),
    (
        "spawn twice inside",
        "use std.task as task
both(n, unit) ← C[n] + C[n + 1]
run(n, unit) ←
  a ← task.spawn(both(n), [])
  task.join(a)
go(n) : Int → Option Int ← task.scope(run(n))",
        "Option Int",
        true,
    ),
    (
        "nested scopes",
        "use std.task as task
inner(n, unit) ←
  a ← task.spawn(unit ↦ C[n], [])
  _ ← task.yield()
  (task.join(a), C[n + 1])
run(n, unit) ←
  a ← task.spawn(unit ↦ task.scope(inner(n)), [])
  task.join(a)
go(n) : Int → Option (Option Int, Int) ← task.scope(run(n))",
        "Option (Option Int, Int)",
        true,
    ),
    (
        "both",
        "use std.task as task
go(n) : Int → (Int, Int) ← task.both(unit ↦ C[n], unit ↦ C[n + 1], [])",
        "(Int, Int)",
        true,
    ),
    (
        "mapConcurrent",
        "use std.task as task
one(n, x) ←
  a ← C[x]
  _ ← task.yield()
  a + C[x + n]
go(n) : Int → Seq Int ← task.mapConcurrent(2, one(n), [n, n + 1, 4], [])",
        "Seq Int",
        true,
    ),
    (
        "channel",
        "use std.task as task
give(to, n, unit) ←
  _ ← discard(task.send(to, C[n]))
  _ ← discard(task.send(to, C[n + 1]))
  task.closeSend(to)
pull(from, unit) ←
  a ← task.receive(from)
  b ← task.receive(from)
  c ← match a
    Some(x) → C[x]
    None() → 0
  (c, b)
run(n, unit) ←
  c ← task.channel(1, 0)
  _ ← task.spawn(give(c.sender, n), [])
  r ← task.spawn(pull(c.receiver), [])
  task.join(r)
go(n) : Int → Option (Int, Option Int) ← task.scope(run(n))",
        "Option (Int, Option Int)",
        true,
    ),
    (
        "loop of tasks",
        "use std.task as task
child(x, unit) ← C[x]
run(x, unit) ←
  a ← task.spawn(child(x), [])
  b ← task.spawn(child(x + 1), [])
  (task.join(a), task.join(b))
go(n) : Int → Seq (Option Int, Option Int) ← map(x ↦ task.scope(run(x)), [n, n + 1])",
        "Seq (Option Int, Option Int)",
        true,
    ),
    (
        "print",
        r#"use std.io (printOrFail as print)
go(n) : Int → Int ←
  a ← C[n]
  _ ← print(f"a {a}")
  b ← C[n + 1]
  _ ← print(f"b {b}")
  a + b"#,
        "Int",
        true,
    ),
    (
        "print in tasks",
        r#"use std.task as task
use std.io (printOrFail as print)
say(n, unit) ←
  _ ← print(f"at {n}")
  a ← C[n]
  _ ← print(f"has {a}")
  a
run(n, unit) ←
  a ← task.spawn(say(n), ["io.stdout"])
  b ← task.spawn(say(n + 1), ["io.stdout"])
  (task.join(a), task.join(b))
go(n) : Int → (Option Int, Option Int) ← task.scope(run(n))"#,
        "(Option Int, Option Int)",
        true,
    ),
    (
        "timers",
        "use std.task as task
use std.time (asNanoseconds, monotonicNow, nanoseconds, since, sleep, sleepUntil, unixNanoseconds, wallNow)
nap(n, unit) ←
  a ← C[n]
  start ← monotonicNow()
  _ ← sleep(nanoseconds(3))
  b ← C[n + 1]
  _ ← sleepUntil(start)
  _ ← wallNow()
  if asNanoseconds(since(monotonicNow(), start)) ≥ 3 then a + b else 0
run(n, unit) ←
  rights ← [\"time.timer\", \"time.monotonic\", \"time.wall\"]
  a ← task.spawn(nap(n), rights)
  _ ← sleep(nanoseconds(2))
  both ← task.both(nap(n + 1), unit ↦ C[n], rights)
  (task.join(a), both)
go(n) : Int → (Option Int, (Int, Int)) ← task.scope(run(n))",
        "(Option Int, (Int, Int))",
        true,
    ),
    (
        "deadlines",
        "use std.task as task
use std.time (after, monotonicNow, seconds)
got(value) : Option Int → Int ←
  match value
    Some(n) → n
    None → 0
run(n, unit) ←
  soon ← after(monotonicNow(), seconds(3600))
  rights ← [\"time.timer\", \"time.monotonic\"]
  a ← task.joinUntil(task.spawn(unit ↦ C[n], rights), soon)
  ends ← task.channel(2, 0)
  _ ← discard(task.send(ends.sender, C[n + 1]))
  _ ← discard(task.send(ends.sender, C[n]))
  b ← task.receiveUntil(ends.receiver, soon)
  c ← task.drainUntil(ends.receiver, soon)
  d ← task.mapConcurrentUntil(2, x ↦ C[x + n], [0, 1], rights, soon)
  late ← task.bothUntil(unit ↦ C[n], unit ↦ C[n + 1], rights, monotonicNow())
  (got(a.value) + got(b.value), c.value, d, late)
go(n) : Int → (Int, Seq Int, Option (Seq Int), Option (Int, Int)) ← task.scope(run(n))",
        "(Int, Seq Int, Option (Seq Int), Option (Int, Int))",
        true,
    ),
    (
        "callback",
        "go(n) : Int → Seq Int ← map(x ↦ C[x] + C[x + n], [n, 1, 2])",
        "Seq Int",
        false,
    ),
    (
        "callback of a helper",
        "apply(f, x) ← f(x) + f(x + 1)
go(n) : Int → Int ← apply(x ↦ C[x + n], n)",
        "Int",
        false,
    ),
    (
        "tryFold",
        r#"step(n, t, x) ← if x = 9 then Err("nine") else Ok(t + C[x + n] - C[x])
go(n) : Int → Result Int String ← tryFold(step(n), 0, [n, 1, 2])"#,
        "Result Int String",
        false,
    ),
    (
        "propagation",
        r#"half(x) : Int → Result Int String ← if x > 100000000 then Err("big") else Ok(x)
go(n) : Int → Result Int String ←
  a ← half(C[n])?
  b ← half(C[n + a])?
  Ok(a + b)"#,
        "Result Int String",
        false,
    ),
    (
        "match",
        "go(n) : Int → (Int, Int) ←
  o ← if n > 2 then Some(n) else None()
  a ← match o
    Some(x) → C[x]
    None() → C[n + 1] + C[n + 2]
  (a, if n > 3 then C[a] else 0)",
        "(Int, Int)",
        false,
    ),
    (
        "joined loops",
        "go(n) : Int → (Int, Seq Int) ←
  xs ← seq.range(0, 6)
  a ← map(x ↦ C[x + n], xs)
  b ← map(x ↦ x + 1, a)
  c ← fold((t, x) ↦ t + x, 0, b)
  d ← map(x ↦ C[x], [c, n])
  (c, d)",
        "(Int, Seq Int)",
        false,
    ),
    (
        "joined loops in a task",
        "use std.task as task
inner(n, unit) ←
  xs ← seq.range(0, 6)
  a ← map(x ↦ C[x + n], xs)
  b ← fold((t, x) ↦ t + x, 0, map(x ↦ x + 1, a))
  b + C[n]
run(n, unit) ←
  a ← task.spawn(inner(n), [])
  b ← task.spawn(inner(n + 1), [])
  (task.join(a), task.join(b))
go(n) : Int → (Option Int, Option Int) ← task.scope(run(n))",
        "(Option Int, Option Int)",
        true,
    ),
    (
        "contract",
        "sure(n) : Int → Int
  spec
    requires C[n] > 0
    ensures C[result] ≥ C[n]
  ← n + C[n]
go(n) : Int → Int ← sure(n) + sure(n + 1)",
        "Int",
        false,
    ),
    (
        "contract in a task",
        "use std.task as task
sure(n) : Int → Int
  spec
    requires n > 0
    ensures result > 5
  ← n + C[n]
run(n, unit) ←
  a ← task.spawn(unit ↦ sure(n), [])
  b ← task.spawn(unit ↦ sure(n - 1), [])
  (task.join(a), task.join(b))
go(n) : Int → (Option Int, Option Int) ← task.scope(run(n))",
        "(Option Int, Option Int)",
        true,
    ),
    (
        "file",
        r#"use std.fs as fs
inside(n, file) ←
  part ← fs.readUpTo(4, file)?
  a ← C[length(part) + n]
  rest ← fs.readUpTo(80, file)?
  Ok(a + C[length(rest)])
go(n) : Int → Result Int IOError ← fs.withFile("data", ReadOnly, file ↦ inside(n, file))"#,
        "Result Int IOError",
        true,
    ),
    (
        "file in a task",
        r#"use std.fs as fs
use std.task as task
inside(n, file) ←
  part ← fs.readUpTo(4, file)?
  Ok(C[length(part) + n] + C[n])
run(n, unit) ←
  a ← task.spawn(unit ↦ fs.withFile("data", ReadOnly, file ↦ inside(n, file)), ["fs.read"])
  (task.join(a), C[n + 1])
go(n) : Int → (Option (Result Int IOError), Int) ← task.scope(run(n))"#,
        "(Option (Result Int IOError), Int)",
        true,
    ),
    ("recursion", "type Tree ← Leaf(Int) | Node(Tree, Tree)
treeSum(t) : Tree → Int ←
  match t
    Leaf(x) → C[x]
    Node(a, b) → treeSum(a) + quotient(treeSum(b), 7) + C[1]
go(n) : Int → Int ← treeSum(Node(Leaf(n), Node(Leaf(2), Leaf(n))))", "Int", false),
];

/// Native builds refuse these for reasons of their own. Move a row to the other
/// table when they do not.
const REFUSED: &[Construct] = &[
    ("stream of a file", r#"use std.fs as fs
go(n) : Int → Result (Seq Int) IOError ← fs.streamFile(3, "data") → mapStream(bytes ↦ Ok(C[length(bytes) + n] - C[n])) → takeUpTo(3)"#, "Result (Seq Int) IOError", true),
    ("unfolded stream", "next(n, i) ← if i < 3 then Ok(Some((C[i + n], i + 1))) else Ok(None())
go(n) : Int → Result (Seq Int) String ← unfoldStream(next(n), 0) → mapStream(x ↦ Ok(C[x])) → takeUpTo(2)", "Result (Seq Int) String", false),
];

/// How `main` passes the number on, so that slot 0 is a number, a sequence or a
/// text: the text and the input. Tasks capture the parameter of `go`.
const ENTRIES: [(&str, &str); 3] = [
    ("main(n) : Int → RESULT ← go(n)", "[N]"),
    (
        "main(xs, n) : Seq Int × Int → (RESULT, Seq Int) ← (go(n + length(xs)), xs)",
        "[[4,5],N]",
    ),
    (
        "main(s, n) : String × Int → (RESULT, String) ← (go(n), s)",
        "[\"ab\",N]",
    ),
];

const ARGUMENTS: [i64; 5] = [
    3,
    1,
    -20,
    139_737_000_000_000_000,
    9_223_372_036_854_775_000,
];

fn work(value: &str, terms: usize) -> String {
    let terms = (1..=terms).map(|n| format!("{n} * ({value} + {n})"));
    terms.collect::<Vec<_>>().join(" + ")
}

/// Write the helper's call in place of each `C[..]`.
fn calls(text: &str, call: &str) -> String {
    let mut parts = text.split("C[");
    let mut out = String::from(parts.next().unwrap());
    for part in parts {
        let (argument, rest) = part.split_once(']').unwrap();
        out += &call.replace("{}", argument);
        out += rest;
    }
    out
}

/// The program of a cell. Imports come first.
fn cell(construct: &Construct, helper: usize, entry: usize) -> String {
    let (_, body, result, _) = construct;
    let (_, helper, call) = HELPERS[helper];
    let (uses, body): (Vec<_>, Vec<_>) = body.lines().partition(|line| line.starts_with("use "));
    let entry = ENTRIES[entry].0.replace("RESULT", result);
    format!(
        "use std.seq as seq\n{}\n{}\n{}\n{entry}\n",
        uses.join("\n"),
        helper.replace("WORK", &work("x", 11)),
        calls(&body.join("\n"), call),
    )
}

/// Run every check, and report all that fail.
fn all<T: Sync>(items: &[T], name: impl Fn(&T) -> String + Sync, check: impl Fn(&T) + Sync) {
    let failed = Mutex::new(vec![]);
    each(items, |item| {
        let run = std::panic::AssertUnwindSafe(|| check(item));
        if std::panic::catch_unwind(run).is_err() {
            failed.lock().unwrap().push(name(item));
        }
    });
    let failed = failed.into_inner().unwrap();
    assert!(failed.is_empty(), "{} failed: {failed:#?}", failed.len());
}

fn table(entries: Range<usize>, helpers: Range<usize>) {
    let packaged = Packaged::new();
    let files = tempfile::tempdir().unwrap();
    fs::write(files.path().join("data"), "some text\n").unwrap();
    let grants = [
        format!("--fs-root={}", files.path().display()),
        "--read=data".into(),
    ];
    let clocks = ["--clock-wall", "--clock-monotonic", "--timer"].map(String::from);
    let mut cells = vec![];
    for entry in entries {
        for helper in helpers.clone() {
            for (at, construct) in CONSTRUCTS.iter().chain(REFUSED).enumerate() {
                cells.push((construct, helper, entry, at >= CONSTRUCTS.len()));
            }
        }
    }
    let name = |&(construct, helper, entry, _): &(&Construct, usize, usize, bool)| {
        format!("{} {} {entry}", construct.0, HELPERS[helper].0).replace(' ', "_")
    };
    all(&cells, name, |item| {
        let &(construct, helper, entry, refused) = item;
        let name = name(item);
        let mut program = packaged.program(&name, &cell(construct, helper, entry));
        program.stock = false;
        program.effects = construct.3;
        if construct.1.contains("std.fs") {
            program.grants = &grants;
        } else if construct.1.contains("std.time") {
            program.grants = &clocks;
        }
        if refused {
            for backend in packaged::backends() {
                let (built, _) = packaged.build(&program, backend);
                assert_eq!(built.status.code(), Some(1), "{name} {backend}: {built:?}");
            }
            return;
        }
        let inputs = ARGUMENTS.map(|n| ENTRIES[entry].1.replace('N', &n.to_string()));
        let inputs: Vec<_> = inputs.iter().map(|input| ("", input.as_str())).collect();
        let runs = packaged.compare(&program, &inputs);
        assert!(runs.iter().any(|run| run.status.success()), "{name}");
    });
}

/// The helper that failed in most of them (bn-1eq9b).
#[test]
fn shared_bodies_in_every_construct() {
    table(0..1, 1..2);
}

#[test]
#[ignore = "every helper and entry in every construct; takes minutes"]
fn every_shared_body_in_every_construct() {
    table(0..ENTRIES.len(), 0..HELPERS.len());
}

/// SplitMix64, so that the programs are the same on every machine.
struct Random(u64);

impl Random {
    fn below(&mut self, count: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut x = self.0;
        x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((x ^ (x >> 31)) % count as u64) as usize
    }

    fn pick<T: Clone>(&mut self, all: &[T]) -> T {
        all[self.below(all.len())].clone()
    }

    fn chance(&mut self, percent: usize) -> bool {
        self.below(100) < percent
    }

    /// A number from these names. Calls, divisions and indexes can fail.
    fn number(&mut self, names: &[String], depth: usize) -> String {
        if depth == 0 || self.chance(35) {
            return if self.chance(60) {
                self.pick(names)
            } else {
                self.pick(&["0", "1", "2", "3", "7", "34"]).into()
            };
        }
        let (a, b) = (self.number(names, depth - 1), self.number(names, depth - 1));
        match self.below(6) {
            0 => format!("(part({a}, {b}) + part({b}, {}))", self.pick(names)),
            1 | 2 => format!("({a} {} {b})", self.pick(&["+", "-", "*"])),
            3 => format!("quotient({a}, {b})"),
            _ => format!("(if {} then {a} else {b})", self.truth(names, depth - 1)),
        }
    }

    fn truth(&mut self, names: &[String], depth: usize) -> String {
        let (a, b) = (self.number(names, depth), self.number(names, depth));
        format!("({a} {} {b})", self.pick(&["<", "=", "≠", "≥"]))
    }

    /// A loop over a sequence that gives another one.
    fn step(&mut self, from: &str, names: &[String]) -> String {
        let with = |name: &str| [&[name.to_string()], names].concat();
        match self.below(5) {
            0 | 1 => format!("map(x ↦ {}, {from})", self.number(&with("x"), 2)),
            2 => {
                let names = [with("x"), vec!["t".into()]].concat();
                format!("scan((t, x) ↦ {}, 1, {from})", self.number(&names, 2))
            }
            3 => format!("filter(x ↦ {}, {from})", self.truth(&with("x"), 1)),
            _ => format!("map(x ↦ x + {}, {from})", self.below(9)),
        }
    }

    /// `edge` is a helper with loops at its start, its end, both or around all
    /// of its work, so that they can join those of `inside`, which calls it.
    fn helpers(&mut self) -> String {
        let terms = self.pick(&[6, 8, 11]);
        let last = self.pick(&["quotient(y, x)", "x + y", "if x > y then y else x * y"]);
        let mut text = format!(
            "part(x, d) : Int × Int → Int ←\n  y ← {}\n  {last}\n",
            work("d", terms)
        );
        let kind = self.below(4);
        let gives = if kind == 0 { "Int" } else { "Seq Int" };
        let typed = self.chance(50);
        let types = format!(" : Seq Int × Int → {gives}");
        writeln!(text, "edge(vs, d){} ←", if typed { &types } else { "" }).unwrap();
        let d = ["d".to_string()];
        if kind == 3 {
            writeln!(text, "  map(v ↦ v + {}, vs)", work("v", terms)).unwrap();
        } else {
            let first = if kind == 1 {
                "map(v ↦ v * d, [d, 1])".into()
            } else {
                self.step("vs", &d)
            };
            writeln!(text, "  a ← {first}").unwrap();
            text += "  t ← fold((t, v) ↦ t + v, 0, a)\n";
            writeln!(text, "  y ← {}", work("d", terms)).unwrap();
            if kind == 0 {
                text += "  t + y\n";
            } else {
                let step = self.step("vs", &d);
                writeln!(text, "  b ← {step}\n  map(v ↦ v + y + t, b)").unwrap();
            }
        }
        text += "inside(xs, k) : Seq Int × Int → Seq Int ←\n";
        let names = ["k".to_string(), "length(xs)".into()];
        let mut lists = vec!["xs".to_string()];
        for at in 0..2 + self.below(4) {
            let from = self.pick(&lists);
            let step = self.step(&from, &names);
            writeln!(text, "  s{at} ← {step}").unwrap();
            lists.push(format!("s{at}"));
        }
        let mut shown = vec![];
        for at in 0..2 + self.below(2) {
            let (from, d) = (self.pick(&lists), self.pick(&["k", "2"]));
            writeln!(text, "  p{at} ← map(x ↦ x + {at}, {from})").unwrap();
            writeln!(text, "  e{at} ← edge(p{at}, {d})").unwrap();
            // Nothing reads some of the results.
            if self.chance(75) {
                shown.push(if kind == 0 {
                    format!("[e{at}]")
                } else {
                    format!("e{at}")
                });
            }
        }
        shown.push(self.pick(&lists));
        writeln!(text, "  seq.concat([{}])", shown.join(", ")).unwrap();
        text
    }

    fn effect(&mut self) -> &'static str {
        self.pick(&["  _ ← task.yield()\n", "  _ ← print(f\"at {k}\")\n", ""])
    }

    fn call(&mut self) -> &'static str {
        self.pick(&[
            "inside(xs, k)",
            "inside(xs, k + 1)",
            "inside(map(x ↦ x, xs), k)",
            "inside(seq.append(xs, [1]), 2)",
        ])
    }

    /// The helpers inside tasks, groups and contracts, next to prints, and
    /// whether `main` takes only a number.
    fn program(&mut self) -> (String, bool) {
        let mut text = String::from(
            "use std.seq as seq\nuse std.task as task\nuse std.io (printOrFail as print)\n",
        );
        text += &self.helpers();
        let (a, b, c) = (self.effect(), self.effect(), self.effect());
        let (one, two) = (self.call(), self.call());
        let sure = self.chance(50);
        if sure {
            let (least, call) = (self.pick(&[0, 0, 1]), self.call());
            write!(
                text,
                "sure(xs, k) : Seq Int × Int → Seq Int
  spec
    requires length(inside(xs, k + 1)) ≥ 0
    ensures length(result) ≥ {least}
  ← {call}
"
            )
            .unwrap();
        }
        let one = if sure { "sure(xs, k)" } else { one };
        write!(
            text,
            "child(xs, k, unit) ←\n{a}  a ← {one}\n{b}  b ← {two}\n{c}  (a, length(b))\n"
        )
        .unwrap();
        let (a, b, one, two) = (self.effect(), self.effect(), self.call(), self.call());
        write!(
            text,
            "one(xs, k) ←\n{a}  a ← {one}\n{b}  length(a) + length({two})\n"
        )
        .unwrap();
        let (mut starts, mut ends) = (String::new(), String::new());
        let (mut names, mut types) = (vec![], vec![]);
        for at in 0..1 + self.below(3) {
            let call = self.call();
            let rights = "[\"io.stdout\"]";
            let (start, end, kind) = match self.below(6) {
                0 | 1 => (
                    format!("task.spawn(child(xs, k + {at}), {rights})"),
                    format!("task.join(h{at})"),
                    "Option (Seq Int, Int)",
                ),
                2 => (
                    format!("task.spawn(unit ↦ task.scope(child(xs, k)), {rights})"),
                    format!("task.join(h{at})"),
                    "Option (Seq Int, Int)",
                ),
                3 => (
                    format!(
                        "task.mapConcurrent({}, one(xs), [k, 1, 2], {rights})",
                        1 + at
                    ),
                    format!("h{at}"),
                    "Seq Int",
                ),
                4 => (
                    format!("task.both(unit ↦ {call}, unit ↦ one(xs, k), {rights})"),
                    format!("h{at}"),
                    "(Seq Int, Int)",
                ),
                _ => (call.into(), format!("h{at}"), "Seq Int"),
            };
            writeln!(starts, "  h{at} ← {start}").unwrap();
            writeln!(ends, "  j{at} ← {end}\n  _ ← print(f\"joined {at}\")").unwrap();
            names.push(format!("j{at}"));
            types.push(kind);
        }
        let tuple = |items: String, count| {
            if count > 1 {
                format!("({items})")
            } else {
                items
            }
        };
        let names = tuple(names.join(", "), names.len());
        let types = tuple(types.join(", "), types.len());
        write!(
            text,
            "run(xs, k, unit) ←\n{starts}{ends}  {names}
go(xs, k) : Seq Int × Int → {types} ← task.scope(run(xs, k))
"
        )
        .unwrap();
        let number = self.chance(50);
        text += &if number {
            format!("main(n) : Int → {types} ← go(seq.range(0, n), n)\n")
        } else {
            format!("main(xs, k) : Seq Int × Int → {types} ← go(xs, k)\n")
        };
        (text, number)
    }
}

fn generated(seeds: Range<u64>) {
    const INPUTS: [&str; 6] = [
        "[[],1]",
        "[[1],0]",
        "[[2,1],2]",
        "[[1,2,3,34,7],1]",
        "[[5,-1,0,2],3]",
        "[[1,4611686018427387904,3],-1]",
    ];
    const NUMBERS: [&str; 6] = ["0", "1", "2", "3", "5", "-1"];
    let packaged = Packaged::new();
    let succeeded = AtomicUsize::new(0);
    let seeds: Vec<_> = seeds.collect();
    all(
        &seeds,
        |seed| format!("SEEDS={seed}..{}", seed + 1),
        |&seed| {
            let (text, number) = Random(seed).program();
            let inputs = if number { NUMBERS } else { INPUTS };
            let name = format!("seed{seed}");
            let mut program = packaged.program(&name, &text);
            program.stock = false;
            program.effects = true;
            let runs = packaged.compare(&program, &inputs.map(|input| ("", input)));
            let good = runs.iter().any(|run| run.status.success());
            succeeded.fetch_add(usize::from(good), Ordering::Relaxed);
        },
    );
    let succeeded = succeeded.into_inner();
    assert!(
        succeeded * 2 >= seeds.len(),
        "{succeeded} programs have a result"
    );
}

#[test]
fn generated_tasks_match() {
    generated(0..12);
}

#[test]
#[ignore = "more programs; SEEDS=100..500 selects others"]
fn more_generated_tasks_match() {
    let seeds = std::env::var("SEEDS").unwrap_or("12..212".into());
    let (from, to) = seeds.split_once("..").expect("SEEDS=FROM..TO");
    generated(from.parse().unwrap()..to.parse().unwrap());
}
