//! Effects and rights of packaged tasks, against the interpreter: the same
//! output, failures and exit status, byte for byte.
use super::*;
use serde_json::{Value, json};
use std::{fs::File, io::Read, os::unix::fs::PermissionsExt};

const SOURCE: &str = "tests/fixtures/tasks/native-effects.tes";
const STREAMS: [&str; 2] = ["--stdout", "--stderr"];

fn source() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(SOURCE)
}

/// A program that stops making progress must fail the test, not hang it.
pub(super) fn limited(program: &Path) -> Command {
    let mut command = Command::new(tool("timeout").expect("coreutils timeout"));
    command.arg("60").arg(program);
    command
}

pub(super) fn checked_heap(command: &mut Command) {
    if Path::new(HEAP_CHECK).exists() {
        command.env("LD_PRELOAD", HEAP_CHECK).env(
            "GLIBC_TUNABLES",
            "glibc.malloc.check=3:glibc.malloc.perturb=165",
        );
    }
}

fn built(root: &Path, entry: &str, build: impl Fn(&Path, &Path) -> Command) -> PathBuf {
    let app = root.join(entry);
    let output = build(&source(), &app)
        .args(["--only", entry, "--native-effects"])
        .output()
        .unwrap();
    success(&output);
    app
}

/// Run both on one input and return what the packaged program did.
pub(super) fn compare(
    app: &Path,
    source: &Path,
    only: &[&str],
    flags: &[&str],
    input: &str,
) -> Output {
    let mut reference = limited(Path::new(TESSERA));
    reference.arg("run").arg(source).args(only).arg("--json");
    let expected = call(reference.args(flags), Path::new(""), input);
    let mut command = limited(app);
    command.env_clear().arg("--json").args(flags);
    checked_heap(&mut command);
    let actual = call(&mut command, Path::new(""), input);
    assert_eq!(actual, expected, "{app:?} {flags:?} {input}");
    actual
}

pub(super) fn text(output: &Output) -> &str {
    std::str::from_utf8(&output.stdout).unwrap()
}

pub(super) fn failure(output: &Output) -> Value {
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    serde_json::from_slice(&output.stderr).unwrap()
}

/// Every effect with each set of rights and grants.
pub(super) fn kinds(root: &Path, build: impl Fn(&Path, &Path) -> Command) {
    let app = built(root, "kinds", build);
    let files = root.join("files");
    fs::create_dir(&files).unwrap();
    fs::write(files.join("data"), "hello\n").unwrap();
    fs::write(files.join("other"), "not granted").unwrap();
    let file_root = format!("--fs-root={}", files.display());
    let every = [
        "--stdout",
        "--stderr",
        &file_root,
        "--read=data",
        "--read=absent",
        "--args",
        "--",
        "first",
        "second",
    ];
    let mut denied = 0;
    for rights in 0..4 {
        for effect in 7..11 {
            let input = format!("{rights} {effect}");
            let output = compare(&app, &source(), &["--only", "kinds"], &every, &input);
            let child = text(&output).split("\"), ").next().unwrap();
            denied += child.matches("Denied").count();
        }
    }
    // The file that has no grant, once for each set, and what each set lacks:
    // nothing, all seven, five and two.
    assert_eq!(denied, 4 + 7 + 5 + 2);
    // The same rights with a grant fewer: refused at launch, before any effect.
    for missing in ["--stdout", "--stderr", "--args"] {
        let end = if missing == "--args" { 5 } else { 9 };
        let flags: Vec<_> = every[..end]
            .iter()
            .copied()
            .filter(|flag| *flag != missing)
            .collect();
        let output = compare(&app, &source(), &["--only", "kinds"], &flags, "0 7");
        assert_eq!(failure(&output)["class"], "missing_provider");
        assert!(output.stdout.is_empty());
    }
}

