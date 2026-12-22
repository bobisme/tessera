//! `tessera bench`: compile each `bench` declaration and time its last line.
//!
//! Every round runs each program once in a new process, so one unlucky memory
//! layout or busy moment affects one run. A baseline keeps its programs and
//! runs them again beside the new ones, so both see the same machine.
use crate::{
    bench_stats::{FEWEST_RUNS, Interval, median, median_interval, ratio_interval},
    native_cargo, native_tests,
};
use serde::{Deserialize, Serialize};
use std::{
    fmt::Write as _,
    fs,
    io::IsTerminal,
    path::{Path, PathBuf},
    process::{Command, ExitCode, Stdio},
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};
use tessera::modules::{NativeSuite, Project, TestDeclarationId};

pub const USAGE: &str = "tessera bench [PATH] [--only TITLE] [--save NAME] [--against NAME] [--rounds N] [--csv FILE] [--json]";
const ROUNDS: usize = 10;
/// Wider intervals than this share of the median get a warning.
const NOISY: f64 = 0.05;

#[derive(Default)]
struct Options {
    path: Option<String>,
    only: Option<String>,
    save: Option<String>,
    against: Option<String>,
    rounds: Option<usize>,
    csv: Option<String>,
    json: bool,
}

/// A saved baseline names its programs by benchmark.
#[derive(Serialize, Deserialize)]
struct Saved {
    name: String,
    file: String,
    /// The declaration, to notice when a benchmark itself has changed.
    body: Vec<String>,
}

#[derive(Default)]
struct Runs {
    /// Median time of one call, one per round.
    rounds: Vec<f64>,
    /// Round, then the time of one call in every sample.
    samples: Vec<(usize, f64)>,
}

struct Bench {
    saved: Saved,
    program: PathBuf,
    runs: Runs,
    old: Option<(PathBuf, Runs)>,
    changed: bool,
}

#[derive(Serialize)]
struct Report<'a> {
    backend: &'static str,
    rounds: usize,
    benchmarks: Vec<Row<'a>>,
}

#[derive(Serialize)]
struct Row<'a> {
    name: &'a str,
    /// Nanoseconds for one call, with a 95% interval.
    time: Interval,
    samples: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    baseline: Option<Comparison>,
}

#[derive(Serialize)]
struct Comparison {
    time: Interval,
    /// New time divided by old, with a 99% interval.
    ratio: Interval,
    verdict: &'static str,
    benchmark_changed: bool,
}

