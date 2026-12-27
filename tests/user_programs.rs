//! Ordinary programs, written from README.md, WRITING.md and GUIDE.md alone. Each
//! mixes several parts of the language. `tessera run` and both native backends
//! have to agree with each other and with the outcome in the file beside the
//! program: status, output, the report with `--json`, and the files that it
//! leaves.
//!
//! To write the outcomes again, after a change that should change them:
//!
//! ```sh
//! TESSERA_WRITE_USER_PROGRAMS=1 cargo nextest run --test user_programs
//! ```
//!
//! `python3 tests/freeze.py` does this, and the same for the backend gate. It
//! writes nothing for a program whose engines disagree. For a new program, add
//! `NAME.tes` and a `NAME.json` whose cases have only `arguments` and, if they need
//! them, `input` and `files`.
#![cfg(all(
    feature = "native-images",
    target_os = "linux",
    target_env = "gnu",
    target_arch = "x86_64"
))]

#[path = "support/packaged.rs"]
mod packaged;

use serde_json::{Map, Value, json};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::Command,
};

const FOLDER: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/user-programs");
const TESSERA: &str = env!("CARGO_BIN_EXE_tessera");
const INT_LIMIT: &str = "this Int needs more than 64 bits, the limit of native builds";

/// A text, or a list of bytes that are not one.
fn bytes(value: &Value) -> Vec<u8> {
    match value {
        Value::String(text) => text.clone().into_bytes(),
        Value::Array(bytes) => bytes.iter().map(|b| b.as_u64().unwrap() as u8).collect(),
        _ => vec![],
    }
}

fn value(bytes: Vec<u8>) -> Value {
    String::from_utf8(bytes).map_or_else(|error| json!(error.into_bytes()), Value::from)
}

fn files(folder: &Path) -> Map<String, Value> {
    let entries = fs::read_dir(folder).unwrap().map(|entry| entry.unwrap());
    let named = entries.map(|entry| {
        let name = entry.file_name().into_string().unwrap();
        (name, value(fs::read(entry.path()).unwrap()))
    });
    named.collect::<BTreeMap<_, _>>().into_iter().collect()
}

/// Run one case in a fresh folder, with `--json` for a report that has places.
fn outcome(command: &[&str], case: &Value, json: bool) -> Value {
    let folder = tempfile::tempdir().unwrap();
    let given = case["files"].as_object().cloned().unwrap_or_default();
    for (name, content) in &given {
        fs::write(folder.path().join(name), bytes(content)).unwrap();
    }
    let mut arguments: Vec<_> = (case["arguments"].as_array().unwrap().iter())
        .map(|argument| argument.as_str().unwrap())
        .collect();
    if json {
        // What follows `--` belongs to the program.
        let end = arguments.iter().position(|argument| *argument == "--");
        arguments.insert(end.unwrap_or(arguments.len()), "--json");
    }
    let mut limited = packaged::limited(Path::new(command[0]));
    limited
        .args(&command[1..])
        .args(arguments)
        .current_dir(folder.path());
    let input = String::from_utf8(bytes(&case["input"])).expect("put bytes into a file");
    let output = packaged::call(&mut limited, &input);
    let text = |bytes: &[u8]| {
        packaged::text(bytes)
            .replace(&format!("{FOLDER}/"), "")
            .lines()
            // `run` finds these again each time, and a build says them once.
            .filter(|line| !line.contains(" shadows an edition 1 prelude name"))
            .map(|line| format!("{line}\n"))
            .collect::<String>()
    };
    let mut outcome = json!({
        "status": output.status.code(),
        "stdout": text(&output.stdout),
        "stderr": text(&output.stderr),
    });
    let after = files(folder.path());
    if after != given {
        outcome["after"] = after.into();
    }
    outcome
}

/// Put what a run says with `--json` into its outcome without: only the report
/// of a failure.
fn add(outcome: &mut Map<String, Value>, run: &Value, json: bool) {
    if !json {
        outcome.extend(run.as_object().unwrap().clone());
    } else if run["status"] != 0 {
        let report = serde_json::from_str(run["stderr"].as_str().unwrap());
        outcome.insert("report".into(), report.unwrap());
    }
}

