use std::{
    fs,
    io::{self, Read, Write},
    path::Path,
    process::ExitCode,
};
use tessera::cases::{
    Case, MAX_CASE_BYTES, PropertyCase, PublicPropertySource, PublicSource, is_property_case,
};

const USAGE: &str = "usage: tessera case generate PROGRAM.tes --public [--draw N]\n       tessera case property PATH --public [--seed N]\n       tessera case (replay|shrink) PATH CASE.json --public\n       tessera case repair --help\n       tessera case roundtrip (replay|promote|check) --help\n       tessera case plans replay CASE.json";

pub fn repair(args: &[String]) -> Result<ExitCode, String> {
    const USAGE: &str = "usage: tessera case repair BASELINE CANDIDATE REFERENCE FIXTURES.json --public\n       tessera case repair --generate BASELINE REFERENCE FIXTURES.json --public";
    if matches!(args, [flag] if flag == "--help") {
        println!("{USAGE}");
        return Ok(ExitCode::SUCCESS);
    }
    let [baseline, candidate, reference, fixtures, grant] = args else {
        return Err(USAGE.into());
    };
    if grant != "--public" {
        return Err(USAGE.into());
    }
    if !Path::new(fixtures).is_file() {
        return Err("repair fixtures must be a local regular file".into());
    }
    let bytes = load_case(fixtures)?;
    if baseline == "--generate" {
        let report =
            tessera::cases::repair::generate(Path::new(candidate), Path::new(reference), &bytes)?;
        return write_report(&report, report.passed());
    }
    let report = tessera::cases::repair::check(
        Path::new(baseline),
        Path::new(candidate),
        Path::new(reference),
        &bytes,
    )?;
    write_report(&report, report.passed())
}

fn write_report(report: &impl serde::Serialize, passed: bool) -> Result<ExitCode, String> {
    let mut out = io::stdout().lock();
    serde_json::to_writer_pretty(&mut out, report).map_err(|error| error.to_string())?;
    writeln!(out).map_err(|error| error.to_string())?;
    Ok(if passed {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

pub fn run(args: &[String]) -> Result<String, String> {
    match args {
        [cmd, rest @ ..] if cmd == "roundtrip" => crate::roundtrip_cli::case(rest),
        [cmd, rest @ ..] if cmd == "plans" => crate::plan_test_cli::case(rest),
        [cmd, program, grant] if cmd == "generate" && grant == "--public" => {
            Case::generate(&PublicSource::load(program)?, None)?.to_json()
        }
        [cmd, program, grant, flag, draw]
            if cmd == "generate" && grant == "--public" && flag == "--draw" =>
        {
            let draw = draw.parse().map_err(|_| "invalid generator draw index")?;
            Case::generate(&PublicSource::load(program)?, Some(draw))?.to_json()
        }
        [cmd, path, grant] if cmd == "property" && grant == "--public" => {
            PropertyCase::generate(&PublicPropertySource::load(path)?, 0)?.to_json()
        }
        [cmd, path, grant, flag, seed]
            if cmd == "property" && grant == "--public" && flag == "--seed" =>
        {
            let seed = seed.parse().map_err(|_| "invalid property seed")?;
            PropertyCase::generate(&PublicPropertySource::load(path)?, seed)?.to_json()
        }
        [cmd, program, case, grant]
            if matches!(cmd.as_str(), "replay" | "shrink") && grant == "--public" =>
        {
            let bytes = load_case(case)?;
            if is_property_case(&bytes)? {
                let case = PropertyCase::from_json(&bytes)?;
                let source = PublicPropertySource::load(program)?;
                if cmd == "shrink" {
                    return case.shrink(&source)?.to_json();
                }
                case.replay(&source)?;
                return Ok(replayed(case.is_minimized()));
            }
            let case = Case::from_json(&bytes)?;
            let source = PublicSource::load(program)?;
            if cmd == "shrink" {
                return case.shrink(&source)?.to_json();
            }
            case.replay(&source)?;
            Ok(replayed(case.is_minimized()))
        }
        _ => Err(USAGE.into()),
    }
}

fn replayed(minimized: bool) -> String {
    if minimized {
        "Reproduced expected failure for the original and minimized inputs."
    } else {
        "Reproduced expected failure for the original input."
    }
    .into()
}

fn load_case(path: &str) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    fs::File::open(path)
        .map_err(|_| "could not open case file")?
        .take(MAX_CASE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "could not read case file")?;
    Ok(bytes)
}
