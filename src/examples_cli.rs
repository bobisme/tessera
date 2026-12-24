//! `tessera test PATH --examples FILE`.
use std::{io::Write, path::Path, process::ExitCode};
use tessera::{
    modules::Project,
    testing::examples::{self, Report},
};

pub const USAGE: &str = "tessera test [PATH] --examples (FILE.json | -) [--only NAME] [--json]";

/// Failures shown in full. The others are listed by number, and `--json` has all.
const SHOWN: usize = 20;

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    let usage = || format!("usage: {USAGE}");
    let (mut path, mut file, mut only, mut json) = (None, None, None, false);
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
    let mut report = project
        .link_called_entry(only, package)
        .and_then(|linked| examples::run(&linked, &examples))
        .map_err(|failure| crate::with_others(&project, only, failure).to_string())?;
    for warning in std::mem::take(&mut report.warnings) {
        eprintln!("{warning}");
    }
    let tests = Project::discover_tests(path).map_or(0, |suite| suite.cases.len());
    let text = if json {
        let mut value = serde_json::to_value(&report).map_err(|e| e.to_string())?;
        value["tests_not_run"] = tests.into();
        serde_json::to_string_pretty(&value).map_err(|e| e.to_string())?
    } else {
        summary(&report, tests)
    };
    writeln!(std::io::stdout().lock(), "{text}").map_err(|e| format!("output: {e}"))?;
    Ok(if report.failed == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

fn summary(report: &Report, tests: usize) -> String {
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
    text += &format!(
        "examples of {}: {} passed; {} failed",
        report.function, report.passed, report.failed
    );
    if tests > 0 {
        text += &format!("; test blocks not run: {tests}");
    }
    text
}