fn options(args: &[String]) -> Result<Options, String> {
    let usage = || format!("usage: {USAGE}");
    let mut found = Options::default();
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let slot = match arg.as_str() {
            "--json" if !found.json => {
                found.json = true;
                continue;
            }
            "--rounds" if found.rounds.is_none() => {
                let rounds = args.next().and_then(|n| n.parse().ok());
                found.rounds = Some(
                    rounds
                        .filter(|&n| (FEWEST_RUNS..=1000).contains(&n))
                        .ok_or(format!(
                            "--rounds takes a number from {FEWEST_RUNS} to 1000"
                        ))?,
                );
                continue;
            }
            "--only" => &mut found.only,
            "--save" => &mut found.save,
            "--against" => &mut found.against,
            "--csv" => &mut found.csv,
            path if !path.starts_with('-') && found.path.is_none() => {
                found.path = Some(path.into());
                continue;
            }
            _ => return Err(usage()),
        };
        let value = args.next().filter(|value| !value.starts_with('-'));
        if slot.replace(value.ok_or_else(usage)?.clone()).is_some() {
            return Err(usage());
        }
    }
    for name in [&found.save, &found.against].into_iter().flatten() {
        let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.');
        if !name.chars().all(plain) || !name.starts_with(|c: char| c.is_ascii_alphanumeric()) {
            return Err(format!(
                "baseline name '{name}' may use only letters, digits, '-', '_' and '.'"
            ));
        }
    }
    Ok(found)
}

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    let options = options(args)?;
    let suite = Project::discover_tests(options.path.as_deref().unwrap_or("."))?;
    let progress = |text: &str| {
        if std::io::stderr().is_terminal() {
            eprint!("\r\x1b[K{text}");
        }
    };
    let root = &suite.project.workspace.root;
    let folder = if root.is_dir() {
        root.as_path()
    } else {
        root.parent().unwrap_or(Path::new("."))
    };
    let baselines = folder.join(".tessera/bench");
    let old = match &options.against {
        Some(name) => load(&baselines.join(name), name)?,
        None => vec![],
    };
    let work = tempfile::tempdir().map_err(|error| error.to_string())?;
    let mut benches = compile(&suite, options.only.as_deref(), work.path(), &progress)?;
    for bench in &mut benches {
        if let Some((saved, program)) = old.iter().find(|(old, _)| old.name == bench.saved.name) {
            bench.changed = saved.body != bench.saved.body;
            bench.old = Some((program.clone(), Runs::default()));
        }
    }
    let rounds = options.rounds.unwrap_or(ROUNDS);
    for round in 0..rounds {
        progress(&format!("round {} of {rounds}", round + 1));
        for bench in &mut benches {
            let name = &bench.saved.name;
            let mut turns = vec![(&bench.program, &mut bench.runs)];
            turns.extend(bench.old.as_mut().map(|(program, runs)| (&*program, runs)));
            // Take turns going first.
            if round % 2 == 1 {
                turns.reverse();
            }
            for (program, runs) in turns {
                time(program, round, runs).map_err(|error| {
                    progress("");
                    format!("{name}: {error}")
                })?;
            }
        }
    }
    progress("");
    if let Some(file) = &options.csv {
        fs::write(file, csv(&benches)).map_err(|error| format!("{file}: {error}"))?;
    }
    if let Some(name) = &options.save {
        save(&baselines, name, &benches)?;
    }
    let report = report(&benches, rounds);
    if options.json {
        println!("{}", serde_json::to_string_pretty(&report).unwrap());
    } else {
        print!("{}", text(&report, options.against.as_deref()));
    }
    Ok(ExitCode::SUCCESS)
}

fn compile(
    suite: &NativeSuite,
    only: Option<&str>,
    work: &Path,
    progress: &(impl Fn(&str) + Sync),
) -> Result<Vec<Bench>, String> {
    let selected: Vec<_> = suite
        .benches
        .iter()
        .map(|case| (case, native_tests::identity(&case.id)))
        .filter(|(case, _)| {
            only.is_none_or(|only| match &case.id.declaration {
                TestDeclarationId::Bench(title) => title.contains(only),
                _ => false,
            })
        })
        .collect();
    if selected.is_empty() {
        return Err(match only {
            Some(only) if !suite.benches.is_empty() => {
                format!("no bench has a title containing '{only}'")
            }
            _ => "no benchmarks; declare one with: bench \"title\"".into(),
        });
    }
    // Refuse a benchmark that cannot be built before compiling any of them.
    let mut programs = Vec::new();
    for (case, _) in &selected {
        programs.push(suite.bench_program(case)?);
    }
    let next = AtomicUsize::new(0);
    let built = AtomicUsize::new(0);
    let failure = Mutex::new(None);
    let workers = std::thread::available_parallelism().map_or(1, |n| n.get().min(8));
    let folder = |at: usize| work.join(at.to_string());
    std::thread::scope(|scope| {
        for _ in 0..workers.min(programs.len()) {
            scope.spawn(|| {
                loop {
                    let at = next.fetch_add(1, Ordering::Relaxed);
                    let Some(program) = programs.get(at) else {
                        break;
                    };
                    if failure.lock().unwrap().is_some() {
                        break;
                    }
                    let folder = folder(at);
                    let result = fs::create_dir(&folder)
                        .map_err(|error| error.to_string())
                        .and_then(|()| {
                            native_cargo::program(
                                &folder,
                                &program.rust,
                                &program.runtime_components,
                                false,
                            )
                            .map_err(|error| error.to_string())
                        })
                        .and_then(|program| {
                            fs::rename(program, folder.join("bench"))
                                .map_err(|error| error.to_string())
                        });
                    if let Err(error) = result {
                        *failure.lock().unwrap() = Some(format!("{}: {error}", selected[at].1));
                    }
                    let built = built.fetch_add(1, Ordering::Relaxed) + 1;
                    progress(&format!("compiled {built} of {}", programs.len()));
                }
            });
        }
    });
    if let Some(error) = failure.into_inner().unwrap() {
        progress("");
        return Err(error);
    }
    Ok(selected
        .iter()
        .enumerate()
        .map(|(at, (case, name))| Bench {
            saved: Saved {
                name: name.clone(),
                file: String::new(),
                body: suite.bench_lines(case),
            },
            program: folder(at).join("bench"),
            runs: Runs::default(),
            old: None,
            changed: false,
        })
        .collect())
}

