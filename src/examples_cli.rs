//! `tessera test PATH --examples FILE`.
use std::{
    cell::Cell,
    io::{IsTerminal, Write},
    path::Path,
    process::ExitCode,
    time::{Duration, Instant},
};
use tessera::{
    modules::Project,
    testing::{
        Status,
        examples::{self, Report},
        varied,
    },
};

pub const USAGE: &str =
    "tessera test [PATH] --examples (FILE.json | -) [--only NAME] [--seed N] [--inputs N] [--json]";

/// Failures shown in full. The others are listed by number, and `--json` has all.
const SHOWN: usize = 20;
/// Unreached branches shown.
const PLACES: usize = 5;
/// A run shows progress on a terminal after this time, and then this often.
const QUIET: Duration = Duration::from_secs(1);
const REFRESH: Duration = Duration::from_millis(100);

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    let usage = || format!("usage: {USAGE}");
    let (mut path, mut file, mut only, mut json) = (None, None, None, false);
    let (mut seed, mut inputs) = (None, None);
    let mut args = args.iter().map(String::as_str);
    while let Some(arg) = args.next() {
        match arg {
            "--json" if !json => json = true,
            "--examples" if file.is_none() => {
                let value = args.next().filter(|a| *a == "-" || !a.starts_with('-'));
                file = Some(value.ok_or("expected a JSON file after --examples")?);
            }
            "--only" if only.is_none() => {
                let value = args.next().filter(|a| !a.is_empty() && !a.starts_with('-'));
                only = Some(value.ok_or("expected a definition name after --only")?);
            }
            "--seed" if seed.is_none() => {
                let value = args.next().and_then(|a| a.parse().ok());
                seed = Some(value.ok_or("expected a u64 property seed after --seed")?);
            }
            "--inputs" if inputs.is_none() => {
                let value = args.next().and_then(|a| a.parse().ok());
                let value = value.filter(|n| (1..=1_000_000).contains(n));
                inputs = Some(value.ok_or("expected 1 to 1000000 after --inputs")?);
            }
            value if !value.starts_with('-') && path.is_none() => path = Some(value),
            _ => return Err(usage()),
        }
    }
    let (path, file) = (path.unwrap_or("."), file.ok_or_else(usage)?);
    let package = Path::new(path).is_dir() || path.ends_with("tessera.toml");
    let text = crate::read_raw_input(file).map_err(|e| e.to_string())?;
    let examples = examples::read(&text).map_err(|e| format!("{file}: {e}"))?;
    let project = Project::load_edition(path, None)?;
    crate::report_warnings(&project);
    let refused = |failure| crate::with_others(&project, only, failure).to_string();
    let linked = project.link_called_entry(only, package).map_err(refused)?;
    let mut report = examples::run(&linked, &examples).map_err(refused)?;
    for warning in std::mem::take(&mut report.warnings) {
        eprintln!("{warning}");
    }
    let run = varied::suites(Path::new(path)).and_then(|(suites, unread)| {
        for why in unread {
            eprintln!("not run: {why}");
        }
        let file = &project.workspace.entry;
        let wanted = inputs.unwrap_or(varied::INPUTS);
        let start = Instant::now();
        let shown = Cell::new(None);
        let terminal = std::io::stderr().is_terminal();
        let progress = |step| {
            let now = start.elapsed();
            let next = shown.get().map_or(QUIET, |last: Duration| last + REFRESH);
            if terminal && now >= next {
                shown.set(Some(now));
                match step {
                    varied::Step::Inputs(ran) => {
                        eprint!("\r\x1b[K{ran} of {wanted} varied inputs");
                    }
                    varied::Step::Reducing => eprint!("\r\x1b[Kreducing a failure"),
                }
            }
        };
        let options = varied::Options {
            seed: seed.unwrap_or(0),
            inputs: wanted,
            limit: inputs.is_none().then_some(varied::TIME),
            now: &|| start.elapsed(),
            progress: &progress,
        };
        let report = varied::run(&linked, file, &suites, &examples, &options);
        if shown.get().is_some() {
            eprint!("\r\x1b[K");
        }
        let report = report?;
        Ok((suites[0].cases.len(), report))
    });
    // A mistake in a test block does not hide what the examples say.
    let (tests, varied) = match run {
        Ok(run) => run,
        Err(why) => {
            eprintln!("test and property blocks not run: {why}");
            (0, None)
        }
    };
    let ran = varied.as_ref().map_or(0, |varied| varied.here);
    let left = tests - ran;
    let failed = report.failed > 0
        || varied
            .as_ref()
            .is_some_and(|varied| varied.count(Status::Passed) < varied.properties.len());
    let text = if json {
        let mut value = serde_json::to_value(&report).map_err(|e| e.to_string())?;
        value["tests_not_run"] = left.into();
        if let Some(varied) = &varied {
            value["varied"] = serde_json::to_value(varied).map_err(|e| e.to_string())?;
        }
        serde_json::to_string_pretty(&value).map_err(|e| e.to_string())?
    } else {
        summary(&report, varied.as_ref(), left)
    };
    writeln!(std::io::stdout().lock(), "{text}").map_err(|e| format!("output: {e}"))?;
    Ok(if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    })
}

