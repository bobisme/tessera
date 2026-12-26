//! File streams in the body and the release of a bracket, and beside tasks, in
//! packaged builds and stock Rust, against `tessera run` on one clock.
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
    packaged::{self, Packaged, call, limited, text},
};
use serde_json::json;
use std::fs;

const HEAD: &str = r#"use std.fs (streamFile)
use std.io (printOrFail as print)
use std.seq (range)
use std.task as task
use std.task (Failed, Cancelled)
use std.text (countUtf8Words)
use std.time as clock

rest(n) : Int → Unit ← clock.sleep(clock.nanoseconds(n))

how(outcome) ← match outcome
  Ok(_) → "ok"
  Err(Failed) → "failed"
  Err(Cancelled) → "cancelled"

undo(x, outcome) ← print(f"release {how(outcome)}")
undoInt(n, outcome) ← print(f"release {n} {how(outcome)}")

pulled(taken) : Result (Seq Bytes) IOError → String ← match taken
  Ok(chunks) → f"{chunks}"
  Err(error) → f"{error}"

words(path) : String → String ← match countUtf8Words((100, 100, 100), streamFile(2, path))
  Ok(Ok(counts)) → f"{length(counts)} words"
  Ok(Err(_)) → "limit"
  Err(error) → f"{error}"

got(value) : Option String → String ← match value
  Some(text) → text
  None → "none"
"#;

/// Files that can be read, that are not text, or that have no grant, and the
/// options for them.
fn files(packaged: &Packaged) -> Vec<String> {
    let root = packaged.dir.path().join("files");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("a"), "hello a b").unwrap();
    fs::write(root.join("bad"), b"x \xff").unwrap();
    fs::write(root.join("other"), "secret").unwrap();
    let reads = ["a", "bad", "none"].map(|name| format!("--read={name}"));
    let root = format!("--fs-root={}", root.display());
    std::iter::once(root).chain(reads).collect()
}

/// Compare each case, a function of a path, for files that can be read, are
/// missing, have no grant, or are not text.
fn compare(name: &str, cases: &[&str], body: &str) {
    let packaged = Packaged::new();
    let files = files(&packaged);
    let files = files.iter().map(String::as_str);
    let flags: Vec<_> = GRANTS.into_iter().chain(files).collect();
    let arms: Vec<_> = (cases.iter().enumerate())
        .map(|(at, case)| format!("  {at} → {case}(path)\n"))
        .collect();
    let rights = r#"["io.stdout", "fs.readFile", "time.timer", "time.monotonic"]"#;
    let text = format!(
        "{HEAD}{body}\nmain(which, path) : Int × String → String ← match which\n{}  _ → \"\"\n",
        arms.concat()
    );
    let program = Shipped::new(&packaged, name, &text.replace("RIGHTS", rights));
    for at in 0..cases.len() {
        for path in ["a", "none", "other", "bad"] {
            let input = format!("[{at}, \"{path}\"]");
            program.compare(STILL, &input, &flags);
            program.compare(STILL, &input, &[&flags[..], &["--json"]].concat());
        }
    }
}

/// No scope is open here.
#[test]
fn bodies_and_releases_read_streams() {
    compare(
        "brackets",
        &[
            "inBody",
            "inRelease",
            "capturedByBody",
            "capturedByRelease",
            "asResource",
            "unread",
            "failsFirst",
            "failsAfter",
            "badSize",
            "badSizeInRelease",
            "leaves",
            "nested",
            "folded",
            "both",
        ],
        r#"
inBody(path) ← task.bracket(path, p ↦ pulled(takeUpTo(2, streamFile(3, p))), undo)
inRelease(path) ← task.bracket(path, p ↦ "body", (p, o) ↦ print(f"{words(p)} {how(o)}"))
capturedByBody(path) ←
  s ← streamFile(4, f"{path}")
  task.bracket(1, x ↦ pulled(takeUpTo(2, s)), undoInt)
capturedByRelease(path) ←
  s ← streamFile(4, f"{path}")
  task.bracket(f"{path}!", x ↦ x, (x, o) ↦ print(f"{x} {pulled(takeUpTo(1, s))}"))
asResource(path) ← task.bracket(streamFile(2, path), s ↦ pulled(takeUpTo(1, s)), (s, o) ↦ print(how(o)))
unread(path) ←
  s ← streamFile(4, f"{path} 1")
  t ← streamFile(4, f"{path} 2")
  task.bracket(streamFile(4, f"{path} 3"), r ↦ shown(cancelStream(s)), (r, o) ↦ cancelStream(t))
shown(unit) ← f"{unit}"
# The body fails while it, its release and its resource still have a stream.
failsFirst(path) ←
  s ← streamFile(4, f"{path}")
  t ← streamFile(5, f"{path}")
  task.bracket(0, n ↦ f"{quotient(1, n)} {pulled(takeUpTo(1, s))}", (n, o) ↦ print(f"{how(o)} {pulled(takeUpTo(1, t))}"))
failsAfter(path) ← task.bracket(0, n ↦ f"{words(path)} {quotient(1, n)}", (n, o) ↦ print(f"{words(path)} {quotient(2, n)}"))
badSize(path) ← task.bracket(0, n ↦ pulled(takeUpTo(1, streamFile(n, path))), undoInt)
badSizeInRelease(path) ← task.bracket(0, n ↦ "body", (n, o) ↦ print(pulled(takeUpTo(n - 1, streamFile(1, path)))))
first(path) : String → Result Int IOError ←
  chunks ← task.bracket(path, p ↦ takeUpTo(1, streamFile(1, p)), (p, o) ↦ print(how(o)))?
  _ ← print("after")
  Ok(length(chunks))
leaves(path) ← match first(path)
  Ok(n) → f"{n}"
  Err(error) → f"left {error}"
nested(path) ←
  s ← streamFile(2, path)
  task.bracket(1, x ↦ task.bracket(2, y ↦ pulled(takeUpTo(x + y, s)), (y, o) ↦ print(words(path))), undoInt)
folded(path) ← fold((text, n) ↦ task.bracket(n, k ↦ f"{text}{pulled(takeUpTo(k, streamFile(k + 1, path)))};", undoInt), "", range(0, 4))
# One function in both, and so perhaps one shared body.
both(path) ← task.bracket(path, words, (p, o) ↦ print(words(p)))
"#,
    );
}