/// Run one program and keep what one call took in each of its samples.
fn time(program: &Path, round: usize, runs: &mut Runs) -> Result<(), String> {
    let output = Command::new(program)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("{}: {error}", program.display()))?;
    if !output.status.success() {
        let message = String::from_utf8_lossy(&output.stderr);
        return Err(match message.trim() {
            "" => output.status.to_string(),
            message => message.into(),
        });
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let mut numbers = text.split_whitespace().map(str::parse::<f64>);
    let mut calls = 1.0;
    let mut samples = vec![];
    if let Some(Ok(count)) = numbers.next() {
        calls = count;
        samples = numbers.collect::<Result<_, _>>().unwrap_or_default();
    }
    if samples.is_empty() {
        return Err(format!("unexpected benchmark output '{}'", text.trim()));
    }
    samples.iter_mut().for_each(|ns| *ns /= calls);
    runs.samples
        .extend(samples.iter().map(|&ns| (round + 1, ns)));
    samples.sort_by(f64::total_cmp);
    runs.rounds.push(median(&samples));
    Ok(())
}

fn load(folder: &Path, name: &str) -> Result<Vec<(Saved, PathBuf)>, String> {
    let index = folder.join("index.json");
    let text = fs::read_to_string(&index).map_err(|error| match error.kind() {
        std::io::ErrorKind::NotFound => {
            format!("no baseline '{name}'; make one with: tessera bench --save {name}")
        }
        _ => format!("{}: {error}", index.display()),
    })?;
    let saved: Vec<Saved> =
        serde_json::from_str(&text).map_err(|error| format!("{}: {error}", index.display()))?;
    Ok(saved
        .into_iter()
        .map(|saved| {
            let program = folder.join(&saved.file);
            (saved, program)
        })
        .collect())
}

/// Write the new baseline beside the old one, then swap them.
fn save(baselines: &Path, name: &str, benches: &[Bench]) -> Result<(), String> {
    let store = || -> std::io::Result<()> {
        fs::create_dir_all(baselines)?;
        // Programs are built for this machine; keep them out of version control.
        fs::write(baselines.join(".gitignore"), "*\n")?;
        let work = tempfile::tempdir_in(baselines)?;
        let fresh = work.path().join("new");
        fs::create_dir(&fresh)?;
        let mut index = vec![];
        for (at, bench) in benches.iter().enumerate() {
            let file = at.to_string();
            fs::copy(&bench.program, fresh.join(&file))?;
            index.push(Saved {
                name: bench.saved.name.clone(),
                file,
                body: bench.saved.body.clone(),
            });
        }
        fs::write(
            fresh.join("index.json"),
            serde_json::to_string_pretty(&index)?,
        )?;
        let folder = baselines.join(name);
        if folder.exists() {
            fs::rename(&folder, work.path().join("old"))?;
        }
        fs::rename(&fresh, &folder)
    };
    store().map_err(|error| format!("cannot save baseline '{name}': {error}"))
}

