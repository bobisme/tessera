//! `withFile` in the body and the release of a bracket, and beside tasks, in
//! packaged builds, against `tessera run` on one clock.
#![cfg(all(
    feature = "native-cranelift",
    target_os = "linux",
    target_env = "gnu",
    target_arch = "x86_64"
))]

#[path = "support/same_clock.rs"]
mod same_clock;

use same_clock::{
    GRANTS, STILL, Shipped,
    packaged::{self, Packaged},
};
use serde_json::json;
use std::{
    fmt::Write as _,
    fs,
    os::unix::process::ExitStatusExt,
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::atomic::{AtomicUsize, Ordering::Relaxed},
};

const HEAD: &str = r#"use std.fs as fs
use std.task as task
use std.task (Failed, Cancelled, Stopped)
use std.time as clock
use std.io (printOrFail as print)
pause(n) : Int → Unit ← clock.sleep(clock.milliseconds(n))
how(o) ←
  match o
    Ok(_) → "ok"
    Err(Failed) → "failed"
    Err(Cancelled) → "cancelled"
got(r) : Result Bytes IOError → String ←
  match r
    Ok(b) → f"{length(b)}"
    Err(e) → f"{e}"
pulled(r) : Result (Seq Bytes) IOError → String ←
  match r
    Ok(b) → f"{length(b)} chunks"
    Err(e) → f"{e}"
"#;
const TASK: &str = r#"run(unit) ←
  c ← task.spawn(child, RI)
  _ ← task.yield()
  _ ← task.cancel(c)
  _ ← print("cancelled it")
  r ← task.join(c)
  _ ← print("joined")
  r
main() : () → Option Int ← task.scope(run)
"#;
const RIGHTS: &str = r#"["io.stdout","time.timer","time.monotonic","fs.readFile","fs.read"]"#;

fn source(body: &str) -> String {
    format!("{HEAD}{body}")
        .replace("TASK\n", TASK)
        .replace("RI", RIGHTS)
}

/// Files that can be read or that are missing, and the options for them.
struct Files {
    root: PathBuf,
    flags: Vec<String>,
}

impl Files {
    fn new(packaged: &Packaged) -> Self {
        let root = packaged.dir.path().join("files");
        fs::create_dir(&root).unwrap();
        fs::write(root.join("a"), "hello").unwrap();
        fs::write(root.join("b"), "worlds").unwrap();
        let reads = ["a", "b", "none"].map(|name| format!("--read={name}"));
        let mut flags = GRANTS.map(str::to_owned).to_vec();
        flags.push(format!("--fs-root={}", root.display()));
        flags.extend(reads);
        Self { root, flags }
    }

    fn flags(&self) -> Vec<&str> {
        self.flags.iter().map(String::as_str).collect()
    }

    /// Run under `strace`. With `fail`, each close of a file fails after it took
    /// effect. Otherwise return each open, read and close, and what is printed
    /// between them.
    fn traced(
        &self,
        program: &Shipped,
        command: &[&str],
        input: &str,
        fail: bool,
        signals: &[i64],
    ) -> (Output, String) {
        let trace = program.source.with_extension("trace");
        let mut strace = packaged::limited(Path::new("/usr/bin/strace"));
        strace.args(["-f", "-qq", "-y", "-o"]).arg(&trace);
        program.set_clock(&mut strace);
        if !signals.is_empty() {
            let signals: Vec<_> = signals.iter().map(i64::to_string).collect();
            strace.env("FAKE_SIGNAL", signals.join(" "));
        }
        if fail {
            for name in ["a", "b"] {
                strace.arg("-P").arg(self.root.join(name));
            }
            strace.args(["-e", "trace=close", "-e", "inject=close:error=EIO"]);
        } else {
            strace.args(["-e", "trace=openat2,read,close,write"]);
        }
        strace.args(command).args(&self.flags);
        if fail {
            strace.arg("--json");
        }
        let output = packaged::call(&mut strace, input);
        assert_ne!(output.status.code(), Some(124), "no end: {strace:?}");
        (output, self.events(&trace))
    }

