//! `tessera check` must accept every example that `tessera run` accepts.
//!
//! New files in `examples/` are covered without editing this test. `KNOWN` lists
//! the examples `check` still rejects. It can only shrink: a listed example that
//! starts to pass, or fails for another reason, fails the test.

use std::{
    collections::{BTreeMap, BTreeSet},
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

const BIN: &str = env!("CARGO_BIN_EXE_tessera");
const ROOT: &str = env!("CARGO_MANIFEST_DIR");

/// Examples rejected for one reason, and the bone that will fix it.
struct Known {
    bone: &'static str,
    message: &'static str,
    examples: &'static [(&'static str, Run)],
}

/// How to show that `run` accepts an example.
enum Run {
    /// Values for `--dims` (or none), and how many ones to supply as input.
    Ones(&'static str, usize),
    /// Why this test cannot run it.
    Skip(&'static str),
}
use Run::{Ones, Skip};

const SIMULATED: Run = Skip("needs virtual providers; tests/order_service.rs runs it");

const KNOWN: &[Known] = &[
    Known {
        bone: "bn-12se",
        message: "expected ←, found ':'",
        examples: &[
            ("attention-step", Ones("b=2,t=2,m=2,h=2,d=2", 52)),
            ("attention", Ones("b=2,h=2,q=2,d=2,k=2,v=2", 48)),
            (
                "batched-symbolic",
                Ones("batch=2,context=2,v=2,d=2,f=2", 2088),
            ),
            ("batched", Ones("t=256,v=2,d=2,f=2", 2968)),
            ("batches", Ones("batch=2,rows=2,cols=2", 8)),
            ("bytes", Ones("", 2)),
            ("channels", Ones("h=2,w=2", 12)),
            ("char-lm", Ones("t=2,v=2,d=2", 28)),
            ("decoder", Ones("t=2,v=2,d=2,f=2", 280)),
            ("energy", Ones("n=2", 2)),
            ("gpu-fit", Ones("rows=2,cols=2", 10)),
            ("gpu-gradient", Ones("n=2", 4)),
            ("gpu-mlp", Ones("n=2,d=2,h=2,k=2", 16)),
            ("gpu-product", Ones("m=2,k=2,n=2", 8)),
            ("gradient", Ones("n=2,d=2", 8)),
            ("gram", Ones("rows=2,features=2", 4)),
            ("matmul", Ones("m=2,k=2,n=2", 8)),
            ("real-product", Ones("m=2,k=2,n=2", 8)),
            ("row-bias", Ones("rows=2,cols=2", 6)),
            ("scores", Ones("b=2,q=2,d=2,k=2", 16)),
            ("self-attention", Ones("b=2,t=2,m=2,h=2,d=2", 44)),
            ("stacked", Ones("t=2,v=2,d=2,f=2", 1056)),
            ("trace", Ones("n=2", 4)),
            ("typed-mean", Ones("", 2)),
            ("typed", Ones("", 8)),
        ],
    },
    Known {
        bone: "bn-3n1m",
        message: "indexed operations require a composite plan or scalar report",
        examples: &[
            ("analyze", Ones("", 8)),
            ("dispersion", Ones("", 8)),
            ("distance", Ones("", 8)),
            ("interaction", Ones("", 8)),
            ("moments", Ones("", 8)),
            ("peaks", Ones("", 8)),
            ("separable", Ones("", 8)),
            ("trends", Ones("", 8)),
        ],
    },
    Known {
        bone: "bn-e5kp",
        message: "unknown stage windowSum",
        examples: &[("overlap", Ones("", 40)), ("smooth", Ones("", 100))],
    },
    Known {
        bone: "bn-e5kp",
        message: "linked scalar execution requires an explicit signature",
        examples: &[
            ("order_service", SIMULATED),
            ("order_service_duplicate", SIMULATED),
        ],
    },
];

fn run(mut command: Command, input: &str) -> (bool, String) {
    let mut child = command
        .current_dir(ROOT)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // A program that rejects its arguments exits without reading its input.
    let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
    let output = child.wait_with_output().unwrap();
    let text = [output.stdout, output.stderr].concat();
    (
        output.status.success(),
        String::from_utf8_lossy(&text).into_owned(),
    )
}

fn first_diagnostic(output: &str) -> &str {
    output
        .lines()
        .find(|line| {
            !line.trim().is_empty()
                && !line.starts_with("Status:")
                && !line.contains("failed checking")
        })
        .unwrap_or("(no output)")
}

fn examples() -> BTreeSet<String> {
    std::fs::read_dir(Path::new(ROOT).join("examples"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|kind| kind == "tes"))
        .map(|path| path.file_stem().unwrap().to_str().unwrap().to_owned())
        .collect()
}

#[test]
fn check_accepts_every_example_not_listed_as_known() {
    let mut known = BTreeMap::new();
    for group in KNOWN {
        for (name, _) in group.examples {
            assert!(
                known.insert(*name, group).is_none(),
                "{name} is listed twice"
            );
        }
    }
    let examples = examples();
    let mut problems = Vec::new();
    for name in known.keys().filter(|name| !examples.contains(**name)) {
        problems.push(format!("{name}: listed in KNOWN, but the file is gone"));
    }
    for name in &examples {
        let file = format!("examples/{name}.tes");
        let mut command = Command::new(BIN);
        command.args(["check", &file, "--no-lean"]);
        let (accepted, output) = run(command, "");
        match (accepted, known.get(name.as_str())) {
            (true, None) => {}
            (true, Some(group)) => problems.push(format!(
                "{file}: now checks; remove it from KNOWN ({})",
                group.bone
            )),
            (false, Some(group)) if output.contains(group.message) => {}
            (false, Some(group)) => problems.push(format!(
                "tessera check {file} --no-lean: expected \"{}\" ({}), got: {}",
                group.message,
                group.bone,
                first_diagnostic(&output)
            )),
            (false, None) => problems.push(format!(
                "tessera check {file} --no-lean: {}",
                first_diagnostic(&output)
            )),
        }
    }
    assert!(problems.is_empty(), "\n{}", problems.join("\n"));
}

/// Keeps `KNOWN` honest: these are disagreements, not broken examples.
#[test]
fn run_accepts_the_examples_check_rejects() {
    let mut problems = Vec::new();
    for (name, how) in KNOWN.iter().flat_map(|group| group.examples) {
        let (dims, count) = match how {
            Ones(dims, count) => (*dims, *count),
            Skip(reason) => {
                println!("skipped {name}: {reason}");
                continue;
            }
        };
        let file = format!("examples/{name}.tes");
        let mut command = Command::new(BIN);
        command.args(["run", &file]);
        if !dims.is_empty() {
            command.args(["--dims", dims]);
        }
        let (accepted, output) = run(command, &"1\n".repeat(count));
        if !accepted {
            problems.push(format!(
                "tessera run {file} --dims '{dims}' with {count} ones: {}",
                first_diagnostic(&output)
            ));
        }
    }
    assert!(problems.is_empty(), "\n{}", problems.join("\n"));
}

/// The `tessera run` commands in the example index, as a reader would paste them.
fn documented_commands() -> Vec<String> {
    let index = std::fs::read_to_string(Path::new(ROOT).join("examples/README.md")).unwrap();
    index
        .lines()
        .filter(|line| line.starts_with('|'))
        .flat_map(|line| line.split('`').skip(1).step_by(2))
        .filter(|code| code.contains("tessera run examples/"))
        .map(|code| code.replace("\\|", "|"))
        .collect()
}

#[cfg(unix)]
#[test]
fn documented_run_commands_succeed() {
    let commands = documented_commands();
    assert!(
        commands.len() >= 20,
        "found only {} commands; did the format of examples/README.md change?",
        commands.len()
    );
    let bin = Path::new(BIN).parent().unwrap().to_str().unwrap();
    let path = format!("{bin}:{}", std::env::var("PATH").unwrap());
    let mut problems = Vec::new();
    for text in &commands {
        let mut command = Command::new("sh");
        command.args(["-c", text]).env("PATH", &path);
        let (accepted, output) = run(command, "");
        if !accepted {
            problems.push(format!("{text}: {}", first_diagnostic(&output)));
        }
    }
    assert!(problems.is_empty(), "\n{}", problems.join("\n"));
}
