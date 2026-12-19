use std::{env, fs, io, process::ExitCode};
mod worker;
use tessera::verification::Session;

const CHECK_USAGE: &str = "usage: tessera check (PROGRAM.tes ... | --batch) [--input FILE] [--against REFERENCE.tes] [--find-failure] [--no-lean | --explain-reuse]";

fn load(path: &str) -> Result<tessera::Graph, String> {
    let source = fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
    tessera::parse(&source).map_err(|e| format!("{path}: {e}"))
}

fn check(args: &[String]) -> Result<(), String> {
    let mut files = Vec::new();
    let mut batch = false;
    let mut proof = true;
    let mut explain = false;
    let mut find_failure = false;
    let mut input = None;
    let mut reference = None;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--batch" => batch = true,
            "--no-lean" => proof = false,
            "--explain-reuse" => explain = true,
            "--find-failure" => find_failure = true,
            "--input" if input.is_none() => input = Some(args.next().ok_or(CHECK_USAGE)?),
            "--against" if reference.is_none() => {
                reference = Some(load(args.next().ok_or(CHECK_USAGE)?)?)
            }
            path if !path.starts_with('-') => files.push(path.to_owned()),
            _ => return Err(CHECK_USAGE.into()),
        }
    }
    if batch != files.is_empty()
        || (batch && input.is_some_and(|s| s == "-"))
        || (explain && !proof)
    {
        return Err(CHECK_USAGE.into());
    }
    let input = input.map(|s| read_input(s)).transpose()?;
    let mut session = Session::new(worker::LeanBackend::default());
    let mut failures = 0;
    let mut one = |path: &str| {
        println!("{path}");
        let graph = match load(path) {
            Ok(graph) => graph,
            Err(e) => {
                eprintln!("{e}");
                println!("Status: failed");
                failures += 1;
                return;
            }
        };
        let analysis = graph.analyze();
        print!("{}{analysis}", graph.signature());
        let mut failed = analysis.safety == tessera::Safety::Impossible || analysis.unresolved > 0;
        if find_failure {
            match graph.find_failure() {
                Ok(message) => println!("{message}"),
                Err(message) => {
                    println!("{message}");
                    failed = true;
                }
            }
        }
        if let Some(xs) = &input {
            match graph.run(xs.clone(), false) {
                Ok(value) => println!("Sample passed: {value}"),
                Err(e) => {
                    println!("Sample failed: {e}");
                    failed = true;
                }
            }
        }
        if let Some(other) = &reference {
            match graph.compare(other, input.as_deref()) {
                Ok(message) => println!("{message}"),
                Err(e) => {
                    println!("{e}");
                    failed = true;
                }
            }
        }
        let eligible = !graph.obligations().is_empty();
        if !eligible {
            println!("Lean: no eligible prefix obligations.");
        } else {
            println!("{}", graph.plan(false));
        }
        if proof {
            match session.check(&graph) {
                Ok(report) => {
                    if eligible {
                        println!(
                            "Lean: checked ordered prefixes and strict failure (list model only; {} reused).",
                            report.retained + report.restored
                        );
                    }
                    if explain {
                        print!("{report}");
                    }
                }
                Err(e) => {
                    println!(
                        "Lean: unconfirmed ({e}). Requires Lean 4.36.0; use --no-lean to skip."
                    );
                    session = Session::new(worker::LeanBackend::default());
                    failed = true;
                }
            }
        } else if eligible {
            println!("Lean: skipped (--no-lean).");
        }
        failures += usize::from(failed);
        println!(
            "Status: {}",
            if failed {
                "failed"
            } else {
                "requested checks passed"
            }
        );
    };
    if batch {
        for line in io::stdin().lines() {
            let path = line.map_err(|e| e.to_string())?;
            if !path.is_empty() {
                one(&path);
            }
        }
    } else {
        for path in files {
            one(&path);
        }
    }
    if failures == 0 {
        Ok(())
    } else {
        Err(format!("{failures} program(s) failed checking"))
    }
}

fn execute() -> Result<String, String> {
    let args: Vec<_> = env::args().skip(1).collect();
    let usage = "usage: tessera (run|inspect) PROGRAM.tes [INPUT|-]\n       tessera plan PROGRAM.tes [--lean]\n       tessera check PROGRAM.tes [--input FILE] [--against REFERENCE.tes] [--find-failure] [--no-lean | --explain-reuse]";
    if !(2..=3).contains(&args.len()) || !matches!(args[0].as_str(), "run" | "inspect" | "plan") {
        return Err(usage.into());
    }
    let path = &args[1];
    let graph = load(path)?;
    if args[0] == "plan" {
        return match args.get(2).map(String::as_str) {
            None => Ok(graph.plan(false)),
            Some("--lean") => Ok(graph.plan(true)),
            _ => Err(usage.into()),
        };
    }
    let file = args.get(2).map(String::as_str).unwrap_or("-");
    graph
        .run(read_input(file)?, args[0] == "inspect")
        .map_err(|e| format!("{path}: {e}"))
}

fn read_input(file: &str) -> Result<Vec<i64>, String> {
    let raw = match file {
        "-" => io::read_to_string(io::stdin()),
        path => fs::read_to_string(path),
    }
    .map_err(|e| format!("input {file}: {e}"))?;
    let mut input = Vec::new();
    for (i, line) in raw.lines().enumerate() {
        for word in line.split_whitespace() {
            input.push(
                word.parse().map_err(|_| {
                    format!("input {file} line {}: expected i64, got '{word}'", i + 1)
                })?,
            );
        }
    }
    Ok(input)
}

fn main() -> ExitCode {
    if env::args().nth(1).as_deref() == Some("check") {
        return match check(&env::args().skip(2).collect::<Vec<_>>()) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("{e}");
                ExitCode::FAILURE
            }
        };
    }
    match execute() {
        Ok(text) => {
            println!("{text}");
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("{err}");
            ExitCode::FAILURE
        }
    }
}