    fn events(&self, trace: &Path) -> String {
        let log = fs::read_to_string(trace).expect("this test requires strace");
        let root = format!("{}/", self.root.display());
        let events = log.lines().filter_map(|line| {
            let (call, rest) = line
                .split_once(char::is_whitespace)?
                .1
                .trim()
                .split_once('(')?;
            if call == "write" {
                return rest
                    .starts_with("1<")
                    .then(|| rest.split_once(", ").unwrap().1.to_owned());
            }
            let name = rest.rsplit_once(&root)?.1.split_once('>')?.0;
            let result = rest.rsplit_once(" = ")?.1;
            let result = if call == "openat2" { "" } else { result };
            // Before Linux 7.2 each file is opened by a handle first.
            (!result.starts_with("-1 EINVAL")).then(|| format!("{call} {name} {result}"))
        });
        events.collect::<Vec<_>>().join("\n")
    }

    /// Compare the order of all calls, and what is reported if closes fail.
    /// Return how many files closed.
    fn compare(&self, program: &Shipped, input: &str, signals: &[i64]) -> usize {
        let source = program.source.to_str().unwrap();
        let run = [env!("CARGO_BIN_EXE_tessera"), "run", source, "-"];
        let mut closed = 0;
        for fail in [false, true] {
            let (output, expected) = self.traced(program, &run, input, fail, signals);
            for (backend, binary) in &program.builds {
                let binary = [binary.to_str().unwrap()];
                let (seen, events) = self.traced(program, &binary, input, fail, signals);
                let at = format!("{source} {backend} {input} {fail} {signals:?}");
                let texts = |output: &Output| {
                    [&output.stdout, &output.stderr].map(|bytes| packaged::text(bytes).to_owned())
                };
                assert_eq!(texts(&seen), texts(&output), "{at}\n{events}");
                assert_eq!(seen.status.code(), output.status.code(), "{at}");
                assert_eq!(events, expected, "{at}");
                let [opened, now] = opened_and_closed(&events);
                // Without a bracket, a signal ends the process at once, as in `run`.
                let ends = fail || output.status.signal() == Some(libc::SIGTERM);
                assert!(ends || opened == now, "{at}\n{events}");
                closed = closed.max(now);
            }
        }
        closed
    }
}

fn opened_and_closed(events: &str) -> [usize; 2] {
    let count = |call: &str| {
        let calls = events.lines().filter(|event| event.starts_with(call));
        calls.count()
    };
    ["openat2 ", "close "].map(count)
}

