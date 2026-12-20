use std::{collections::BTreeMap, fmt::Write as _, io::Write as _, path::Path, process::ExitCode};
use tessera::testing::{
    Status,
    coverage::{self, GateStatus, Kind, Match, Report, Totals},
};

pub(crate) const USAGE: &str = "tessera test --coverage [PATH] [--json] [--seed N] [--fail-under PERCENT] [--html FILE] [--lcov FILE]\n       tessera coverage --diff REV [PATH] [--json] [--seed N] [--fail-under PERCENT] [--html FILE] [--lcov FILE]\n       tessera coverage --suggest PROGRAM --public-inputs [--input FILE|-]... [--json]";

pub(crate) fn run(args: &[String], diff: bool) -> Result<ExitCode, String> {
    if diff && args.first().is_some_and(|arg| arg == "--suggest") {
        return suggest(&args[1..]);
    }
    let mut path = None;
    let mut base = None;
    let mut selected = false;
    let mut seed = None;
    let mut minimum = None;
    let mut html = None;
    let mut lcov = None;
    let mut json = false;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let mut value = || {
            args.next()
                .filter(|value| !value.is_empty() && !value.starts_with('-'))
                .map(String::as_str)
                .ok_or_else(|| format!("expected a value after {arg}"))
        };
        match arg.as_str() {
            "--coverage" if !diff && !selected => selected = true,
            "--diff" if diff && base.is_none() => base = Some(value()?),
            "--json" if !json => json = true,
            "--seed" if seed.is_none() => {
                seed = Some(
                    value()?
                        .parse()
                        .map_err(|_| "expected a u64 property seed after --seed")?,
                )
            }
            "--fail-under" if minimum.is_none() => minimum = Some(percent(value()?)?),
            "--html" if html.is_none() => html = Some(Path::new(value()?)),
            "--lcov" if lcov.is_none() => lcov = Some(Path::new(value()?)),
            name if !name.starts_with('-') && path.is_none() => path = Some(Path::new(name)),
            _ => return Err(format!("usage: {USAGE}")),
        }
    }
    if (diff && base.is_none()) || (!diff && !selected) {
        return Err(format!("usage: {USAGE}"));
    }
    if html.is_some() && html == lcov {
        return Err("HTML and LCOV must use different destinations".into());
    }
    let mut report = coverage::run(path.unwrap_or(Path::new(".")), seed.unwrap_or(0), base)?;
    if let Some(minimum) = minimum {
        report.apply_threshold(minimum);
    }
    let lcov_text = lcov.map(|_| lcov_report(&report)).transpose()?;
    let text = (!json || html.is_some()).then(|| text_report(&report));
    if let Some(path) = html {
        let mut page = String::from(
            "<!doctype html>\n<meta charset=\"utf-8\">\n<title>Tessera test coverage</title>\n<h1>Tessera test coverage</h1>\n<pre>",
        );
        for c in text.as_ref().unwrap().chars() {
            match c {
                '&' => page.push_str("&amp;"),
                '<' => page.push_str("&lt;"),
                '>' => page.push_str("&gt;"),
                _ => page.push(c),
            }
        }
        page.push_str("</pre>\n");
        publish(path, &page)?;
    }
    if let Some((path, lcov_text)) = lcov.zip(lcov_text) {
        publish(path, &lcov_text)?;
        eprintln!("LCOV: {}", report.lcov_omits);
    }
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&report).map_err(|error| error.to_string())?
        );
    } else if let Some(text) = text {
        print!("{text}");
    }
    Ok(if report.failed() {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    })
}

