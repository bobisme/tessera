//! Packaged file streams that a program makes more than once: in folds, loops,
//! maps, branches and shared bodies, inside an open file and around a bracket.

#[path = "support/packaged.rs"]
mod packaged;

use packaged::{Packaged, Program, call, limited, text};
use serde_json::json;
use std::{fs, path::Path, process::Command};

const LOOPS: &str = "tests/fixtures/native-deployment/stream-loops.tes";
const PULLS: &str = "tests/fixtures/native-deployment/file-pulls.tes";

/// Files that exist, one that does not, and `other`, which has no grant.
fn files(root: &Path) -> Vec<String> {
    let root = root.join("files");
    fs::create_dir_all(root.join("sub")).unwrap();
    let files: [(&str, &[u8]); 4] = [
        ("data", b"alpha,1\nbeta,2\n"),
        ("sub/data", b"xyz"),
        ("empty", b""),
        ("bad", b"\xff\xfe"),
    ];
    for (name, bytes) in files {
        fs::write(root.join(name), bytes).unwrap();
    }
    let granted = ["data", "sub/data", "empty", "bad", "absent"];
    let reads = granted.iter().map(|name| format!("--read={name}"));
    std::iter::once(format!("--fs-root={}", root.display()))
        .chain(reads)
        .collect()
}

fn program<'a>(name: &'a str, source: &str, grants: &'a [String]) -> Program<'a> {
    Program {
        name,
        source: source.into(),
        only: None,
        stock: false,
        fusion: false,
        effects: true,
        flags: &[],
        grants,
        at_limit: false,
        second_run: false,
    }
}

fn compare_loops(cases: &[&str]) {
    let packaged = Packaged::new();
    let grants = files(packaged.dir.path());
    let paths = ["data", "sub/data", "empty", "bad", "absent", "other", "sub"];
    let inputs: Vec<_> = cases
        .iter()
        .flat_map(|case| {
            [
                json!([case, paths, 3]).to_string(),
                json!([case, ["data", "empty"], 1]).to_string(),
            ]
        })
        .collect();
    let inputs: Vec<_> = inputs.iter().map(|input| ("", input.as_str())).collect();
    packaged.compare(&program("loops", LOOPS, &grants), &inputs);
}

#[test]
fn streams_in_folds_and_maps_match_the_interpreter() {
    compare_loops(&["first error", "values", "mapped", "either", "grid"]);
}

#[test]
fn unread_streams_and_failures_match_the_interpreter() {
    compare_loops(&[
        "unread",
        "dropped",
        "until",
        "divided",
        "shrinking",
        "negative",
    ]);
}

#[test]
fn streams_around_files_and_brackets_match_the_interpreter() {
    compare_loops(&["around", "within", "bracketed"]);
}

#[test]
fn a_fold_reads_more_files_than_may_be_open() {
    let packaged = Packaged::new();
    let mut grants = files(packaged.dir.path());
    let many: Vec<_> = (0..100).map(|n| format!("many{n}")).collect();
    for name in &many {
        fs::write(packaged.dir.path().join("files").join(name), "ab").unwrap();
        grants.push(format!("--read={name}"));
    }
    let pulls = program("pulls", PULLS, &grants);
    let inputs = [
        json!([[]]),
        json!([["data", "sub/data", "bad"]]),
        json!([["data", "absent", "other"]]),
        json!([["data", "other", "absent"]]),
        json!([["data", "empty"]]),
    ]
    .map(|input| input.to_string());
    packaged.compare(&pulls, &inputs.each_ref().map(|input| ("", input.as_str())));

    for backend in packaged::backends() {
        // `compare` built it.
        let binary = packaged.dir.path().join(format!("pulls-{backend}"));
        let mut command = Command::new("sh");
        command
            .args(["-c", "ulimit -n 16 && exec timeout 120 \"$0\" \"$@\""])
            .arg(&binary)
            .args(&grants);
        let output = call(&mut command, &json!([many]).to_string());
        assert_eq!(text(&output.stdout), "⟨result: Ok(200)⟩\n", "{output:?}");
    }
}

/// The paths alone would need more than the 4 GiB that the program may use.
#[test]
fn a_stream_that_nothing_reads_ends_with_its_turn() {
    let packaged = Packaged::new();
    let grants = files(packaged.dir.path());
    let loops = program("loops", LOOPS, &grants);
    let path = "p".repeat(50_000);
    for backend in packaged::backends() {
        let (built, binary) = packaged.build(&loops, backend);
        assert!(built.status.success(), "{backend}: {built:?}");
        for case in ["unread", "dropped"] {
            let input = json!([case, [path], 100_000]).to_string();
            let output = call(limited(&binary).arg("--stdout").args(&grants), &input);
            assert_eq!(
                text(&output.stdout),
                "⟨result: Ok(\"100000\")⟩\n",
                "{backend} {case}: {}",
                text(&output.stderr)
            );
        }
    }
}