fn csv(benches: &[Bench]) -> String {
    let mut out = String::from("bench,round,ns\n");
    for bench in benches {
        let name = bench.saved.name.replace('"', "\"\"");
        for (round, ns) in &bench.runs.samples {
            writeln!(out, "\"{name}\",{round},{ns}").unwrap();
        }
    }
    out
}

fn report(benches: &[Bench], rounds: usize) -> Report<'_> {
    Report {
        backend: "native CPU",
        rounds,
        benchmarks: benches
            .iter()
            .map(|bench| Row {
                name: &bench.saved.name,
                time: median_interval(&bench.runs.rounds),
                samples: bench.runs.samples.len(),
                baseline: bench.old.as_ref().map(|(_, old)| {
                    let ratio = ratio_interval(&bench.runs.rounds, &old.rounds);
                    Comparison {
                        time: median_interval(&old.rounds),
                        ratio,
                        verdict: if ratio.high < 1.0 {
                            "faster"
                        } else if ratio.low > 1.0 {
                            "slower"
                        } else {
                            "no clear change"
                        },
                        benchmark_changed: bench.changed,
                    }
                }),
            })
            .collect(),
    }
}

/// Three significant digits in a unit chosen from the size.
fn duration(ns: f64) -> String {
    let (value, unit) = match ns {
        ns if ns < 1e3 => (ns, "ns"),
        ns if ns < 1e6 => (ns / 1e3, "µs"),
        ns if ns < 1e9 => (ns / 1e6, "ms"),
        ns => (ns / 1e9, "s"),
    };
    let digits = if value < 10.0 {
        2
    } else {
        usize::from(value < 100.0)
    };
    format!("{value:.digits$} {unit}")
}

fn percent(ratio: f64) -> String {
    let change = (ratio - 1.0) * 100.0;
    format!("{change:+.1}%")
}

fn text(report: &Report<'_>, against: Option<&str>) -> String {
    let mut out = String::new();
    let mut noisy = false;
    for row in &report.benchmarks {
        let time = row.time;
        writeln!(out, "{}", row.name).unwrap();
        writeln!(
            out,
            "  {}  (95% interval {} to {})",
            duration(time.value),
            duration(time.low),
            duration(time.high)
        )
        .unwrap();
        if time.value < 1.0 {
            writeln!(
                out,
                "  too fast to measure: bind its inputs above the last line"
            )
            .unwrap();
        }
        let width = |time: Interval| (time.high - time.low) / time.value;
        let mut widest = width(time);
        if let Some(old) = &row.baseline {
            widest = widest.max(width(old.time));
            let ratio = old.ratio;
            writeln!(
                out,
                "  {}: {} {} (99% interval {} to {}), was {}",
                against.unwrap_or("baseline"),
                old.verdict,
                percent(ratio.value),
                percent(ratio.low),
                percent(ratio.high),
                duration(old.time.value)
            )
            .unwrap();
            if old.benchmark_changed {
                writeln!(out, "  the benchmark itself has changed since").unwrap();
            }
        } else if let Some(name) = against {
            writeln!(out, "  {name}: not in this baseline").unwrap();
        }
        if widest > NOISY && time.value >= 1.0 {
            noisy = true;
            writeln!(out, "  noisy: runs disagree by {:.0}%", widest * 100.0).unwrap();
        }
    }
    writeln!(
        out,
        "\n{}, {} rounds. Each time is the median of one call.",
        report.backend, report.rounds
    )
    .unwrap();
    if noisy {
        out.push_str("Close other programs or raise --rounds for narrower intervals.\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_keep_three_digits() {
        let shown = [0.5, 12.34, 999.0, 1234.0, 45_600_000.0, 2.5e9].map(duration);
        assert_eq!(
            shown,
            [
                "0.50 ns", "12.3 ns", "999 ns", "1.23 µs", "45.6 ms", "2.50 s"
            ]
        );
        assert_eq!(percent(1.0834), "+8.3%");
        assert_eq!(percent(0.5), "-50.0%");
    }
}
