//! Scopes and channels in packaged builds, against the interpreter. Tasks take
//! turns in one fixed order, so every output and failure must be the same.
use super::*;
use serde_json::{Value, json};

const HEAP: &str = "/usr/lib/libc_malloc_debug.so";

/// Recurses without end in the first allocation that a task makes.
const EXHAUST: &str = r#"
#include <stddef.h>
#include <stdint.h>
extern void *__libc_malloc(size_t);
extern char **environ;
static volatile int sink;
__attribute__((noinline)) static int deep(int n) {
    volatile char block[4096];
    block[n & 4095] = (char)n;
    int below = deep(n + 1);
    return below + block[(n + 1) & 4095];
}
void *malloc(size_t n) {
    char here;
    /* The process stack holds the environment; the stack of a task is far away. */
    intptr_t away = (char *)environ - &here;
    if (away > (64 << 20) || away < -(64 << 20)) sink = deep(0);
    return __libc_malloc(n);
}
"#;

/// A program that stops making progress must fail the test, not hang it.
fn limited(program: &Path) -> Command {
    let mut command = Command::new(tool("timeout").expect("coreutils timeout"));
    command.arg("60").arg(program);
    command
}

pub(super) fn verify(
    root: &Path,
    tools: &Path,
    build: impl Fn(&Path, &Path) -> Command,
    entries: &[&str],
) {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tasks");
    for entry in entries {
        let source = fixtures.join(match *entry {
            "captured" | "sent" | "cancelled" => "native-growing.tes",
            "inner" | "outer" => "native-cancel-body.tes",
            _ => "native-channels.tes",
        });
        let app = root.join(entry);
        let built = build(&source, &app)
            .args(["--only", entry, "--native-tasks", "--dependency-inventory"])
            .output()
            .unwrap();
        success(&built);
        let inventory: Value = serde_json::from_slice(&built.stdout).unwrap();
        assert_eq!(inventory["external_services"], json!([]), "{entry}");
        let inputs = match *entry {
            "many" => vec![json!([(0..250).collect::<Vec<_>>()]).to_string()],
            "captured" | "sent" | "cancelled" => {
                (0..9).map(|n| json!([vec![0; n]]).to_string()).collect()
            }
            // Turns before the cancels, whether the child fails, and which
            // step of the cancelled task would fail.
            "inner" => (0..18)
                .map(|k| json!([vec![0; k / 6], k / 3 % 2, k % 3]).to_string())
                .collect(),
            "outer" => (0..18)
                .map(|k| json!([vec![0; k / 9], vec![0; k / 3 % 3], 0, k % 3]).to_string())
                .collect(),
            _ => (0..8).map(|k| k.to_string()).collect(),
        };
        for input in inputs {
            let mut reference = limited(Path::new(TESSERA));
            reference
                .arg("run")
                .arg(&source)
                .args(["--only", entry, "--json"]);
            let expected = call(&mut reference, tools, &input);
            for _ in 0..2 {
                let mut command = limited(&app);
                command.env_clear().arg("--json");
                if Path::new(HEAP).exists() {
                    command.env("LD_PRELOAD", HEAP).env(
                        "GLIBC_TUNABLES",
                        "glibc.malloc.check=3:glibc.malloc.perturb=165",
                    );
                }
                let actual = call(&mut command, Path::new(""), &input);
                assert_eq!(actual, expected, "{entry} {input}");
            }
        }
    }
}

pub(super) fn exhausted(root: &Path, build: impl Fn(&Path, &Path) -> Command) {
    let source =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tasks/native-channels.tes");
    let app = root.join("exhausted");
    let built = build(&source, &app)
        .args(["--only", "nested", "--native-tasks"])
        .output()
        .unwrap();
    success(&built);
    let (code, library) = (root.join("exhaust.c"), root.join("exhaust.so"));
    fs::write(&code, EXHAUST).unwrap();
    let compiled = Command::new("cc")
        .args(["-O1", "-w", "-fstack-clash-protection", "-shared", "-fPIC"])
        .arg(&code)
        .arg("-o")
        .arg(&library)
        .output()
        .unwrap();
    success(&compiled);
    let run = |json: bool| {
        let mut command = limited(&app);
        command.env("LD_PRELOAD", &library);
        call(command.args(json.then_some("--json")), Path::new(""), "0")
    };
    const MESSAGE: &str = "this task used all of its 1 MiB stack";
    let plain = run(false);
    assert_eq!(plain.status.code(), Some(1), "{plain:?}");
    assert!(plain.stdout.is_empty());
    assert_eq!(plain.stderr, format!("{MESSAGE}\n").as_bytes());
    let failure = run(true);
    assert_eq!(failure.status.code(), Some(1));
    let failure: Value = serde_json::from_slice(&failure.stderr).unwrap();
    assert_eq!(failure["class"], "resource_limit");
    assert_eq!(failure["operation"], "spawn");
    assert_eq!(failure["message"], MESSAGE);
}

/// What this runtime does not do yet is refused before anything is written.
pub(super) fn refused(root: &Path, build: impl Fn(&Path, &Path) -> Command) {
    let app = root.join("refused");
    let scope = |head: &str, body: &str, result: &str| {
        format!("use std.task as task\n{head}\n{body}\nmain() : () → {result} ← task.scope(run)\n")
    };
    const LATER: &str =
        "packaged tasks support scope, spawn, join, cancel, yield and channels of values";
    let cases = [
        (
            scope(
                "use std.io (printOrFail as print)",
                "run(unit) ← print(\"owner\")",
                "Unit",
            ),
            "printOrFail",
            LATER,
        ),
        (
            scope(
                "",
                "run(unit) ← task.mapConcurrent(2, x ↦ x + 1, map(x ↦ x, [1, 2]), [])",
                "Seq Int",
            ),
            "mapConcurrent",
            LATER,
        ),
        (
            scope(
                "",
                "run(unit) ←\n  c ← task.channel(1, encodeUtf8(\"\"))\n  task.receive(c.receiver)",
                "Option Bytes",
            ),
            "receive",
            "native collections cannot hold Bytes, IOError or streams",
        ),
    ];
    for (text, operation, why) in cases {
        let source = root.join("refused.tes");
        fs::write(&source, text).unwrap();
        for profile in ["--native-tasks", "--native-effects"] {
            let output = build(&source, &app)
                .args([profile, "--json"])
                .output()
                .unwrap();
            assert_eq!(output.status.code(), Some(1), "{operation}");
            let failure: Value = serde_json::from_slice(&output.stderr).unwrap();
            assert_eq!(failure["class"], "unsupported_target", "{failure}");
            assert_eq!(failure["operation"], operation, "{failure}");
            assert!(
                failure["message"].as_str().unwrap().contains(why),
                "{failure}"
            );
            assert!(!app.exists());
        }
    }
    let requirement = root.join("requirement.json");
    let mut older: Value = serde_json::from_slice(&fs::read(&requirement).unwrap()).unwrap();
    older["identity"]["features"]
        .as_array_mut()
        .unwrap()
        .retain(|feature| feature != "task-stacks-v1");
    fs::write(&requirement, older.to_string()).unwrap();
    let source =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tasks/native-channels.tes");
    let output = build(&source, &app)
        .args(["--only", "ordered", "--native-tasks"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let message = String::from_utf8_lossy(&output.stderr);
    assert!(
        message.contains("does not advertise structured tasks and channels"),
        "{message}"
    );
    assert!(!app.exists());
}
