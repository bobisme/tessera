use std::{
    io::{Read, Write},
    path::Path,
    process::ExitCode,
};
use tessera::testing::plans::{self, Case, MAX_CASE_BYTES};

const USAGE: &str = "usage: tessera test --plans [--seed N] [--draws N] [--save FILE]";
const CASE_USAGE: &str = "usage: tessera case plans replay CASE.json";

pub fn symmetry(args: &[String]) -> Result<ExitCode, String> {
    const USAGE: &str = "usage: tessera test --plan-symmetry";
    match args {
        [flag] if flag == "--help" => {
            println!("{USAGE}");
            Ok(ExitCode::SUCCESS)
        }
        [] => {
            let report = plans::symmetry::run()?;
            println!(
                "{}",
                serde_json::to_string_pretty(&report).map_err(|err| err.to_string())?
            );
            Ok(if report.passed() {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            })
        }
        _ => Err(USAGE.into()),
    }
}

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    if matches!(args, [flag] if flag == "--help") {
        println!("{USAGE}");
        return Ok(ExitCode::SUCCESS);
    }
    let (mut seed, mut draws, mut destination) = (None, None, None);
    let (pairs, remainder) = args.as_chunks::<2>();
    if !remainder.is_empty() {
        return Err(USAGE.into());
    }
    for [flag, value] in pairs {
        match flag.as_str() {
            "--seed" if seed.is_none() => {
                seed = Some(value.parse().map_err(|_| "expected a u64 plan seed")?);
            }
            "--draws" if draws.is_none() => {
                draws = Some(value.parse().map_err(|_| "expected a plan draw count")?);
            }
            "--save" if destination.is_none() && !value.starts_with('-') => {
                destination = Some(Path::new(value));
            }
            _ => return Err(USAGE.into()),
        }
    }
    let (seed, draws) = (seed.unwrap_or(0), draws.unwrap_or(256));
    let (pure, pure_failure) = plans::run(seed, draws)?;
    let (ordered, ordered_failure) = plans::ordered::run(seed, draws)?;
    #[derive(serde::Serialize)]
    struct Report {
        #[serde(flatten)]
        pure: plans::Report,
        ordered_provider: plans::ordered::Report,
    }
    println!(
        "{}",
        serde_json::to_string_pretty(&Report {
            pure,
            ordered_provider: ordered
        })
        .map_err(|err| err.to_string())?
    );
    let bytes = if let Some(failure) = pure_failure {
        failure.to_json()?
    } else if let Some(failure) = ordered_failure {
        failure.to_json()?
    } else {
        return Ok(ExitCode::SUCCESS);
    };
    if let Some(path) = destination {
        write(path, &bytes).map_err(|err| format!("cannot save plan case: {err}"))?;
    } else {
        eprintln!("{}", String::from_utf8_lossy(&bytes));
    }
    Ok(ExitCode::FAILURE)
}

pub fn case(args: &[String]) -> Result<String, String> {
    match args {
        [flag] if flag == "--help" => Ok(CASE_USAGE.into()),
        [cmd, file] if cmd == "replay" => {
            let mut bytes = Vec::new();
            std::fs::File::open(file)
                .and_then(|file| file.take(MAX_CASE_BYTES as u64 + 1).read_to_end(&mut bytes))
                .map_err(|err| format!("cannot read plan case: {err}"))?;
            Case::replay(&bytes)?;
            Ok("Original and minimized plan cases reproduced the disagreement.".into())
        }
        _ => Err(CASE_USAGE.into()),
    }
}

fn write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
    temporary.write_all(bytes)?;
    temporary.as_file().sync_all()?;
    temporary.persist_noclobber(path)?;
    Ok(())
}