#[test]
fn files_in_brackets_and_tasks_match_the_interpreter() {
    let packaged = Packaged::new();
    let files = Files::new(&packaged);
    let flags = files.flags();
    let cases = [
        (
            "tasks that own scopes in one withFile",
            r#"
kid(unit) ←
  _ ← pause(2)
  1
inner(name, f, unit) ←
  c ← task.spawn(kid, RI)
  b ← fs.readUpTo(1, f)?
  _ ← print(f"{name} {length(b)}")
  n ← getOr(task.join(c), 0)
  d ← fs.readUpTo(9, f)?
  _ ← print(f"{name} rest {length(d)}")
  Ok(length(d) + n)
one(name) ← getOr(fs.withFile(name, ReadOnly, f ↦ task.scope(inner(name, f))), 100)
main() : () → Seq Int ← task.mapConcurrent(2, one, ["a", "b"], RI)
"#,
        ),
        (
            "a file fails in a scope with a child",
            r#"
long(x) ←
  _ ← pause(20)
  x
kid(unit) : Unit → Int ← task.bracket(1, long, (x, o) ↦ print(f"release {how(o)}"))
bad(f) ←
  b ← fs.readUpTo(2, f)?
  Ok(quotient(length(b), 0))
run(unit) ←
  c ← task.spawn(kid, RI)
  _ ← task.yield()
  _ ← print("opens")
  n ← getOr(fs.withFile("a", ReadOnly, bad), 1)
  n + getOr(task.join(c), 0)
main() : () → Int ← task.scope(run)
"#,
        ),
        (
            "error of a child in a file, returned by main",
            r#"
kid(unit) : Unit → Result Int IOError ←
  b ← fs.tryReadBytes("none", 9)?
  Ok(length(b))
main() : () → Result Int IOError ← fs.withFile("a", ReadOnly, f ↦ task.both(kid, unit ↦ 1, RI).0)
"#,
        ),
        (
            "error of a grandchild in a file, returned by main",
            r#"
deep(unit) : Unit → Result Int IOError ←
  b ← fs.tryReadBytes("none", 9)?
  Ok(length(b))
kid(unit) : Unit → Result Int IOError ← task.both(deep, unit ↦ 1, RI).0
main() : () → Result Int IOError ← fs.withFile("a", ReadOnly, f ↦ task.both(kid, unit ↦ 1, RI).0)
"#,
        ),
        (
            "outer loan, body reads",
            r#"main() : () → Result Int IOError ← fs.withFile("a", ReadOnly, f ↦ Ok(task.bracket(1, x ↦ length(got(fs.readUpTo(2, f))), (x, o) ↦ print(f"release {how(o)}"))))
"#,
        ),
        (
            "outer loan, release reads",
            r#"main() : () → Result Int IOError ← fs.withFile("a", ReadOnly, f ↦ Ok(task.bracket(1, x ↦ length(got(fs.readUpTo(2, f))), (x, o) ↦ print(f"release {got(fs.readUpTo(9, f))}"))))
"#,
        ),
        (
            "outer loan, body fails",
            r#"main() : () → Result Int IOError ← fs.withFile("a", ReadOnly, f ↦ Ok(task.bracket(0, x ↦ quotient(length(got(fs.readUpTo(2, f))), x), (x, o) ↦ print(f"release {how(o)} {got(fs.readUpTo(9, f))}"))))
"#,
        ),
        (
            "withFile in body",
            r#"main() : () → Int ← task.bracket(1, x ↦ length(got(fs.withFile("a", ReadOnly, f ↦ fs.readUpTo(2, f)))), (x, o) ↦ print(f"release {how(o)}"))
"#,
        ),
        (
            "withFile in body, body fails in it",
            r#"bad(x, f) ←
  b ← fs.readUpTo(2, f)?
  Ok(quotient(length(b), x))
main() : () → Int ← task.bracket(0, x ↦ getOr(fs.withFile("a", ReadOnly, f ↦ bad(x, f)), 7), (x, o) ↦ print(f"release {how(o)}"))
"#,
        ),
        (
            "withFile in body, ? leaves it",
            r#"bad(x, f) ←
  b ← fs.readUpTo(2, f)?
  c ← fs.tryReadBytes("none", 9)?
  Ok(length(b) + length(c))
body(x) : Int → Result Int IOError ←
  n ← fs.withFile("a", ReadOnly, f ↦ bad(x, f))?
  Ok(n)
main() : () → Result Int IOError ← task.bracket(0, body, (x, o) ↦ print(f"release {how(o)}"))
"#,
        ),
        (
            "withFile in release",
            r#"main() : () → Int ← task.bracket(1, x ↦ x, (x, o) ↦ print(got(fs.withFile("a", ReadOnly, f ↦ fs.readUpTo(2, f)))))
"#,
        ),
        (
            "withFile in both, same function",
            r#"rd(x) ← got(fs.withFile("a", ReadOnly, f ↦ fs.readUpTo(x, f)))
main() : () → String ← task.bracket(1, x ↦ rd(x), (x, o) ↦ print(rd(x)))
"#,
        ),
        (
            "withFile around, body opens another",
            r#"main() : () → Result Int IOError ← fs.withFile("a", ReadOnly, f ↦ Ok(task.bracket(1, x ↦ length(got(fs.withFile("b", ReadOnly, g ↦ fs.readUpTo(3, f)))), (x, o) ↦ print(f"release {got(fs.readUpTo(9, f))}"))))
"#,
        ),
        (
            "nothing at the path in release",
            r#"main() : () → Int ← task.bracket(1, x ↦ x, (x, o) ↦ print(got(fs.withFile("none", ReadOnly, f ↦ fs.readUpTo(2, f)))))
"#,
        ),
        (
            "body fails, then release fails with a file open",
            r#"bad(f) ←
  b ← fs.readUpTo(2, f)?
  Ok(quotient(length(b), 0))
main() : () → Int ← task.bracket(1, x ↦ quotient(x, 0), (x, o) ↦ discard(fs.withFile("a", ReadOnly, bad)))
"#,
        ),
        (
            "child withFile, its own scope in it",
            r#"kid(unit) ←
  _ ← pause(5)
  _ ← print("grandchild")
  3
inner(f, unit) ←
  c ← task.spawn(kid, RI)
  b ← fs.readUpTo(2, f)?
  _ ← print("read")
  r ← task.join(c)
  d ← fs.readUpTo(9, f)?
  _ ← print(f"rest {length(d)}")
  Ok(length(b) + getOr(r, 0))
child(unit) : Unit → Int ← getOr(fs.withFile("a", ReadOnly, f ↦ task.scope(inner(f))), 9)
TASK
"#,
        ),
        (
            "child bracket in withFile, body in scope, cancelled",
            r#"inner(unit) ←
  _ ← print("body")
  _ ← pause(20)
  1
child(unit) : Unit → Int ← getOr(fs.withFile("a", ReadOnly, f ↦ Ok(task.bracket(1, x ↦ task.scope(inner), (x, o) ↦ print(f"release {how(o)} {got(fs.readUpTo(2, f))}")))), 9)
TASK
"#,
        ),
        (
            "error of a sibling while a file is open, returned by main",
            r#"kid(unit) : Unit → Result Int IOError ←
  b ← fs.tryReadBytes("none", 9)?
  Ok(length(b))
rd(f) ←
  _ ← task.yield()
  b ← fs.readUpTo(2, f)?
  Ok(length(b))
run(unit) ←
  c ← task.spawn(kid, RI)
  _ ← discard(fs.withFile("a", ReadOnly, rd))
  getOr(task.join(c), Ok(1))
main() : () → Result Int IOError ← task.scope(run)
"#,
        ),
        (
            "denied file in a child",
            r#"kid(unit) ← fs.withFile("a", ReadOnly, f ↦ fs.readUpTo(2, f))
main() : () → Result Bytes IOError ← task.both(kid, unit ↦ 1, ["io.stdout"]).0
"#,
        ),
        (
            "scope in withFile, owner reads",
            r#"kid(unit) ←
  _ ← print("child")
  3
inner(f, unit) ←
  c ← task.spawn(kid, RI)
  b ← fs.readUpTo(2, f)?
  r ← task.join(c)
  d ← fs.readUpTo(2, f)?
  Ok(length(b) + getOr(r, 0) + length(d))
main() : () → Result Int IOError ← fs.withFile("a", ReadOnly, f ↦ task.scope(inner(f)))
"#,
        ),
        (
            "scope in withFile, child fails",
            r#"kid(unit) ←
  _ ← print("child")
  quotient(1, 0)
inner(f, unit) ←
  c ← task.spawn(kid, RI)
  b ← fs.readUpTo(2, f)?
  r ← task.join(c)
  Ok(length(b) + getOr(r, 0))
main() : () → Result Int IOError ← fs.withFile("a", ReadOnly, f ↦ task.scope(inner(f)))
"#,
        ),
        (
            "child fails with a file open",
            r#"bad(f) ←
  b ← fs.readUpTo(2, f)?
  Ok(quotient(length(b), 0))
kid(unit) ← getOr(fs.withFile("a", ReadOnly, bad), 1)
main() : () → (Int, Int) ← task.both(kid, unit ↦ 1, RI)
"#,
        ),
        (
            "child without the right",
            r#"kid(unit) ← got(fs.withFile("a", ReadOnly, f ↦ fs.readUpTo(2, f)))
main() : () → (String, Int) ← task.both(kid, unit ↦ 1, ["io.stdout"])
"#,
        ),
        (
            "files in serve next and work",
            r#"nx(unit) ←
  _ ← pause(1)
  length(got(fs.withFile("a", ReadOnly, f ↦ fs.readUpTo(2, f))))
wk(i) ←
  _ ← print(f"work {i}")
  _ ← discard(fs.withFile("b", ReadOnly, f ↦ fs.readUpTo(2, f)))
  task.requestStop()
main() : () → Unit ← task.serve(nx, wk, r ↦ print("shutdown"))
"#,
        ),
        (
            "loan in serve",
            r#"nx(f, unit) ←
  _ ← pause(1)
  length(got(fs.readUpTo(2, f)))
wk(f, i) ←
  _ ← print(f"work {i} {got(fs.readUpTo(1, f))}")
  task.requestStop()
main() : () → Result Unit IOError ← fs.withFile("a", ReadOnly, f ↦ Ok(task.serve(nx(f), wk(f), r ↦ print("shutdown"))))
"#,
        ),
    ];
    packaged::each(&cases, |(name, body)| {
        let name = name.replace(|c: char| !c.is_alphanumeric(), "-");
        let program = Shipped::native(&packaged, &name, &source(body));
        program.compare(STILL, "[]", &flags);
        program.compare(STILL, "[]", &[&flags[..], &["--json"]].concat());
        let opens = !["nothing-at-the", "denied-file", "child-without-the-right"]
            .iter()
            .any(|denied| name.starts_with(denied));
        assert!(files.compare(&program, "[]", &[]) > 0 || !opens, "{name}");
    });
}