fn summary(report: &Report, varied: Option<&varied::Report>, left: usize) -> String {
    let mut text = String::new();
    for failed in report.failures.iter().take(SHOWN) {
        text += &format!("FAIL example {}", failed.example);
        if let Some(name) = &failed.name {
            text += &format!(" {name:?}");
        }
        text += &format!("\n{}\n", failed.reason);
    }
    if report.failures.len() > SHOWN {
        let rest = &report.failures[SHOWN..];
        let mut runs: Vec<(usize, usize)> = vec![];
        for failed in rest {
            match runs.last_mut() {
                Some((_, last)) if *last + 1 == failed.example => *last = failed.example,
                _ => runs.push((failed.example, failed.example)),
            }
        }
        let numbers: Vec<_> = runs
            .iter()
            .map(|(first, last)| match last - first {
                0 => first.to_string(),
                _ => format!("{first} to {last}"),
            })
            .collect();
        text += &format!(
            "FAIL {} more examples (--json shows all): {}\n",
            rest.len(),
            numbers.join(", ")
        );
    }
    for property in varied.iter().flat_map(|varied| &varied.properties) {
        describe(property, &report.function, &mut text);
    }
    if let Some(varied) = varied.filter(|varied| !varied.unreached.is_empty()) {
        let mut places: Vec<_> = varied
            .unreached
            .iter()
            .take(PLACES)
            .map(|place| format!("{}:{}", place.file.display(), place.line))
            .collect();
        if varied.unreached.len() > PLACES {
            places.push(format!("and {} more", varied.unreached.len() - PLACES));
        }
        text += &format!("branches that no input reached: {}\n", places.join(", "));
    }
    text += &format!(
        "examples of {}: {} passed; {} failed",
        report.function, report.passed, report.failed
    );
    if let Some(varied) = varied {
        let passed = varied.count(Status::Passed);
        text += &format!(
            "; properties on {}: {passed} passed; {} failed",
            ran(varied),
            varied.properties.len() - passed
        );
    }
    if left > 0 {
        text += &format!("; test blocks not run: {left}");
    }
    text
}

/// How many inputs ran, and why not all.
fn ran(varied: &varied::Report) -> String {
    let (inputs, seed) = (varied.inputs, varied.seed);
    match varied.stopped_after {
        None => format!("{inputs} varied inputs (seed {seed})"),
        Some(seconds) => format!(
            "{inputs} of {} varied inputs (seed {seed}, stopped after {seconds} s; --inputs N runs all)",
            varied.inputs_wanted
        ),
    }
}

/// Nothing for a property that passed on every input.
fn describe(property: &varied::Property, function: &str, text: &mut String) {
    let result = &property.result;
    let (draws, refused, stopped) = result.trials.as_ref().map_or((0, 0, 0), |trials| {
        let counted = trials.valid + trials.rejected;
        (trials.draws, trials.rejected, trials.draws - counted)
    });
    if result.status == Status::Passed && refused + stopped == 0 {
        return;
    }
    let status = crate::native_tests::status_label(result.status);
    let name = crate::native_tests::identity(&result.id);
    *text += &format!("{status} {name}\n");
    if result.status == Status::Passed && refused > 0 {
        *text += &format!("  requires refused {refused} of {draws} inputs\n");
    }
    if stopped > 0 {
        *text += &format!("  {stopped} of {draws} inputs left out: too much work\n");
    }
    if let Some(detail) = &result.detail {
        *text += &format!("  {detail}\n");
    }
    if let Some(example) = &property.counterexample {
        for (name, value) in example.names.iter().zip(&example.input) {
            *text += &format!("  {name}:{}\n", block(value));
        }
        if example.partly_reduced {
            *text += "  (a smaller input may fail too: --inputs N reduces without a time limit)\n";
        }
        if let Some(output) = &example.output {
            let (output, how) = match output.as_object().filter(|fields| fields.len() == 1) {
                Some(fields) if fields.contains_key("ok") => (&fields["ok"], "returns"),
                Some(fields) if fields.contains_key("err") => (&fields["err"], "returns the Err"),
                _ => (output, "returns"),
            };
            *text += &format!("  {function} {how}:{}\n", block(output));
        }
        if let Some(why) = &example.stops {
            *text += &format!("  {function} stops: {why}\n");
        }
    }
    if let Some(failure) = &result.failure {
        *text += &format!("  {}\n", examples::placed(failure).replace('\n', "\n  "));
    }
}

/// A value after a colon: a text on lines of its own, as it is.
fn block(value: &serde_json::Value) -> String {
    let Some(text) = value.as_str() else {
        return format!(" {value}");
    };
    if text.is_empty() {
        return " \"\"".into();
    }
    let body = text.strip_suffix('\n').unwrap_or(text);
    let unclear = body.lines().any(examples::unclear);
    let lines = body.split('\n').map(|line| {
        if unclear {
            format!("\n    {line:?}")
        } else if line.is_empty() {
            "\n".to_owned()
        } else {
            format!("\n    {line}")
        }
    });
    lines.collect()
}

#[cfg(test)]
mod tests {
    use super::{ran, varied::Report};

    #[test]
    fn the_last_line_says_when_the_time_ended() {
        let mut report = Report {
            seed: 3,
            inputs: 212,
            inputs_wanted: 1000,
            stopped_after: Some(10),
            properties: vec![],
            unreached: vec![],
            calls: 0,
            here: 0,
        };
        assert_eq!(
            ran(&report),
            "212 of 1000 varied inputs (seed 3, stopped after 10 s; --inputs N runs all)"
        );
        let json = serde_json::to_value(&report).unwrap();
        assert_eq!(json["inputs"], 212);
        assert_eq!(json["inputs_wanted"], 1000);
        assert_eq!(json["stopped_after"], 10);
        report.stopped_after = None;
        assert_eq!(ran(&report), "212 varied inputs (seed 3)");
    }
}