/// Children read streams of their own, with and without the right, and an owner
/// keeps one while others run.
#[test]
fn tasks_read_streams() {
    compare(
        "tasks",
        &[
            "paired",
            "mapped",
            "denied",
            "deniedUnread",
            "deniedSize",
            "deniedLimits",
            "owner",
            "waits",
            "fails",
            "cancelled",
            "bracketInChild",
        ],
        r#"
two(each) : (String, String) → String ← f"{each.0} {each.1}"
paired(path) ← two(task.both(unit ↦ pulled(takeUpTo(2, streamFile(2, path))), unit ↦ words("a"), RIGHTS))
mapped(path) ← f"{task.mapConcurrent(2, p ↦ pulled(takeUpTo(1, streamFile(3, p))), [path, "a", "none", path], RIGHTS)}"
# A child without the right gets an error from the first pull, and only there.
denied(path) ← two(task.both(unit ↦ pulled(takeUpTo(2, streamFile(2, path))), unit ↦ words(path), ["io.stdout"]))
deniedUnread(path) ← two(task.both(unit ↦ pulled(takeUpTo(0, streamFile(2, path))), unit ↦ f"{cancelStream(streamFile(2, path))}", ["io.stdout"]))
deniedSize(path) ← two(task.both(unit ↦ pulled(takeUpTo(0, streamFile(length(path) - 1, path))), unit ↦ "", []))
deniedLimits(path) ← two(task.both(unit ↦ pulled(takeUpTo(0 - 1, streamFile(1, path))), unit ↦ "", []))
child(name, unit) ←
  _ ← rest(3)
  _ ← print(f"child {name}")
  words(name)
owned(path, unit) ←
  s ← streamFile(4, f"{path}")
  c ← task.spawn(child(path), RIGHTS)
  _ ← rest(1)
  text ← pulled(takeUpTo(1, s))
  f"{text} {got(task.join(c))}"
owner(path) ← task.scope(owned(path))
slow(path, unit) ←
  s ← streamFile(4, f"{path}")
  _ ← rest(2)
  _ ← print("slept")
  pulled(takeUpTo(1, s))
waits(path) ← two(task.both(slow(path), slow("a"), RIGHTS))
bad(path, unit) ←
  s ← streamFile(4, f"{path}")
  _ ← rest(1)
  _ ← print(words(path))
  f"{quotient(1, length(path) - 1)} {pulled(takeUpTo(1, s))}"
fails(path) ← two(task.both(bad(path), slow(path), RIGHTS))
# The body has a stream when it is cancelled, and the release reads one.
long(path, unit) ←
  s ← streamFile(4, f"{path} never")
  t ← streamFile(4, f"{path}")
  task.bracket(1, n ↦ late(s), (n, o) ↦ print(f"{how(o)} {pulled(takeUpTo(1, t))} {words(path)}"))
late(s) ←
  _ ← print("body")
  _ ← rest(50)
  pulled(takeUpTo(1, s))
stopped(path, unit) ←
  c ← task.spawn(long(path), RIGHTS)
  _ ← rest(1)
  _ ← task.cancel(c)
  got(task.join(c))
cancelled(path) ← task.scope(stopped(path))
bracketInChild(path) ← two(task.both(unit ↦ task.bracket(path, words, (p, o) ↦ print(words(p))), slow(path), RIGHTS))
"#,
    );
}