/// A child would let others run while it holds a file, which `run` does not.
#[test]
fn a_child_does_not_wait_inside_its_own_file() {
    let packaged = Packaged::new();
    let cases = [
        (
            "cancelled in withFile in body",
            r#"slow(f) ←
  b ← fs.readUpTo(2, f)?
  _ ← print("read")
  _ ← task.yield()
  _ ← print("after yield")
  _ ← pause(20)
  _ ← print("after sleep")
  c ← fs.readUpTo(2, f)?
  Ok(length(b) + length(c))
child(unit) : Unit → Int ← task.bracket(1, x ↦ getOr(fs.withFile("a", ReadOnly, slow), 9), (x, o) ↦ print(f"release {how(o)}"))
TASK
"#,
        ),
        (
            "cancelled in bracket in withFile",
            r#"body(x) ←
  _ ← print("body")
  _ ← pause(20)
  _ ← print("after sleep")
  1
child(unit) : Unit → Int ← getOr(fs.withFile("a", ReadOnly, f ↦ Ok(task.bracket(1, body, (x, o) ↦ print(f"release {how(o)} {got(fs.readUpTo(2, f))}")))), 9)
TASK
"#,
        ),
        (
            "cancelled, release opens and waits",
            r#"slow(f) ←
  b ← fs.readUpTo(2, f)?
  _ ← pause(20)
  c ← fs.readUpTo(9, f)?
  _ ← print(f"release read {length(b)} {length(c)}")
  Ok(1)
body(x) ←
  _ ← print("body")
  _ ← pause(20)
  1
child(unit) : Unit → Int ← task.bracket(1, body, (x, o) ↦ discard(fs.withFile("a", ReadOnly, slow)))
TASK
"#,
        ),
        (
            "child withFile that waits",
            r#"slow(f) ←
  b ← fs.readUpTo(2, f)?
  _ ← print("read")
  _ ← task.yield()
  _ ← print("after yield")
  _ ← pause(20)
  _ ← print("after sleep")
  Ok(length(b))
child(unit) : Unit → Int ← getOr(fs.withFile("a", ReadOnly, slow), 9)
TASK
"#,
        ),
        (
            "child withFile, group in it",
            r#"slow(f) ←
  p ← task.both(unit ↦ 1, unit ↦ 2, [])
  b ← fs.readUpTo(2, f)?
  _ ← print("read")
  Ok(length(b) + p.0)
child(unit) : Unit → Int ← getOr(fs.withFile("a", ReadOnly, slow), 9)
TASK
"#,
        ),
        (
            "child withFile, channel receive in it",
            r#"take(r, f) ←
  match task.receive(r)
    Some(n) → Ok(n)
    None → Ok(0)
kid(r, unit) ← getOr(fs.withFile("a", ReadOnly, take(r)), 9)
run(unit) ←
  ch ← task.channel(1, 5)
  c ← task.spawn(kid(ch.receiver), RI)
  _ ← task.yield()
  _ ← discard(task.send(ch.sender, 5))
  task.join(c)
main() : () → Option Int ← task.scope(run)
"#,
        ),
        (
            "two children, same withFile",
            r#"slow(name, f) ←
  b ← fs.readUpTo(2, f)?
  _ ← print(f"{name} read")
  _ ← pause(5)
  c ← fs.readUpTo(9, f)?
  _ ← print(f"{name} rest {length(c)}")
  Ok(length(b))
one(name) ← getOr(fs.withFile(name, ReadOnly, f ↦ slow(name, f)), 9)
main() : () → (Int, Int) ← task.both(unit ↦ one("a"), unit ↦ one("b"), RI)
"#,
        ),
    ];
    packaged::each(&cases, |(name, body)| {
        let name = name.replace(|c: char| !c.is_alphanumeric(), "-");
        let mut program = packaged.program(&name, &source(body));
        program.effects = true;
        for backend in packaged::backends() {
            let (built, _) = packaged.build(&program, backend);
            assert!(!built.status.success(), "{name} {backend} builds");
            let failure = packaged::diagnostic(&built);
            assert_eq!(failure["class"], "unsupported_target", "{name}: {failure}");
            let message = failure["message"].as_str().unwrap();
            assert!(
                message.contains("inside its own withFile"),
                "{name}: {message}"
            );
        }
    });
}

