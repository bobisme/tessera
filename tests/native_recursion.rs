//! Functions that call themselves, in packaged native programs (bn-592ew).
#![cfg(all(
    feature = "native-cranelift",
    target_os = "linux",
    target_env = "gnu",
    target_arch = "x86_64"
))]

#[path = "support/packaged.rs"]
mod packaged;

use packaged::{Packaged, Program, backends, call, diagnostic, each, start, text};
use std::{
    io::Read,
    path::Path,
    process::{Command, Output},
};

/// `(name, source, inputs, runs that succeed)`
type Case = (&'static str, &'static str, &'static [&'static str], usize);

const TOTAL: &str = "total(ts: Seq Int) → Int ← match ts
  [] → 0
  [x, ..rest] → x + total(rest)
";

/// The Rust backend compiles no recursion.
fn recursive<'a>(packaged: &Packaged, name: &'a str, source: &str) -> Program<'a> {
    let mut program = packaged.program(name, source);
    program.stock = false;
    program
}

fn matches(cases: &[Case]) {
    let packaged = Packaged::new();
    each(cases, |&(name, source, inputs, succeed)| {
        let program = recursive(&packaged, name, source);
        let cases: Vec<_> = inputs.iter().map(|input| ("", *input)).collect();
        let runs = packaged.compare(&program, &cases);
        let succeeded = runs.iter().filter(|run| run.status.success()).count();
        assert_eq!(succeeded, succeed, "{name}: {runs:?}");
    });
}

