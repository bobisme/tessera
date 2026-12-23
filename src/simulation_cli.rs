use std::{num::NonZeroUsize, path::Path, process::ExitCode};
use tessera::simulation::{
    CancelledTask, Interruption,
    native::{self, Axis, Exploration, Interrupt, InterruptionReport, Trial, Verdict},
};

/// Runs per case that `--interrupt` makes unless told otherwise.
const INTERRUPTIONS: NonZeroUsize = NonZeroUsize::new(1_000).unwrap();

pub const USAGE: &str = "tessera sim PATH [--only NAME] [--json] [--seed N | --seeds COUNT] [--fault-mask N | --faults COUNT] [--schedule N | --schedules COUNT] [--suggest-faults] [--interrupt [--pairs] [--limit COUNT] | (--delay EVENT:TICK | --fail EVENT)...]\n       tessera sim PATH --list [--json]";

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    if args == ["--help"] {
        println!("{USAGE}");
        return Ok(ExitCode::SUCCESS);
    }
    let (mut path, mut only, mut seeds, mut faults, mut schedules) = (None, None, None, None, None);
    let (mut json, mut list) = (false, false);
    let mut suggest_faults = false;
    let (mut each, mut pairs, mut limit) = (false, false, None);
    let mut exact = Vec::new();
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let value = || format!("expected a value after {arg}");
        let count = |arg: Option<&String>| -> Result<NonZeroUsize, String> {
            arg.and_then(|n| n.parse().ok()).ok_or_else(value)
        };
        match arg.as_str() {
            "--json" if !json => json = true,
            "--list" if !list => list = true,
            "--suggest-faults" if !suggest_faults => suggest_faults = true,
            "--interrupt" if !each => each = true,
            "--pairs" if !pairs => pairs = true,
            "--limit" if limit.is_none() => limit = Some(count(args.next())?),
            "--delay" if exact.len() < 2 => {
                let delay =
                    args.next()
                        .and_then(|n| n.split_once(':'))
                        .and_then(|(event, until)| {
                            Some(Interruption::Delay {
                                event: event.parse().ok()?,
                                until: until.parse().ok()?,
                            })
                        });
                exact.push(delay.ok_or("expected EVENT:TICK after --delay")?);
            }
            "--fail" if exact.len() < 2 => exact.push(Interruption::Fail {
                event: count(args.next())?.get(),
            }),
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
    exact.sort_by_key(|interruption: &Interruption| interruption.event());
    let interrupt = match (each, &exact[..]) {
        (false, []) if limit.is_none() && !pairs => Interrupt::Never,
        (true, []) => Interrupt::Each {
            limit: limit.unwrap_or(INTERRUPTIONS),
            pairs,
        },
        (false, &[first]) if limit.is_none() && !pairs => Interrupt::Exact(first, None),
        (false, &[first, second])
            if limit.is_none() && !pairs && first.event() < second.event() =>
        {
            Interrupt::Exact(first, Some(second))
        }
        _ => return Err(format!("usage: {USAGE}")),
    };
    let path = path.ok_or_else(|| format!("usage: {USAGE}"))?;
    if list {
        if only.is_some()
            || seeds.is_some()
            || faults.is_some()
            || schedules.is_some()
            || suggest_faults
            || !matches!(interrupt, Interrupt::Never)
        {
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
    let exploration = Exploration {
        seeds: seeds.unwrap_or_default(),
        faults: faults.unwrap_or_default(),
        schedules: schedules.unwrap_or_default(),
        interrupt,
    };
    let report = if suggest_faults {
        native::run_with_fault_suggestions(path, only, exploration)
    } else {
        native::run(path, only, exploration)
    }?;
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
            if let Some(policy) = case.atomic_rename {
                println!("  atomic rename: {policy:?}");
            }
            for fault in &case.fault_coverage {
                println!(
                    "  task {} occurrence {} {:?} fails {}: armed {}, fired {}, successful retry {}, later restart {}",
                    fault.rule.task.0,
                    fault.rule.occurrence,
                    fault.rule.operation,
                    fault.rule.error,
                    fault.armed_trials,
                    fault.fired_trials,
                    fault.retry_succeeded_trials,
                    fault.restarted_after_fault_trials,
                );
            }
            for fault in &case.replacement_coverage {
                println!(
                    "  task {} occurrence {} replace {:?}: armed {}, reached {}, crashed {}, recovered {}, successful retry {}",
                    fault.rule.task.0,
                    fault.rule.occurrence,
                    fault.rule.destination,
                    fault.armed_trials,
                    fault.reached_trials,
                    fault.crashed_trials,
                    fault.recovered_trials,
                    fault.retry_succeeded_trials,
                );
            }
            if let Some(suggestions) = &case.fault_suggestions {
                println!(
                    "  Fault suggestions for review; {} search executions; no fixtures saved",
                    suggestions.search_executions,
                );
                for proposal in &suggestions.proposals {
                    let rule = &proposal.observed.rule;
                    let action = if proposal.added_rule.is_some() {
                        "add"
                    } else {
                        "enable"
                    };
                    println!(
                        "    seed {}, mask {}, schedule {}: {action} task {} occurrence {} {:?} fails {}; adds {:?}; {}",
                        proposal.seed,
                        proposal.fault_mask,
                        proposal.schedule,
                        rule.task.0,
                        rule.occurrence,
                        rule.operation,
                        rule.error,
                        proposal.adds,
                        verdict(&proposal.outcome),
                    );
                }
            }
        }
        for trial in case.trials {
            failed |= matches!(
                trial.outcome,
                Verdict::Failed { .. } | Verdict::Crashed { .. }
            );
            inconclusive |= matches!(trial.outcome, Verdict::Inconclusive { .. });
            if !json {
                println!(
                    "  seed {}, fault mask {}, schedule {} ({:?}){}: {}",
                    trial.seed,
                    trial.fault_mask,
                    trial.schedule,
                    trial.schedule_name,
                    disturbance(&trial),
                    verdict(&trial.outcome),
                );
            }
        }
        if let Some(report) = &case.interruptions {
            failed |= report
                .trials
                .iter()
                .any(|trial| !matches!(trial.outcome, Verdict::Inconclusive { .. }));
            inconclusive |= !report.trials.is_empty() || !report.complete();
            if !json {
                print_interruptions(&case.name, report);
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

/// Group the runs that failed in the same way.
fn print_interruptions(name: &str, report: &InterruptionReport) {
    if !report.checked {
        println!("  not interrupted: this scenario has no check");
        return;
    }
    if report.found == 0 {
        println!("  not interrupted: no undisturbed run passed with anything to interrupt");
        return;
    }
    println!(
        "  interrupted {} of {} ways ({} delays, {} failures); a task was cancelled in {}; {} did not pass",
        report.tried(),
        report.found,
        report.delays,
        report.failures,
        report.cancelling,
        report.trials.len(),
    );
    if !report.complete() {
        println!(
            "  stopped at the limit of {} runs; use --limit to try more",
            report.limit
        );
    }
    let mut groups: Vec<(&Trial, usize)> = Vec::new();
    for trial in &report.trials {
        let same = groups.iter_mut().find(|(first, _)| {
            first.cancelled == trial.cancelled && verdict(&first.outcome) == verdict(&trial.outcome)
        });
        match same {
            Some((_, more)) => *more += 1,
            None => groups.push((trial, 0)),
        }
    }
    for (trial, more) in groups {
        println!("    {}", verdict(&trial.outcome));
        let mut first = disturbance(trial);
        if more > 0 {
            first += &format!("; {more} more like it");
        }
        println!("      {}", first.trim_start_matches(", "));
        let replay: Vec<_> = interruptions(trial)
            .map(|interruption| match interruption {
                Interruption::Delay { event, until } => format!("--delay {event}:{until}"),
                Interruption::Fail { event } => format!("--fail {event}"),
            })
            .collect();
        let replay = replay.join(" ");
        println!(
            "      replay: --only '{}' --seed {} --fault-mask {} --schedule {} {replay}",
            name.replace('\'', r"'\''"),
            trial.seed,
            trial.fault_mask,
            trial.schedule
        );
    }
}

/// What was done to a trial, and the tasks that were cancelled in it.
fn disturbance(trial: &Trial) -> String {
    let mut text = String::new();
    for interruption in interruptions(trial) {
        text += &match interruption {
            Interruption::Delay { event, until } => {
                format!(", clock moved to {until} ns before event {event}")
            }
            Interruption::Fail { event } => {
                let failed = trial.transitions.iter().find(|t| t.event == event);
                match failed {
                    Some(transition) => {
                        format!(", event {event} ({:?}) failed", transition.operation)
                    }
                    None => format!(", event {event} failed"),
                }
            }
        };
    }
    for CancelledTask { task, site } in &trial.cancelled {
        text += &match site {
            Some(site) => {
                let file = site.file.as_deref().and_then(|file| file.file_name());
                let file = file.unwrap_or_default().to_string_lossy();
                format!(", task {task} cancelled at {file}:{}", site.line)
            }
            None => format!(", task {task} cancelled before it started"),
        };
    }
    text
}

fn interruptions(trial: &Trial) -> impl Iterator<Item = Interruption> {
    trial
        .interruption
        .into_iter()
        .chain(trial.second_interruption)
}

fn verdict(outcome: &Verdict) -> String {
    match outcome {
        Verdict::Passed => "passed".into(),
        Verdict::Failed { failure } => format!("failed: {failure}"),
        Verdict::Inconclusive { limit } => format!("inconclusive: {limit:?}"),
        Verdict::Crashed { injection } => {
            format!("crashed: {:?} at {:?}", injection.crash, injection.point)
        }
    }
}