/// A signal at each moment: while `next` or `work` waits with a file open, in a
/// bracket of `work`, and during the end of the loop.
#[test]
fn serve_loops_close_their_files() {
    let packaged = Packaged::new();
    let files = Files::new(&packaged);
    let flags = files.flags();
    let body = r#"
taken(f) ←
  b ← fs.readUpTo(2, f)?
  _ ← pause(4)
  _ ← print(f"next {length(b)}")
  Ok(length(b))
next(unit) : Unit → Int ← getOr(fs.withFile("a", ReadOnly, taken), 0)
kept(f) ←
  _ ← pause(3)
  b ← fs.readUpTo(9, f)?
  _ ← print(f"work {length(b)}")
  Ok(length(b))
undone(o) ← print(f"release {how(o)} {got(fs.withFile("a", ReadOnly, f ↦ fs.readUpTo(3, f)))}")
work(once, item) : Int × Int → Unit ←
  n ← task.bracket(item, i ↦ getOr(fs.withFile("b", ReadOnly, kept), 0), (i, o) ↦ undone(o))
  _ ← print(f"done {n}")
  if once = 1 then task.requestStop() else ()
ended(f, reason) ← print(f"shutdown {got(fs.readUpTo(1, f))}")
main(once) : Int → Result Unit IOError ← fs.withFile("b", ReadOnly, f ↦ Ok(task.serve(next, item ↦ work(once, item), ended(f))))
"#;
    let program = Shipped::native(&packaged, "serve", &source(body));
    program.compare(STILL, "[1]", &flags);
    assert_eq!(files.compare(&program, "[1]", &[]), 4);
    for signal in (0..18).map(|at| 1_000_000 * at + 500_000) {
        let seen = program.compare_with(STILL, "[0]", &flags, &[signal]);
        assert!(!seen.ok || seen.stdout.contains("shutdown"), "{signal}");
        files.compare(&program, "[0]", &[signal]);
    }
}

