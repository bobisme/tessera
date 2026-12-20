use std::{num::NonZeroUsize, path::Path, process::ExitCode};
use tessera::simulation::native::{self, Axis, Exploration, Verdict};

pub const USAGE: &str = "tessera sim PATH [--only NAME] [--json] [--seed N | --seeds COUNT] [--fault-mask N | --faults COUNT] [--schedule N | --schedules COUNT]\n       tessera sim PATH --list [--json]";

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    if args == ["--help"] {
        println!("{USAGE}");
        return Ok(ExitCode::SUCCESS);
    }
    let (mut path, mut only, mut seeds, mut faults, mut schedules) = (None, None, None, None, None);
    let (mut json, mut list) = (false, false);
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let value = || format!("expected a value after {arg}");
        let count = |arg: Option<&String>| -> Result<NonZeroUsize, String> {
            arg.and_then(|n| n.parse().ok()).ok_or_else(value)
        };
        match arg.as_str() {
            "--json" if !json => json = true,
            "--list" if !list => list = true,
            "--only" if only.is_none() => only = Some(args.next().ok_or_else(value)?.as_str()),
            "--seeds" if seeds.is_none() => seeds = Some(Axis::First(count(args.next())?)),
            "--faults" if faults.is_none() => faults = Some(Axis::First(count(args.next())?)),
            "--schedules" if schedules.is_none() => {
                schedules = Some(Axis::First(count(args.next())?))
            }
            "--seed" if seeds.is_none() => {
                seeds = Some(Axis::Exact(
                    args.next().and_then(|n| n.parse().ok()).ok_or_else(value)?,
                ))
            }
            "--fault-mask" if faults.is_none() => {
                faults = Some(Axis::Exact(
                    args.next().and_then(|n| n.parse().ok()).ok_or_else(value)?,
                ))
            }
            "--schedule" if schedules.is_none() => {
                schedules = Some(Axis::Exact(
                    args.next().and_then(|n| n.parse().ok()).ok_or_else(value)?,
                ))
            }
            path_arg if !path_arg.starts_with('-') && path.is_none() => {
                path = Some(Path::new(path_arg))
            }
            _ => return Err(format!("usage: {USAGE}")),
        }
    }
    let path = path.ok_or_else(|| format!("usage: {USAGE}"))?;
    if list {
        if only.is_some() || seeds.is_some() || faults.is_some() || schedules.is_some() {
            return Err(format!("usage: {USAGE}"));
        }
        let names = native::list(path)?;
        if json {
            println!(
                "{}",
                serde_json::to_string_pretty(&names).map_err(|error| error.to_string())?
            );
        } else {
            for name in names {
                println!("{name}");
            }
        }
        return Ok(ExitCode::SUCCESS);
    }
    let report = native::run(
        path,
        only,
        Exploration {
            seeds: seeds.unwrap_or_default(),
            faults: faults.unwrap_or_default(),
            schedules: schedules.unwrap_or_default(),
        },
    )?;
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&report).map_err(|error| error.to_string())?
        );
    }
    let (mut failed, mut inconclusive) = (false, false);
    for case in report.cases {
        if !json {
            let models = serde_json::to_string(&case.models).map_err(|error| error.to_string())?;
            println!(
                "{:?} (line {}): models {models}, fuel {}, events {}, horizon {} ns",
                case.name, case.line, case.budgets.fuel, case.budgets.events, case.budgets.horizon
            );
        }
        for trial in case.trials {
            let status = match &trial.outcome {
                Verdict::Passed => "passed".into(),
                Verdict::Failed { failure } => {
                    failed = true;
                    format!("failed: {failure}")
                }
                Verdict::Inconclusive { limit } => {
                    inconclusive = true;
                    format!("inconclusive: {limit:?}")
                }
            };
            if !json {
                println!(
                    "  seed {}, fault mask {}, schedule {} ({:?}): {status}",
                    trial.seed, trial.fault_mask, trial.schedule, trial.schedule_name
                );
            }
        }
    }
    Ok(ExitCode::from(if failed {
        1
    } else if inconclusive {
        2
    } else {
        0
    }))
}