fn suggest(args: &[String]) -> Result<ExitCode, String> {
    use tessera::observe::{CapturePolicy, Classification, Grant, coverage::suggest_inputs};

    let invalid = || format!("usage: {USAGE}");
    let (program, args) = args.split_first().ok_or_else(invalid)?;
    if program.starts_with('-') {
        return Err(invalid());
    }
    let mut public = false;
    let mut json = false;
    let mut paths = Vec::new();
    let mut flags = args.iter();
    while let Some(flag) = flags.next() {
        match flag.as_str() {
            "--public-inputs" if !public => public = true,
            "--json" if !json => json = true,
            "--input" => {
                let input = flags
                    .next()
                    .filter(|path| {
                        !path.is_empty() && (!path.starts_with('-') || path.as_str() == "-")
                    })
                    .ok_or_else(invalid)?;
                if input == "-" && paths.contains(&input) {
                    return Err("only one baseline case can read standard input".into());
                }
                paths.push(input);
            }
            _ => return Err(invalid()),
        }
    }
    if !public {
        return Err("--public-inputs must affirm that the program, baseline inputs and coverage outcomes are public".into());
    }
    let graph = crate::load(program)?;
    let baseline = paths
        .into_iter()
        .map(|path| crate::read_input(path))
        .collect::<Result<Vec<_>, _>>()?;
    let grant = Grant::Metadata;
    let result = suggest_inputs(
        &graph,
        &baseline,
        CapturePolicy::new(grant, grant, grant, grant),
        Classification::Public,
    )?;
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&result).map_err(|error| error.to_string())?
        );
    } else {
        println!("Input suggestions for review; no fixtures saved");
        for suggestion in result.suggestions {
            let input = suggestion
                .input
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(" ");
            println!(
                "  {} ({})",
                if input.is_empty() { "<empty>" } else { &input },
                suggestion
                    .failure_class
                    .map_or_else(|| "success".into(), |class| format!("{class:?}"))
            );
            for hit in suggestion.adds {
                println!("    %{} take {}: {:?}", hit.slot, hit.take, hit.length);
            }
        }
        println!(
            "{} baseline case(s); {} search executions; {} boundary case(s) still unobserved",
            result.baseline_cases,
            result.search_executions,
            result.remaining.len()
        );
    }
    Ok(ExitCode::SUCCESS)
}

fn percent(value: &str) -> Result<u16, String> {
    let error = "expected a percentage from 0 to 100 with at most two decimal places";
    let (whole, fraction) = value
        .split_once('.')
        .map_or((value, None), |(whole, fraction)| (whole, Some(fraction)));
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if !digits(whole) || fraction.is_some_and(|s| !digits(s) || s.len() > 2) {
        return Err(error.into());
    }
    let whole = whole.parse::<u16>().map_err(|_| error)?;
    let fraction = fraction.map_or(0, |s| {
        s.parse::<u16>().unwrap() * if s.len() == 1 { 10 } else { 1 }
    });
    (whole <= 100 && (whole < 100 || fraction == 0))
        .then(|| whole * 100 + fraction)
        .ok_or_else(|| error.into())
}

fn publish(path: &Path, text: &str) -> Result<(), String> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let write = || -> std::io::Result<()> {
        let mut file = tempfile::NamedTempFile::new_in(parent)?;
        file.write_all(text.as_bytes())?;
        file.persist_noclobber(path).map_err(|error| error.error)?;
        Ok(())
    };
    write().map_err(|error| format!("cannot publish coverage to {}: {error}", path.display()))
}

