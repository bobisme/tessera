use std::{env, fs, io, process::ExitCode};

fn execute() -> Result<String, String> {
    let args: Vec<_> = env::args().skip(1).collect();
    let usage = "usage: tessera (run|inspect) PROGRAM.tes [INPUT|-]\n       tessera plan PROGRAM.tes [--lean]";
    if !(2..=3).contains(&args.len()) || !matches!(args[0].as_str(), "run" | "inspect" | "plan") {
        return Err(usage.into());
    }
    let path = &args[1];
    let source = fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
    let graph = tessera::parse(&source).map_err(|e| format!("{path}: {e}"))?;
    if args[0] == "plan" {
        return match args.get(2).map(String::as_str) {
            None => Ok(graph.plan(false)),
            Some("--lean") => Ok(graph.plan(true)),
            _ => Err(usage.into()),
        };
    }
    let file = args.get(2).map(String::as_str).unwrap_or("-");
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
    graph
        .run(input, args[0] == "inspect")
        .map_err(|e| format!("{path}: {e}"))
}

fn main() -> ExitCode {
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