/// Every turn closes its files: in a loop of brackets, of tasks and of groups.
#[test]
fn many_files_need_few_descriptors() {
    let packaged = Packaged::new();
    let files = Files::new(&packaged);
    let body = r#"
size(name, i) : String × Int → Int ← getOr(fs.withFile(name, ReadOnly, f ↦ Ok(length(fs.readUpTo(i, f)?))), 1000)
held(i) : Int → Int ← task.bracket(i, i ↦ size("a", 1), (i, o) ↦ discard(fs.withFile("b", ReadOnly, f ↦ fs.readUpTo(1, f))))
pair(i) : Int → Int ←
  p ← task.both(unit ↦ size("a", 1), unit ↦ held(i), RI)
  p.0 + p.1
failed(i, f) ←
  _ ← fs.readUpTo(1, f)?
  _ ← fs.tryReadBytes("none", 1)?
  Ok(1)
left(i) : Int → Int ← getOr(fs.withFile("a", ReadOnly, f ↦ failed(i, f)), 1)
turn(i) : Int → Int ← held(i) + pair(i) + left(i)
main(n) : Int → Int ← fold((s, i) ↦ s + turn(i), 0, seq.range(0, n))
"#;
    let text = format!("use std.seq as seq\n{}", source(body));
    let program = Shipped::native(&packaged, "many", &text);
    for (backend, binary) in &program.builds {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "ulimit -n 24 && exec \"$0\" \"$@\""]);
        command.arg(binary).args(&files.flags);
        let output = packaged::call(&mut command, "[2000]");
        let seen = packaged::text(&output.stdout);
        assert_eq!(seen, "⟨result: 8000⟩\n", "{backend}: {output:?}");
    }
}