/// A signal comes at each moment: while `next` waits with an unread stream, while
/// `work` reads, and during the end of the loop.
#[test]
fn serve_loops_read_streams() {
    let packaged = Packaged::new();
    let files = files(&packaged);
    let files = files.iter().map(String::as_str);
    let flags: Vec<_> = GRANTS.into_iter().chain(files).collect();
    let body = r#"
next(path, unit) : String × Unit → String ←
  s ← streamFile(4, f"{path}")
  _ ← rest(4)
  pulled(takeUpTo(2, s))
work(path, once, item) : String × Int × String → Unit ←
  s ← streamFile(1, f"{path}")
  _ ← print(f"{item} {words(path)}")
  _ ← rest(3)
  _ ← print(pulled(takeUpTo(1, s)))
  if once = 1 then task.requestStop() else ()
ended(s, reason) ← print(f"shutdown {pulled(takeUpTo(1, s))}")
main(path, once) : String × Int → Unit ←
  last ← streamFile(3, f"{path}")
  task.serve(next(path), item ↦ work(path, once, item), ended(last))
"#;
    let program = Shipped::new(&packaged, "serve", &format!("{HEAD}{body}"));
    for path in ["a", "none", "other", "bad"] {
        let once = json!([path, 1]).to_string();
        program.compare(STILL, &once, &flags);
        let input = json!([path, 0]).to_string();
        for signal in 1..18 {
            let seen = program.compare_with(STILL, &input, &flags, &[signal]);
            assert!(
                seen.stdout.contains("shutdown"),
                "{signal}: {}",
                seen.stdout
            );
        }
    }
}

/// The report names the `streamFile`, also if the task had no right to read.
#[test]
fn an_error_of_a_child_names_its_stream() {
    let packaged = Packaged::new();
    let mut program = packaged.program(
        "returned",
        r#"use std.fs (streamFile)
use std.task as task
rights(all) ← if all = 1 then ["fs.readFile"] else []
child(path, unit) : String × Unit → Result Int IOError ←
  s ← streamFile(2, path)
  chunks ← task.bracket(1, n ↦ takeUpTo(n, s), (n, o) ↦ ())?
  Ok(length(chunks))
main(path, all) : String × Int → Result Int IOError ← task.both(child(path), unit ↦ 1, rights(all)).0
"#,
    );
    program.effects = true;
    program.stock = false;
    let grants = files(&packaged);
    program.grants = &grants;
    let inputs =
        ["a", "none", "other"].map(|path| [0, 1].map(|all| json!([path, all]).to_string()));
    let cases: Vec<_> = inputs
        .iter()
        .flatten()
        .map(|input| ("", input.as_str()))
        .collect();
    packaged.compare(&program, &cases);
}

/// The row of a bracket owns the path of each stream in it. The first runs have
/// a heap that finds a second release. In the last ones, the paths alone would
/// need more than the 4 GiB that the program may use.
#[test]
fn a_bracket_releases_the_paths_of_its_streams() {
    let packaged = Packaged::new();
    let mut program = packaged.program(
        "paths",
        r#"use std.fs (streamFile)
use std.task as task
size(taken) : Result (Seq Bytes) IOError → Int ← match taken
  Ok(chunks) → length(chunks)
  Err(_) → 100
turn(path, read, total, n) ←
  s ← streamFile(1, f"{path}{n}")
  t ← streamFile(2, f"{path}{n}{n}")
  total + task.bracket(streamFile(3, f"{n}{path}"), r ↦ if read = 0 then 1 else size(takeUpTo(1, s)) + size(takeUpTo(1, r)), (r, o) ↦ if read < 2 then () else cancelStream(t))
main(path, turns, read) : String × Int × Int → Int ←
  (total, n) ← iterate(state ↦ (turn(path, read, state.0, state.1), state.1 + 1), turns, (0, 0))
  total
"#,
    );
    program.effects = true;
    program.stock = false;
    let grants = [format!("--fs-root={}", packaged.dir.path().display())];
    program.grants = &grants;
    let cases = [0, 1, 2].map(|read| json!(["path", 5, read]).to_string());
    packaged.compare(&program, &cases.each_ref().map(|case| ("", case.as_str())));
    for backend in packaged::backends() {
        let binary = packaged.dir.path().join(format!("paths-{backend}"));
        let input = json!(["p".repeat(50_000), 50_000, 0]).to_string();
        let output = call(limited(&binary).arg("--stdout").args(&grants), &input);
        let shown = text(&output.stdout);
        assert_eq!(shown, "⟨result: 50000⟩\n", "{}", text(&output.stderr));
    }
}