#[test]
fn lists_and_texts() {
    matches(&[
        (
            "sum-and-join",
            r#"total(ts: Seq Int) → Int ← match ts
  [] → 0
  [x, ..rest] → x + total(rest)
join(ts: Seq String) → String ← match ts
  [] → "."
  [a, ..rest] → f"{a},{join(rest)}"
main(ns: Seq Int, ts: Seq String) → (Int, String, Seq Int) ← (total(ns), join(ts), map(n ↦ total([n, ..ns]), ns))
"#,
            &[
                r#"[[1,2,3],["a","é",""]]"#,
                "[[],[]]",
                r#"[[9223372036854775807,1],[]]"#,
            ],
            2,
        ),
        (
            "main-calls-itself",
            "main(xs: Seq Int) → Int ← match xs\n  [] → 0\n  [x, ..rest] → quotient(10, x) + main(rest)\n",
            &["[[4,5]]", "[[]]", "[[4,0,5]]"],
            2,
        ),
        (
            // The table is only passed on, and the text grows.
            "table-and-accumulator",
            r#"pick(ks: Seq Int, table: Seq String, out: String) → (String, Int) ← match ks
  [] → (out, length(table))
  [k, ..rest] → pick(rest, table, f"{out}{table[k]}")
main(ks: Seq Int, table: Seq String) → ((String, Int), Seq String) ← (pick(ks, table, "<"), table)
"#,
            &[
                r#"[[0,1,1,0],["a","bb"]]"#,
                r#"[[],[]]"#,
                r#"[[0,2],["a","bb"]]"#,
            ],
            2,
        ),
        (
            // The argument is read after the inner call.
            "read-again",
            "tails(ts: Seq String) → Seq String ← match ts
  [] → []
  [x, ..rest] →
    inner ← tails(rest)
    [f\"{x}{length(ts)}\", ..inner, ts[0]]
main(ts: Seq String) → Seq String ← tails(ts)\n",
            &[r#"[["a","b","c"]]"#, "[[]]"],
            2,
        ),
        (
            "two-lists",
            "f(a: Seq Int, b: Seq Int, k: Int) → Int ← match (a, b)
  ([], _) → k
  ([x, ..rest], []) → f(rest, [1, 2], k + x)
  (_, [_, ..rest]) → f(a, rest, k × 2 - 1)
main(a: Seq Int) → Int ← f(a, a, 1)\n",
            &["[[4,5,6]]", "[[]]"],
            2,
        ),
        (
            "early-error",
            r#"count(ts: Seq String) → Result (Int, Option String) String ← match ts
  [] → Ok((0, None()))
  [a, ..rest] →
    got ← count(rest)?
    if a = "x" then Err(f"bad {got.0}") else Ok((got.0 + 1, Some(a)))
main(ts: Seq String) → Result (Int, Option String) String ← count(ts)
"#,
            &[r#"[["a","b"]]"#, r#"[["a","x","b"]]"#],
            1,
        ),
        (
            // A constant leaves out the only inner call.
            "no-call-left",
            "f(ts: Seq Int) → Int ← match ts\n  [_, ..rest] → if true then length(rest) else f(rest)\n  _ → 7\nmain(ts: Seq Int) → Int ← f(ts)\n",
            &["[[1,2]]", "[[]]"],
            2,
        ),
    ]);
}

/// A failure names its own line and the call from outside, not those between.
#[test]
fn failures_name_the_outermost_call() {
    let packaged = Packaged::new();
    let source = "inverse(ts: Seq Int) → Int
  spec
    requires length(ts) ≠ 1
  ← match ts
    [] → 0
    [x, ..rest] → part(x) + inverse(rest)
part(x: Int) → Int ← 1 + tenth(x)
tenth(x: Int) → Int ← quotient(10, x)
twice(ts: Seq Int) → Int ← inverse(ts) + inverse([5, 5, ..ts])
main(ts: Seq Int) → Int ← twice(ts)\n";
    let program = recursive(&packaged, "places", source);
    let inputs = [("", "[[0,1]]"), ("", "[[1,2]]")];
    let runs = packaged.compare(&program, &inputs);
    let expected = [(8, "division by zero"), (3, "precondition was false")];
    for (run, (line, message)) in runs.iter().zip(expected) {
        let failure = diagnostic(run);
        assert_eq!(failure["message"], message, "{failure}");
        assert_eq!(failure["declaration"]["line"], line, "{failure}");
        assert_eq!(failure["call"]["line"], 9, "{failure}");
    }
}

/// Run with a limit of `ulimit`, in KiB.
fn with_limit(limit: &str, program: &Path, input: &str) -> Output {
    let mut command = Command::new("sh");
    command
        .args(["-c", &format!("ulimit {limit} && exec \"$0\" --json -")])
        .arg(program);
    call(&mut command, input)
}

/// The depth is that of the interpreter, whatever the stack of the process or
/// of a task holds. Every list on the way would need 400 MB of numbers or 1 GB
/// of texts, so a function gives its own back before the inner call.
#[test]
fn the_limit_is_the_depth_and_not_a_stack() {
    let packaged = Packaged::new();
    let numbers = format!("use std.seq (range)\n{TOTAL}main(n: Int) → Int ← total(range(0, n))\n");
    let texts = r#"use std.seq (range)
up(ts: Seq String) → Seq String ← match ts
  [] → []
  [x, ..rest] → [f"{x}!", ..up(rest)]
main(n: Int) → Int ← length(up(map(i ↦ f"{i}", range(0, n))))
"#;
    let tasks = format!(
        "use std.seq (range)\nuse std.task as task\n{TOTAL}work(n, unit) ←
  a ← task.spawn(unit ↦ total(range(0, n)), [])
  _ ← task.yield()
  b ← task.spawn(unit ↦ total(range(0, 7)), [])
  (task.join(a), task.join(b))
main(n: Int) → (Option Int, Option Int) ← task.scope(work(n))\n"
    );
    each(
        &[
            ("numbers", numbers.as_str()),
            ("texts", texts),
            ("tasks", tasks.as_str()),
        ],
        |&(name, source)| {
            let program = recursive(&packaged, name, source);
            let runs = packaged.compare(&program, &[("", "9999"), ("", "10000"), ("", "10001")]);
            assert!(runs[0].status.success(), "{name}: {:?}", runs[0]);
            for run in &runs[1..] {
                let failure = diagnostic(run);
                let message = failure["message"].as_str().unwrap();
                assert!(message.contains("more than 10000 deep"), "{failure}");
                assert_eq!(failure["counts"]["observed"], 10_001, "{failure}");
            }
            for backend in backends() {
                let binary = packaged.dir.path().join(format!("{name}-{backend}"));
                let small = with_limit("-s 256", &binary, "9999");
                assert_eq!(text(&small.stdout), text(&runs[0].stdout), "{small:?}");
                let little = with_limit("-v 600000", &binary, "9999");
                assert_eq!(text(&little.stdout), text(&runs[0].stdout), "{little:?}");
                // Without room for the stack, nothing starts.
                let none = with_limit("-v 200000", &binary, "3");
                let failure = diagnostic(&none);
                assert_eq!(failure["class"], "resource_limit", "{failure}");
                let message = failure["message"].as_str().unwrap();
                assert!(
                    message.starts_with("no stack for deeper calls"),
                    "{failure}"
                );
            }
        },
    );
}

/// A task that comes back from the stack for recursion still has its own, with
/// its own check, and signals find both.
#[test]
fn effects_around_recursion() {
    let packaged = Packaged::new();
    let source = format!(
        "use std.io (printOrFail)\nuse std.task as task\n{TOTAL}part(ts, name, unit) ←
  printOrFail(f\"{{name}} {{total(ts)}}\")
  _ ← task.yield()
  printOrFail(f\"{{name}} {{total([1, ..ts])}}\")
work(ts, unit) ←
  _ ← task.spawn(part(ts, \"a\"), [\"io.stdout\"])
  _ ← task.spawn(part(ts, \"b\"), [\"io.stdout\"])
  total(ts)
main(ts: Seq Int) → Int ← task.scope(work(ts))\n"
    );
    let mut program = recursive(&packaged, "effects", &source);
    program.effects = true;
    let runs = packaged.compare(
        &program,
        &[("", "[[1,2,3]]"), ("", "[[9223372036854775807,1]]")],
    );
    assert!(
        text(&runs[0].stdout).ends_with("b 7\na 7\n⟨result: 6⟩\n"),
        "{runs:?}"
    );
    assert!(!runs[1].status.success(), "{runs:?}");

    let source = "use std.io (printOrFail)
use std.task as task
paths(ts: Seq Int) → Int ← match ts
  [] → 1
  [_, ..rest] → paths(rest) + paths(rest)
hold(ts, x) ←
  printOrFail(\"held\")
  paths(ts)
main(ts: Seq Int) → Int ← task.bracket(1, hold(ts), (x, ended) ↦ printOrFail(\"released\"))\n";
    let mut program = recursive(&packaged, "signal", source);
    program.effects = true;
    for backend in backends() {
        let (built, binary) = packaged.build(&program, backend);
        assert!(built.status.success(), "{built:?}");
        let mut command = Command::new(&binary);
        command.args(["--stdout", "-"]);
        let mut child = start(&mut command);
        let mut input = child.stdin.take().unwrap();
        std::io::Write::write_all(&mut input, format!("[{:?}]", [0; 24]).as_bytes()).unwrap();
        drop(input);
        let mut held = [0; 5];
        child
            .stdout
            .as_mut()
            .unwrap()
            .read_exact(&mut held)
            .unwrap();
        assert_eq!(&held, b"held\n");
        unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
        let output = child.wait_with_output().unwrap();
        // Nothing in the recursion waits, so the program ends as in `tessera run`,
        // which looks at a request to stop only where it waits.
        assert_eq!(
            text(&output.stdout),
            "released\n⟨result: 16777216⟩\n",
            "{output:?}"
        );
        assert!(output.status.success(), "{output:?}");
    }
}

#[test]
fn the_rest_is_refused_by_name() {
    let packaged = Packaged::new();
    for (name, source, why) in [
        (
            "mutual",
            "even(ts: Seq Int) → Bool ← match ts\n  [] → true\n  [_, ..rest] → odd(rest)\nodd(ts: Seq Int) → Bool ← match ts\n  [] → false\n  [_, ..rest] → even(rest)\nmain(ts: Seq Int) → Bool ← even(ts)\n",
            "do not support a recursive function that calls another one yet (bn-592ew)",
        ),
        (
            "type",
            "type Tree ← Leaf(Int) | Node(Seq Tree)\ntotal(t: Tree) → Int ← match t\n  Leaf(n) → n\n  Node(ts) → sum(map(total, ts))\nmain(n: Int) → Int ← total(Node([Leaf(n)]))\n",
            "do not support the type Tree in the signature of 'total', which calls itself, yet (bn-592ew)",
        ),
        (
            "length",
            "last(xs) : Seq (Vec Int _) → Vec Int 2 ← match xs\n  [x] → x\n  [_, ..rest] → last(rest)\n  [] → [0, 0]\nmain(xs) : Seq (Vec Int _) → Vec Int 2 ← last(xs)\n",
            "in the signature of 'last', which calls itself, yet (bn-592ew)",
        ),
        (
            "loop",
            "f(ts: Seq Int) → Int ← match ts\n  [] → 1\n  [x, ..rest] → sum(map(k ↦ k × f(rest), [x, 2]))\nmain(ts: Seq Int) → Int ← f(ts)\n",
            "do not support 'f' yet, which calls itself inside a loop (bn-592ew)",
        ),
        (
            "contract",
            "len(ts: Seq Int) → Int ← match ts\n  [] → 0\n  [_, ..rest] → 1 + len(rest)\ng(ts: Seq Int) → Int\n  spec\n    requires len(ts) > 1\n  ← ts[1]\nmain(ts: Seq Int) → Int ← g(ts)\n",
            "cannot call a recursive function in a contract yet (bn-592ew)",
        ),
    ] {
        let program = recursive(&packaged, name, source);
        let (built, _) = packaged.build(&program, "cranelift");
        let failure = diagnostic(&built);
        assert_eq!(failure["class"], "unsupported_target", "{failure}");
        assert_eq!(failure["operation"], "recursive call", "{failure}");
        let message = failure["message"].as_str().unwrap();
        assert!(message.contains(why), "{failure}");
        assert!(failure["declaration"]["line"].is_u64(), "{failure}");
    }
}