/// Whatever allocation is refused, a program that ends by itself has closed
/// each file that it opened.
#[test]
fn a_refused_allocation_leaves_no_file_open() {
    let packaged = Packaged::new();
    let files = Files::new(&packaged);
    let library = packaged.preload("refuse", include_str!("support/refuse.c"));
    let body = r#"
inner(f) ←
  b ← fs.readUpTo(2, f)?
  _ ← print(f"in {length(b)}")
  c ← fs.withFile("b", ReadOnly, g ↦ fs.readUpTo(3, g))?
  Ok(length(b) + length(c))
held(i) : Int → Int ← task.bracket(i, i ↦ getOr(fs.withFile("a", ReadOnly, inner), 7), (i, o) ↦ print(f"release {how(o)} {got(fs.withFile("b", ReadOnly, f ↦ fs.readUpTo(1, f)))}"))
work(i, unit) : Int × Unit → Int ←
  _ ← print("armed")
  held(i)
main(n) : Int → Int ← if n = 1 then work(n, ()) else task.both(work(n), unit ↦ 1, RI).0
"#;
    let program = Shipped::native(&packaged, "refused", &source(body));
    for (backend, binary) in &program.builds {
        for input in ["[1]", "[2]"] {
            let [mut failed, mut ended] = [0; 2];
            for refused in 0..120 {
                let trace = program.source.with_extension("trace");
                let mut strace = packaged::limited(Path::new("/usr/bin/strace"));
                strace.args(["-f", "-qq", "-y", "-e", "trace=openat2,close", "-o"]);
                strace.arg(&trace).arg("-E");
                strace.arg(format!("LD_PRELOAD={}", library.display()));
                strace.args(["-E", &format!("REFUSE={refused}")]);
                let output = packaged::call(strace.arg(binary).args(&files.flags), input);
                let at = format!("{backend} {input} {refused}: {output:?}");
                match output.status.code() {
                    // The runtime itself needed this memory.
                    None => {
                        ended += 1;
                        continue;
                    }
                    Some(0) => {}
                    Some(1) => failed += 1,
                    _ => panic!("{at}"),
                }
                let events = files.events(&trace);
                let [opened, closed] = opened_and_closed(&events);
                assert_eq!(opened, closed, "{at}\n{events}");
            }
            println!("{backend} {input}: {failed} failed, {ended} ended by the runtime");
            assert!(failed > 0, "{backend} {input}");
        }
    }
}

/// Writes a program of nested files, brackets, scopes and groups. Every function
/// has a point where it fails if the input has its number.
struct Random {
    state: u64,
    text: String,
    functions: usize,
    points: usize,
}

impl Random {
    fn below(&mut self, limit: u64) -> u64 {
        self.state ^= self.state << 13;
        self.state ^= self.state >> 7;
        self.state ^= self.state << 17;
        self.state % limit
    }

    fn point(&mut self) -> usize {
        self.points += 1;
        self.points
    }

    fn name(&mut self) -> usize {
        self.functions += 1;
        self.functions
    }

    /// An expression of type Int. A started task that is in its own file cannot
    /// wait. `started` says that it is a task without a scope, `held` that it
    /// also has a file open.
    fn value(&mut self, depth: usize, started: bool, held: bool) -> String {
        let kind = if depth == 0 {
            self.below(2)
        } else {
            2 + self.below(9)
        };
        match kind {
            0 if !held => format!("waited({})", self.below(3)),
            0 | 1 => format!("told({})", self.name()),
            2..=4 => {
                let body = self.file(depth - 1, started);
                let name = ["a", "a", "b", "none"][self.below(4) as usize];
                format!("getOr(fs.withFile(\"{name}\", ReadOnly, {body}(c)), 7)")
            }
            5..=7 => {
                let body = self.function(depth - 1, started, held);
                let release = self.release(depth - 1, started, held);
                format!("task.bracket(1, x ↦ {body}(c, ()), (x, o) ↦ {release}(c, how(o)))")
            }
            8 if !held => {
                let [one, two] = [0; 2].map(|_| self.function(depth - 1, true, false));
                format!("added(task.both({one}(c), {two}(c), RI))")
            }
            _ => format!("task.scope({}(c))", self.scope(depth - 1)),
        }
    }

    fn function(&mut self, depth: usize, started: bool, held: bool) -> String {
        let [first, second] = [depth, 0].map(|depth| self.value(depth, started, held));
        let (name, point) = (self.name(), self.point());
        writeln!(
            self.text,
            "f{name}(c, unit) : Int × Unit → Int ←\n  a ← {first}\n  b ← if c = {point} then quotient(a, 0) else {second}\n  a + b"
        )
        .unwrap();
        format!("f{name}")
    }