/// Order of effects, and which ones a cancellation or a failing peer prevents.
pub(super) fn order(root: &Path, build: impl Fn(&Path, &Path) -> Command) {
    for (entry, inputs) in [("turns", 4), ("peers", 6), ("unwound", 3), ("unknown", 2)] {
        let app = built(root, entry, &build);
        let outputs: Vec<_> = (0..inputs)
            .map(|k: i32| {
                compare(
                    &app,
                    &source(),
                    &["--only", entry],
                    &STREAMS,
                    &k.to_string(),
                )
            })
            .collect();
        match entry {
            // Cancelled before it starts, while it waits, and too late.
            "turns" => {
                let lines = |at: usize| text(&outputs[at]).matches("\na ").count();
                assert_eq!([0, 1, 2, 3].map(lines), [0, 1, 2, 2]);
            }
            // The peer fails in the turn between two effects of the others.
            "peers" => {
                let first = text(&outputs[0]);
                assert_eq!(first, "a 1\nabout to fail\n");
                assert!(text(&outputs[2]).ends_with("about to fail\n"));
            }
            "unwound" => {
                for output in &outputs {
                    assert!(!text(output).contains("not reached"));
                    failure(output);
                }
            }
            _ => {
                let failure = failure(&outputs[1]);
                assert_eq!(
                    failure["message"],
                    "unknown task capability 'io.stdou\"t' [task root]"
                );
                assert_eq!(outputs[1].stdout, b"before\n");
            }
        }
    }
}

/// A child has the rights that it was given and its spawner has. It has them
/// again after an inner scope.
pub(super) fn rights(root: &Path, build: impl Fn(&Path, &Path) -> Command) {
    let app = built(root, "nested", &build);
    let only = ["--only", "nested"];
    let output = compare(&app, &source(), &only, &STREAMS, "1");
    assert_eq!(
        text(&output),
        concat!(
            "before\ngrandchild\ninner owner\nafter\nowner\n",
            "⟨result: (Some((\"before printed\", (Some(\"grandchild printed\"), ",
            "\"inner owner printed\", Some(\"no rights Denied\")), \"after printed\")), ",
            "Some((\"before Denied\", (Some(\"grandchild Denied\"), ",
            "\"inner owner Denied\", Some(\"no rights Denied\")), \"after Denied\")), ",
            "\"owner printed\")⟩\n"
        )
    );
    failure(&compare(&app, &source(), &only, &STREAMS, "0"));

    // The rights of a task cannot exceed what its package may do.
    let package = root.join("package");
    fs::create_dir_all(package.join("src")).unwrap();
    fs::write(
        package.join("src/main.tes"),
        r#"use std.task as task
use std.io (tryPrint, printError)
use std.fs as fs

told(r) ←
  match r
    Ok(_) → "ok"
    Err(e) → f"{e}"

work(path, unit) ←
  read ← told(fs.tryReadBytes(path, 9))
  error ← told(printError("to stderr"))
  (read, error, told(tryPrint("to stdout")))

run(path, unit) ← task.join(task.spawn(work(path), ["io.stdout", "io.stderr", "fs.read"]))

main(path) : String → Option (String, String, String) ← task.scope(run(path))
"#,
    )
    .unwrap();
    fs::write(
        package.join("tessera.toml"),
        "[package]\nname = 'app'\nversion = '0.1.0'\n[grants]\nstdout = true\nreads = ['data']\n",
    )
    .unwrap();
    fs::write(package.join("data"), "x").unwrap();
    fs::write(package.join("other"), "x").unwrap();
    let limited = root.join("limited");
    success(
        &build(&package, &limited)
            .arg("--native-effects")
            .output()
            .unwrap(),
    );
    let file_root = format!("--fs-root={}", package.display());
    let flags = [
        "--stdout",
        "--stderr",
        &file_root,
        "--read=data",
        "--read=other",
    ];
    for (path, read) in [("data", "ok"), ("other", "Denied")] {
        let input = json!([path]).to_string();
        let output = compare(&limited, &package, &[], &flags, &input);
        assert_eq!(
            text(&output),
            format!("to stdout\n⟨result: Some((\"{read}\", \"Denied\", \"ok\"))⟩\n")
        );
    }
}

