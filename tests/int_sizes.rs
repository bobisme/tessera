//! A size is an Int, and an Int no longer overflows in `tessera run`
//! (bn-1rkna). So every operation that makes something of a given size must
//! refuse one that is too large before it takes the memory. These programs run
//! with an address space that holds none of the results.
#![cfg(target_os = "linux")]
use std::{fs, process::Command, thread};

/// In KiB. A list of 2^27 numbers alone needs three times as much.
const SPACE: &str = "1000000";
/// Holds the longest list that is allowed, of 2^26 numbers, but not much more.
const ONE_LIST: &str = "4000000";

/// Class and message of the failure, or the printed result. `n` is the size.
fn run(command: &str, size: &str, kind: &str, body: &str) -> (String, String) {
    run_in(SPACE, command, size, kind, body)
}

fn run_in(space: &str, command: &str, size: &str, kind: &str, body: &str) -> (String, String) {
    let source = format!(
        "use std.math (powerInt)\nuse std.seq as seq\nuse std.text as text\n\
         use std.bits as bits\nuse std.random as random\nuse std.bytes as bytes\n\
         use std.task as task\n\
         main() → {kind} ←\n  n ← {size}\n  {body}\n"
    );
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("p.tes");
    fs::write(&path, source).unwrap();
    let output = Command::new("sh")
        .args(["-c", "ulimit -c 0; ulimit -v \"$1\"; shift; exec \"$@\""])
        .args(["sh", space, env!("CARGO_BIN_EXE_tessera"), command])
        .arg(&path)
        .arg("--json")
        .output()
        .unwrap();
    let text = String::from_utf8(output.stderr).unwrap();
    if output.status.success() {
        return ("value".into(), String::from_utf8(output.stdout).unwrap());
    }
    assert_eq!(output.status.code(), Some(1), "{size}: {body}: {text}");
    let failure: serde_json::Value =
        serde_json::from_str(&text).unwrap_or_else(|e| panic!("{size}: {body}: {e}: {text}"));
    let part = |name: &str| failure[name].as_str().unwrap().to_owned();
    (part("class"), part("message"))
}

/// Every size, from the first that is too large for a list to one far beyond
/// 64 bits, must give the class and one of the messages.
fn refuse(kind: &str, class: &str, words: &[&str], bodies: &[&str]) {
    thread::scope(|scope| {
        for body in bodies {
            for power in [27, 40, 62, 63, 64, 200] {
                scope.spawn(move || {
                    let size = format!("powerInt(2, {power}) + 3");
                    let (found, message) = run("run", &size, kind, body);
                    assert_eq!(found, class, "{size}: {body}: {message}");
                    assert!(
                        words.iter().any(|words| message.contains(words)),
                        "{size}: {body}: {message}"
                    );
                });
            }
        }
    });
}

const LIST: &[&str] = &[
    "more than the limit of 67108864",
    "a range that needs numbers beyond 64 bits can have at most 4194304 items",
];

#[test]
fn repeats_and_padding_refuse_before_they_allocate() {
    refuse(
        "Int",
        "resource_limit",
        LIST,
        &[
            "length(seq.repeat(n, 1))",
            "length(seq.repeat(n, \"ab\"))",
            "length(text.repeat(\"ab\", n))",
            "length(text.padStart(\"ab\", n, 'x'))",
            "length(text.padEnd(\"ab\", n, 'x'))",
        ],
    );
}

#[test]
fn ranges_refuse_before_they_become_a_list() {
    refuse(
        "Int",
        "resource_limit",
        LIST,
        &[
            "length([..0..<n])",
            "length([..1..=n, 0])",
            "length(map(x ↦ x, -n..<n))",
            "length(map(x ↦ x, n..<n + n))",
            "length(parMap(x ↦ x, seq.range(0, n)))",
            "length(scan((a, x) ↦ a + x, 0, 0..<n))",
            "length(sort(0..<n))",
            "length(reverse(0..<n))",
            "length(seq.enumerate(0..<n))",
        ],
    );
}

/// Each part is allowed, and all of them together are not.
#[test]
fn joined_parts_are_counted_while_they_are_made() {
    let body = "length(seq.flatMap(x ↦ seq.repeat(1000000, x), 0..<n))";
    let (class, message) = run_in(ONE_LIST, "run", "1000000", "Int", body);
    assert_eq!(class, "resource_limit", "{message}");
    assert!(
        message.contains("a list of at least 68000000 items, more than the limit of 67108864"),
        "{message}"
    );
}

#[test]
fn shifts_and_powers_refuse_before_they_allocate() {
    refuse(
        "Int",
        "resource_limit",
        &["this Int needs more than 16777216 bits"],
        &[
            "bits.shiftLeft(1, n)",
            "bits.shiftLeft(-3, n)",
            "powerInt(3, n)",
            "powerInt(-2, n)",
            "bits.countOnes(bits.shiftLeft(1, n))",
        ],
    );
    let huge = "powerInt(2, 200)";
    for (body, expected) in [
        ("bits.shiftRight(5, n)", "⟨result: 0⟩\n"),
        ("bits.shiftRight(-5, n)", "⟨result: -1⟩\n"),
        ("bits.shiftLeft(0, n)", "⟨result: 0⟩\n"),
        ("powerInt(1, n)", "⟨result: 1⟩\n"),
    ] {
        assert_eq!(run("run", huge, "Int", body).1, expected, "{body}");
    }
}

/// These refuse a size for a reason of their own.
#[test]
fn other_sizes_have_a_limit_of_their_own() {
    let all = |class, words: &[&str], kind, body| refuse(kind, class, words, &[body]);
    all(
        "precondition",
        &["split count must be in 0..=1000000"],
        "Int",
        "length(random.split(random.key(1), n))",
    );
    all(
        "precondition",
        &["task concurrency limit must be between 1 and 256"],
        "Seq Int",
        "task.mapConcurrent(n, x ↦ x, [1, 2], [])",
    );
}

/// A builder takes no memory for its limit, and a slice none beyond its list.
#[test]
fn a_limit_is_no_allocation() {
    let huge = "powerInt(2, 200)";
    for body in [
        "match bytes.builder(n)\n    Ok(_) → true\n    Err(_) → false",
        "match text.builder(n)\n    Ok(_) → true\n    Err(_) → false",
        "length(seq.take(n, seq.range(0, 5))) = 5",
        "length(seq.drop(n, seq.range(0, 5))) = 0",
        "seq.get(n, seq.range(0, 5)) = None",
    ] {
        let (_, printed) = run("run", huge, "Bool", body);
        assert_eq!(printed, "⟨result: true⟩\n", "{body}");
    }
}

/// `inspect` shows every step, and makes no list for one either.
#[test]
fn inspect_refuses_them_too() {
    for body in ["length(seq.repeat(n, 1))", "length([..0..<n])"] {
        for power in [27, 62, 200] {
            let size = format!("powerInt(2, {power})");
            let (class, message) = run("inspect", &size, "Int", body);
            assert_eq!(class, "resource_limit", "{size}: {body}: {message}");
        }
    }
}