fn text_report(report: &Report) -> String {
    let mut text = String::new();
    writeln!(
        text,
        "coverage: {} ({})",
        report.target, report.source_snapshot
    )
    .unwrap();
    if let Some(base) = &report.baseline {
        writeln!(text, "changed sites against {}", base.commit).unwrap();
    }
    let tests = &report.tests;
    for case in tests
        .cases
        .iter()
        .filter(|case| case.status != Status::Passed)
    {
        writeln!(
            text,
            "{} {}",
            crate::native_tests::status_label(case.status),
            crate::native_tests::identity(&case.id)
        )
        .unwrap();
    }
    writeln!(
        text,
        "{} passed; {} failed; {} unsupported; {} inconclusive; {} executions",
        tests.passed, tests.failed, tests.unsupported, tests.inconclusive, report.executions.value
    )
    .unwrap();
    for (
        name,
        Totals {
            raw,
            eligible,
            reached,
        },
    ) in [
        ("functions", &report.summary.functions),
        ("lines", &report.summary.lines),
        ("requires", &report.summary.requires),
        ("ensures", &report.summary.ensures),
    ] {
        write!(text, "{name}: {reached}/{eligible} reached").unwrap();
        if *eligible != 0 {
            write!(
                text,
                " ({:.2}%)",
                100.0 * *reached as f64 / *eligible as f64
            )
            .unwrap();
        }
        writeln!(text, " ({raw} declared)").unwrap();
    }
    if let Some(gate) = &report.gate {
        let status = match gate.status {
            GateStatus::Passed => "passed",
            GateStatus::BelowThreshold => "below threshold",
            GateStatus::NotApplicable => "not applicable (no eligible lines)",
            GateStatus::MissingEvidence => "missing evidence",
        };
        writeln!(
            text,
            "line threshold {:.2}%: {status}",
            f64::from(gate.minimum_basis_points) / 100.0
        )
        .unwrap();
    }
    if !report.complete {
        writeln!(text, "evidence incomplete").unwrap();
    }
    if report.lower_bound {
        writeln!(
            text,
            "coverage instrumentation limit or counter overflow: counts are lower bounds"
        )
        .unwrap();
    }
    for site in report.sites.iter().filter(|site| site.selected()) {
        let where_ = format!(
            "{}:{} {} {:?}",
            site.file.display(),
            site.line,
            site.definition,
            site.kind
        );
        if let Some(reason) = site.exclusion {
            writeln!(text, "{where_}: excluded ({reason})").unwrap();
        } else if let Some(hits) = site.hits {
            writeln!(text, "{where_}: {} hit(s)", hits.value).unwrap();
            for (class, count) in &site.checked_failures {
                writeln!(text, "  {class:?}: {} failure(s)", count.value).unwrap();
            }
        }
        if let Some(base) = &site.baseline {
            let label = match base.status {
                Match::Exact => "exact",
                Match::Structural => "structural",
                Match::Candidate => "candidate",
                Match::Ambiguous => "ambiguous",
                Match::Unmatched => "unmatched",
                Match::Unavailable => "unavailable",
            };
            writeln!(
                text,
                "  baseline {label}: {} (lines {:?})",
                base.reason, base.lines
            )
            .unwrap();
        }
    }
    if let Some(base) = &report.baseline {
        for site in &base.removed {
            writeln!(
                text,
                "removed {}:{} {} {:?}",
                site.file.display(),
                site.line,
                site.definition,
                site.kind
            )
            .unwrap();
        }
        for file in &base.unavailable_files {
            writeln!(text, "baseline source unavailable: {}", file.display()).unwrap();
        }
    }
    for reason in report.unavailable {
        writeln!(text, "unavailable: {reason}").unwrap();
    }
    writeln!(text, "LCOV: {}", report.lcov_omits).unwrap();
    text
}

fn lcov_report(report: &Report) -> Result<String, String> {
    let mut files: BTreeMap<&Path, Vec<_>> = BTreeMap::new();
    for site in report
        .sites
        .iter()
        .filter(|site| site.kind == Kind::Line && site.selected())
    {
        if let Some(hits) = site.hits {
            files
                .entry(&site.file)
                .or_default()
                .push((site.line, hits.value));
        }
    }
    let mut text = String::new();
    for (path, mut lines) in files {
        let path = path
            .to_str()
            .filter(|name| !name.contains(char::is_control))
            .ok_or("LCOV requires UTF-8 file names without control characters")?;
        lines.sort_unstable();
        writeln!(text, "TN:tessera_reference_lines_only\nSF:{path}").unwrap();
        for (line, hits) in &lines {
            writeln!(text, "DA:{line},{hits}").unwrap();
        }
        let reached = lines.iter().filter(|(_, hits)| *hits != 0).count();
        writeln!(text, "LF:{}\nLH:{reached}\nend_of_record", lines.len()).unwrap();
    }
    Ok(text)
}