/// A full or closed stdout. While one task waits for the pipe, no other runs.
pub(super) fn pipes(root: &Path, build: impl Fn(&Path, &Path) -> Command) {
    let app = built(root, "long", build);
    let line = "é".repeat(100_000);
    let input = json!([line]).to_string();
    let output = compare(&app, &source(), &["--only", "long"], &STREAMS, &input);
    let expected = format!("{line}\na\n{line}\nb\n⟨result: (Some(1), Some(1))⟩\n");
    assert_eq!(text(&output), expected);

    let mut child = limited(&app)
        .arg("--stdout")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let mut stdout = child.stdout.take().unwrap();
    let mut first = [0; 1];
    stdout.read_exact(&mut first).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(50));
    let mut rest = Vec::new();
    stdout.read_to_end(&mut rest).unwrap();
    assert!(child.wait().unwrap().success());
    assert!(first[..] == expected.as_bytes()[..1] && rest == expected.as_bytes()[1..]);

    for program in [app.as_path(), Path::new(TESSERA)] {
        let mut command = limited(program);
        if program == Path::new(TESSERA) {
            command.arg("run").arg(source()).args(["--only", "long"]);
        }
        let (reader, writer) = std::io::pipe().unwrap();
        drop(reader);
        let mut child = command
            .args(["--stdout", "--json"])
            .stdin(Stdio::piped())
            .stdout(writer)
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(b"[\"x\"]").unwrap();
        let output = child.wait_with_output().unwrap();
        let failure = failure(&output);
        assert_eq!(failure["message"], "printOrFail: BrokenPipe [task root/0]");
        assert_eq!(failure["class"], "host_operation");
    }
}

/// Uses `DEEP` bytes of a task's stack before it calls a helper of the runtime.
const DEEP: &str = r#"
#include <alloca.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
extern char **environ;
uint32_t __real_HELPER(const uint64_t *, uint64_t *, uint64_t *);
__attribute__((noinline))
static uint32_t below(size_t n, const uint64_t *a, uint64_t *r, uint64_t *f) {
    volatile char *space = alloca(n);
    for (size_t at = n; at > 4096; at -= 4096) space[at - 1] = 1;
    uint32_t status = __real_HELPER(a, r, f);
    return status + (space[n - 1] & 0);
}
uint32_t __wrap_HELPER(const uint64_t *a, uint64_t *r, uint64_t *f) {
    char here;
    intptr_t away = (char *)environ - &here;
    const char *deep = getenv("DEEP");
    int task = away > (64 << 20) || away < -(64 << 20);
    return task && deep ? below(strtoul(deep, 0, 10), a, r, f) : __real_HELPER(a, r, f);
}
"#;

const MESSAGE: &str = "this task has too little of its 1 MiB stack left to start this operation";

/// Build a program whose tasks go `DEEP` before they call `helper`.
fn deepened(
    root: &Path,
    path: &Path,
    build: impl Fn(&Path, &Path) -> Command,
    helper: &str,
    built: impl Fn(&dyn Fn(&Path, &Path) -> Command) -> PathBuf,
) -> PathBuf {
    let (code, object) = (root.join("deep.c"), root.join("deep.o"));
    fs::write(&code, DEEP.replace("HELPER", helper)).unwrap();
    let compiled = Command::new("cc")
        .args(["-O1", "-fstack-clash-protection", "-fPIC", "-c"])
        .arg(&code)
        .arg("-o")
        .arg(&object)
        .output()
        .unwrap();
    success(&compiled);
    // Put the helper between the program and its launcher.
    let tools = root.join("deep-tools");
    fs::create_dir(&tools).unwrap();
    for name in ["ld", "ld.mold"] {
        if path.join(name).exists() {
            symlink(path.join(name), tools.join(name)).unwrap();
        }
    }
    let (wrapper, linked) = (tools.join("cc"), root.join("deep-linked"));
    let real = fs::canonicalize(path.join("cc")).unwrap();
    fs::write(
        &wrapper,
        format!(
            "#!/bin/sh\ncase \" $* \" in *kernel.o*) echo linked >> {}; exec {} \"$@\" {} -Wl,--wrap={helper};; esac\nexec {} \"$@\"\n",
            linked.display(),
            real.display(),
            object.display(),
            real.display(),
        ),
    )
    .unwrap();
    fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o755)).unwrap();
    let app = built(&|source, dest| {
        let mut command = build(source, dest);
        command.env("PATH", &tools);
        command
    });
    assert!(linked.exists(), "the program was built without the helper");
    app
}