/// What is wrong with a program, one line for each finding.
fn wrong(source: &Path, write: bool) -> Vec<String> {
    let name = source.file_stem().unwrap().to_str().unwrap();
    let expected = source.with_extension("json");
    let mut cases: Vec<Value> =
        serde_json::from_str(&fs::read_to_string(&expected).unwrap()).unwrap();
    let program = source.to_str().unwrap();
    let builds = tempfile::tempdir().unwrap();
    let mut binaries = vec![];
    for backend in packaged::backends() {
        let binary = builds.path().join(backend);
        let mut build = Command::new(TESSERA);
        build.args(["build", program, "--backend", backend, "-o"]);
        let output = packaged::call(build.arg(&binary), "");
        if !output.status.success() {
            let said = packaged::text(&output.stderr);
            return vec![format!("{name}: {backend} refuses it: {said}")];
        }
        binaries.push((backend, binary));
    }
    let mut found = vec![];
    for (number, case) in (1..).zip(&mut cases) {
        let (mut both, mut builds) = (Map::new(), Map::new());
        for json in [false, true] {
            let run = outcome(&[TESSERA, "run", program], case, json);
            // A case with `"beyond_64_bits": true` has an Int with which `run` goes
            // on and a build stops, until builds have large Ints (bn-ox7c5). What
            // builds do then is in `builds`.
            // A `tessera` with large Ints for native programs has no such case.
            let limited = case["beyond_64_bits"] == true && !cfg!(tessera_second_run);
            let mut stops = vec![];
            for (backend, binary) in &binaries {
                let native = outcome(&[binary.to_str().unwrap()], case, json);
                if limited {
                    let said = native["stderr"].as_str().unwrap();
                    if native == run || !said.contains(INT_LIMIT) {
                        found.push(format!(
                            "{name}, case {number}: {backend} does not stop at 64 bits\n{native:#}"
                        ));
                    }
                    stops.push(native);
                } else if native != run {
                    found.push(format!(
                        "{name}, case {number}: {backend}\n{native:#}\nbut run\n{run:#}"
                    ));
                }
            }
            if stops.windows(2).any(|pair| pair[0] != pair[1]) {
                found.push(format!(
                    "{name}, case {number}: backends differ\n{stops:#?}"
                ));
            }
            add(&mut both, &run, json);
            if let Some(stop) = stops.first() {
                add(&mut builds, stop, json);
            }
        }
        if !builds.is_empty() {
            both.insert("builds".into(), builds.into());
        }
        let case = case.as_object_mut().unwrap();
        if cfg!(tessera_second_run)
            && let Some(builds) = case.get("builds")
        {
            // Only a `tessera` without large Ints can say whether this is right.
            both.insert("builds".into(), builds.clone());
        }
        let mut frozen = Map::new();
        for key in ["status", "stdout", "stderr", "report", "after", "builds"] {
            frozen.extend(case.remove(key).map(|value| (key.to_owned(), value)));
        }
        if !write && frozen != both {
            let (frozen, both) = (Value::from(frozen), Value::from(both.clone()));
            found.push(format!(
                "{name}, case {number}: all give\n{both:#}\nbut {name}.json has\n{frozen:#}"
            ));
        }
        case.extend(both);
    }
    if write && found.is_empty() {
        let text = serde_json::to_string_pretty(&cases).unwrap() + "\n";
        fs::write(expected, text).unwrap();
    }
    found
}

fn check(group: &str) {
    let write = std::env::var_os("TESSERA_WRITE_USER_PROGRAMS").is_some();
    let entries = fs::read_dir(Path::new(FOLDER).join(group)).unwrap();
    let mut sources: Vec<PathBuf> = entries.map(|entry| entry.unwrap().path()).collect();
    sources.retain(|path| path.extension().is_some_and(|end| end == "tes"));
    sources.sort();
    assert!(!sources.is_empty());
    let found = packaged::spread(&sources, 8, |source| wrong(source, write)).concat();
    assert!(found.is_empty(), "{}", found.join("\n\n"));
}

/// Text, regular expressions, JSON and CSV.
#[test]
fn text_and_data() {
    check("text");
}

/// Statistics, matrices, `std.math` and random keys.
#[test]
fn numbers_and_simulations() {
    check("numbers");
}

/// Trees, tables, puzzles and state machines.
#[test]
fn structures_and_games() {
    check("structures");
}

/// Files, arguments, input, tasks, channels and brackets.
#[test]
fn files_and_tasks() {
    check("effects");
}

#[test]
fn every_program_is_in_a_group() {
    let groups = fs::read_dir(FOLDER).unwrap();
    let mut names: Vec<_> = groups.map(|entry| entry.unwrap().file_name()).collect();
    names.sort();
    assert_eq!(names, ["effects", "numbers", "structures", "text"]);
}