    fn file(&mut self, depth: usize, started: bool) -> String {
        let value = self.value(depth, started, started);
        let (name, fails, leaves) = (self.name(), self.point(), self.point());
        writeln!(
            self.text,
            "g{name}(c, f) ←
  b ← fs.readUpTo(2, f)?
  _ ← print(f\"in {name} {{length(b)}}\")
  n ← {value}
  d ← if c = {leaves} then fs.tryReadBytes(\"none\", 9)? else fs.readUpTo(2, f)?
  Ok(n + (if c = {fails} then quotient(1, 0) else length(d)))"
        )
        .unwrap();
        format!("g{name}")
    }

    fn release(&mut self, depth: usize, started: bool, held: bool) -> String {
        let value = self.value(depth, started, held);
        let (name, point) = (self.name(), self.point());
        writeln!(
            self.text,
            "r{name}(c, o) : Int × String → Unit ←\n  _ ← print(f\"release {name} {{o}}\")\n  n ← {value}\n  print(f\"released {name} {{quotient(n, if c = {point} then 0 else 1)}}\")"
        )
        .unwrap();
        format!("r{name}")
    }

    fn scope(&mut self, depth: usize) -> String {
        let child = self.function(depth, true, false);
        let own = self.value(depth, false, false);
        let then = ["()", "task.yield()", "task.cancel(t)", "pause(1)"];
        let [before, after] = [0; 2].map(|_| then[self.below(4) as usize]);
        let (name, point) = (self.name(), self.point());
        writeln!(
            self.text,
            "s{name}(c, unit) : Int × Unit → Int ←
  t ← task.spawn({child}(c), RI)
  _ ← {before}
  x ← {own}
  _ ← {after}
  y ← if c = {point} then quotient(x, 0) else getOr(task.join(t), 5)
  x + y"
        )
        .unwrap();
        format!("s{name}")
    }
}

/// Fail at each point, and stop the program at some moments.
fn random_programs(seeds: std::ops::Range<u64>) {
    let packaged = Packaged::new();
    let files = Files::new(&packaged);
    let flags = files.flags();
    let seeds: Vec<_> = seeds.collect();
    let total = AtomicUsize::new(0);
    packaged::each(&seeds, |&seed| {
        let mut random = Random {
            state: seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1,
            text: String::new(),
            functions: 0,
            points: 0,
        };
        let entry = random.function(4, false, false);
        let body = format!(
            "told(n) : Int → Int ←\n  _ ← print(f\"at {{n}}\")\n  n\nwaited(n) : Int → Int ←\n  _ ← pause(n)\n  n\nadded(p) : (Int, Int) → Int ← p.0 + p.1\n{}main(c) : Int → Int ← {entry}(c, ())\n",
            random.text
        );
        let name = format!("random-{seed}");
        if let Ok(kept) = std::env::var("KEEP_PROGRAMS") {
            fs::write(Path::new(&kept).join(format!("{name}.tes")), source(&body)).unwrap();
        }
        let mut program = Shipped::native(&packaged, &name, &source(&body));
        program.merged = true;
        let mut closed = 0;
        for case in 0..=random.points {
            let input = json!([case]).to_string();
            program.compare(STILL, &input, &flags);
            closed += files.compare(&program, &input, &[]);
        }
        // The programs wait for whole milliseconds.
        for signal in (0..8).map(|at| 700_000 * at + 1) {
            program.compare_with(STILL, "[0]", &flags, &[signal]);
            closed += files.compare(&program, "[0]", &[signal]);
        }
        eprintln!("seed {seed}: {} points, {closed} closes", random.points);
        total.fetch_add(closed, Relaxed);
    });
    assert!(total.into_inner() > 0, "no program closed a file");
}

#[test]
fn random_programs_close_their_files_in_the_same_order() {
    random_programs(1..7);
}

/// `FILE_SEEDS=100..200` runs these programs instead.
#[test]
#[ignore = "a search, not a check"]
fn more_random_programs() {
    let seeds = std::env::var("FILE_SEEDS").unwrap_or_else(|_| "100..160".into());
    let (first, end) = seeds.split_once("..").unwrap();
    random_programs(first.parse().unwrap()..end.parse().unwrap());
}