/// A release after a body that had too little stack. It has half of the reserve
/// to work with, enough to call functions and to print. The task goes `DEEP`
/// just before the call that runs the body and the release.
pub(super) fn release_reserve(root: &Path, path: &Path, build: impl Fn(&Path, &Path) -> Command) {
    const SOURCE: &str = r#"use std.task as task
use std.task (Failed, Cancelled)
use std.io (printOrFail as print)
said(outcome) ← match outcome
  Ok(_) → "ok"
  Err(Failed) → "failed"
  Err(Cancelled) → "cancelled"
count(name, n) : String × Int → Int ← fold((s, i) ↦ s + i, n, [1, 2, length(name)])
line(name, n) : String × Int → String ← f"{name} {count(name, n)}"
undo(name, outcome) ←
  _ ← print(f"{line(name, 7)} {said(outcome)}")
  print(line("released", 1))
work(name) : String → Int ←
  _ ← print(line("body", 2))
  3
held(unit) : Unit → Int ← task.bracket("held", work, undo)
main(n) : Int → Int ← task.both(held, unit ↦ n, ["io.stdout"]).0
"#;
    let source = root.join("release-reserve.tes");
    fs::write(&source, SOURCE).unwrap();
    let app = deepened(root, path, build, "nc_task_give_v1", |build| {
        let app = root.join("release-reserve");
        success(
            &build(&source, &app)
                .arg("--native-effects")
                .output()
                .unwrap(),
        );
        app
    });
    let run = |deep: Option<usize>, json: bool| {
        let mut command = limited(&app);
        command.env_clear().arg("--stdout");
        checked_heap(&mut command);
        if let Some(deep) = deep {
            command.env("DEEP", deep.to_string());
        }
        call(command.args(json.then_some("--json")), Path::new(""), "1")
    };
    let whole = "body 9\nheld 14 ok\nreleased 12\n⟨result: 3⟩\n";
    let released = "held 14 failed\nreleased 12\n";
    let mut stages: Vec<(usize, usize, String)> = Vec::new();
    for deep in (840 << 10..1012 << 10).step_by(1 << 10) {
        let output = run(Some(deep), true);
        let stage = if output.status.success() {
            assert_eq!(text(&output), whole, "{deep}");
            "whole".to_owned()
        } else {
            assert_eq!(output.status.code(), Some(1), "{deep}: {output:?}");
            let failure = failure(&output);
            assert_eq!(failure["class"], "resource_limit", "{deep}: {failure}");
            let message = failure["message"].as_str().unwrap();
            format!("{:?} {message} {}", text(&output), failure["cleanup"])
        };
        match stages.last_mut() {
            Some(last) if last.2 == stage => last.1 = deep >> 10,
            _ => stages.push((deep >> 10, deep >> 10, stage)),
        }
    }
    println!("{stages:#?}");
    let [first, second, ..] = &stages[..] else {
        panic!("{stages:?}");
    };
    assert_eq!(first.2, "whole");
    assert!(
        second.2.starts_with(&format!("{released:?} {MESSAGE}")),
        "{second:?}"
    );
    // 32 KiB, less what differs between the two places.
    assert!((26..=34).contains(&(second.1 - second.0)), "{second:?}");
    // From then on a release may be cut short, but a report always comes.
    for stage in &stages[2..] {
        assert!(!stage.2.contains("body"), "{stage:?}");
    }
    let plain = run(Some((second.0 + 4) << 10), false);
    let expected = format!("{MESSAGE} [task root/0]\n");
    assert_eq!(String::from_utf8(plain.stderr).unwrap(), expected);
}

/// A task near the end of its stack prints a whole line or fails as usual.
pub(super) fn reserve(root: &Path, path: &Path, build: impl Fn(&Path, &Path) -> Command) {
    let app = deepened(root, path, build, "nc_effect_text_v1", |build| {
        built(root, "reserve", build)
    });
    let run = |deep: Option<usize>, json: bool| {
        let mut command = limited(&app);
        command.env_clear().arg("--stdout");
        checked_heap(&mut command);
        if let Some(deep) = deep {
            command.env("DEEP", deep.to_string());
        }
        call(command.args(json.then_some("--json")), Path::new(""), "1")
    };
    let whole = "owner\ndeep line\nafter\n⟨result: Some([\"own 1\", \"kept\"])⟩\n";
    for deep in [None, Some(0), Some(500 << 10)] {
        let output = run(deep, true);
        success(&output);
        assert_eq!(text(&output), whole);
    }
    let source = fs::read_to_string(source()).unwrap();
    let print = source.lines().position(|line| line.contains("deep line"));
    let line = print.unwrap() + 1;
    // From well above the reserve to just before the guard.
    let mut refused = 0;
    for deep in (840 << 10..956 << 10).step_by(2 << 10) {
        let output = run(Some(deep), true);
        if output.status.success() {
            assert_eq!((text(&output), refused), (whole, 0), "{deep}");
            continue;
        }
        refused += 1;
        let failure = failure(&output);
        assert_eq!(text(&output), "owner\n", "{deep}");
        assert_eq!(failure["message"], format!("{MESSAGE} [task root/1]"));
        assert_eq!(failure["class"], "resource_limit");
        assert_eq!(failure["operation"], "printOrFail");
        assert_eq!(failure["declaration"]["line"], line, "{failure}");
    }
    assert!((25..40).contains(&refused), "{refused}");
    let plain = run(Some(940 << 10), false);
    assert_eq!(
        String::from_utf8(plain.stderr).unwrap(),
        format!("{MESSAGE} [task root/1]\n")
    );
}

/// The same for a task that calls another operation of the host. A stream is not
/// opened, a file that is open is closed, and nothing is written.
pub(super) fn file_reserve(root: &Path, path: &Path, build: impl Fn(&Path, &Path) -> Command) {
    const STREAM: &str = "takeUpTo(1, streamFile(1, \"data\"))";
    const FILE: &str = "withFile(\"data\", ReadOnly, f ↦ readUpTo(1, f))";
    for (helper, operation, read) in [
        ("nc_effect_chunks_v1", "takeUpTo", STREAM),
        ("nc_effect_text_v1", "withFile", FILE),
        ("nc_effect_bytes_v1", "readUpTo", FILE),
        ("nc_stdin_bytes_v1", "readBytes", "input.readBytes(1)"),
        (
            "nc_fs_write_text_v1",
            "tryWriteText",
            "one(files.tryWriteText(\"data\", \"x\"))",
        ),
        (
            "nc_fs_rename_v1",
            "tryRename",
            "one(files.tryRename(\"data\", \"data\"))",
        ),
        ("nc_random_system_v1", "systemSeed", "one(systemSeed())"),
    ] {
        let root = root.join(operation);
        fs::create_dir(&root).unwrap();
        let source = root.join("file-reserve.tes");
        let program = format!(
            "use std.fs (streamFile, withFile, readUpTo)
use std.fs as files
use std.io as input
use std.task as task
use std.random (systemSeed)
one(result) ← match result
  Ok(_) → Ok([1])
  Err(e) → Err(e)
child(unit) : Unit → Int ← match {read}
  Ok(all) → length(all)
  Err(_) → 100
main(n) : Int → Int ← task.both(child, unit ↦ n, [\"fs.readFile\", \"io.stdin\", \"fs.write\", \"fs.rename\", \"random.system\"]).0
"
        );
        fs::write(&source, program).unwrap();
        fs::write(root.join("data"), "text").unwrap();
        let app = deepened(&root, path, &build, helper, |build| {
            let app = root.join("file-reserve");
            let built = build(&source, &app).arg("--native-effects").output();
            success(&built.unwrap());
            app
        });
        let mut refused = 0;
        for deep in (840 << 10..956 << 10).step_by(4 << 10) {
            let mut command = limited(&app);
            command.env_clear().env("DEEP", deep.to_string());
            checked_heap(&mut command);
            command.arg(format!("--fs-root={}", root.display()));
            command.args(["--read=data", "--write=data", "--json"]);
            command.arg("--random-system");
            // Only the last program reads this input itself.
            let own = operation == "readBytes";
            let entry = root.join("entry");
            fs::write(&entry, "1").unwrap();
            command
                .args(own.then_some(entry))
                .args(own.then_some("--stdin"));
            fs::write(root.join("data"), "text").unwrap();
            let output = call(&mut command, Path::new(""), "1");
            if output.status.success() {
                assert_eq!((text(&output), refused), ("⟨result: 1⟩\n", 0), "{deep}");
                continue;
            }
            refused += 1;
            let failure = failure(&output);
            assert_eq!(failure["message"], format!("{MESSAGE} [task root/0]"));
            assert_eq!(failure["operation"], operation);
            assert_eq!(fs::read_to_string(root.join("data")).unwrap(), "text");
            assert_eq!(failure["class"], "resource_limit");
        }
        assert!((12..20).contains(&refused), "{operation}: {refused}");
    }
}

/// Output of a task that then runs out of stack is complete, in a pipe and in
/// a file.
pub(super) fn exhausted(root: &Path, build: impl Fn(&Path, &Path) -> Command) {
    let app = built(root, "exhausted", build);
    let library = channels::exhausting_library(root);
    let run = |stdout: Stdio| {
        let mut command = limited(&app);
        let mut child = command
            .env("LD_PRELOAD", &library)
            .arg("--stdout")
            .stdin(Stdio::piped())
            .stdout(stdout)
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(b"1").unwrap();
        let output = child.wait_with_output().unwrap();
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert_eq!(output.stderr, b"this task used all of its 1 MiB stack\n");
        output.stdout
    };
    assert_eq!(run(Stdio::piped()), b"owner\nwhole line\n");
    let file = root.join("exhausted.out");
    run(File::create(&file).unwrap().into());
    assert_eq!(fs::read(&file).unwrap(), b"owner\nwhole line\n");
}

/// What tasks cannot do in packaged programs is refused before anything is
/// written.
pub(super) fn refused(root: &Path, build: impl Fn(&Path, &Path) -> Command) {
    const FILES: &str = "'yield' in a task inside its own withFile; read the file first";
    let app = root.join("refused-effect");
    let program = |head: &str, body: &str, result: &str| {
        format!("use std.task as task\n{head}\n{body}\nmain() : () → {result} ← task.scope(run)\n")
    };
    for (text, operation, why) in [
        (
            program(
                "use std.fs as fs",
                "wait(f) ←\n  _ ← task.yield()\n  Ok(1)\nrun(unit) ← task.join(task.spawn(unit ↦ getOr(fs.withFile(\"data\", ReadOnly, wait), 2), []))",
                "Option Int",
            ),
            "yield",
            FILES,
        ),
        (
            program(
                "len(ts: Seq Int) → Int ← match ts\n  [] → 0\n  [_, ..rest] → 1 + len(rest)\ng(ts: Seq Int) → Int\n  spec\n    requires len(ts) > 1\n  ← ts[1]\n",
                "run(unit) ← task.join(task.spawn(unit ↦ g([1, 2]), []))",
                "Option Int",
            ),
            "recursive call",
            "native builds cannot call a recursive function in a contract yet",
        ),
    ] {
        let path = root.join("refused-effect.tes");
        fs::write(&path, &text).unwrap();
        let output = build(&path, &app)
            .args(["--native-effects", "--json"])
            .output()
            .unwrap();
        let failure = failure(&output);
        assert_eq!(failure["class"], "unsupported_target", "{failure}");
        assert_eq!(failure["operation"], operation, "{failure}");
        let message = failure["message"].as_str().unwrap();
        assert!(message.contains(why), "{failure}");
        assert!(failure["declaration"]["line"].is_u64(), "{failure}");
        assert!(!app.exists());
    }

    // `--native-tasks` promises a program without effects.
    let output = build(&source(), &app)
        .args(["--only", "turns", "--native-tasks", "--json"])
        .output()
        .unwrap();
    let refusal = failure(&output);
    assert_eq!(refusal["operation"], "printOrFail");
    assert_eq!(
        refusal["message"],
        "--native-tasks builds a program without effects; use --native-effects"
    );
    assert!(!app.exists());

    // A runtime from before this feature checks no rights.
    let requirement = root.join("requirement.json");
    let mut older: Value = serde_json::from_slice(&fs::read(&requirement).unwrap()).unwrap();
    older["identity"]["features"]
        .as_array_mut()
        .unwrap()
        .retain(|feature| feature != "task-effects-v1");
    fs::write(&requirement, older.to_string()).unwrap();
    let output = build(&source(), &app)
        .args(["--only", "turns", "--native-effects"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let message = String::from_utf8_lossy(&output.stderr);
    let why = "does not advertise effects in programs with tasks";
    assert!(message.contains(why), "{message}");
    assert!(!app.exists());
}
