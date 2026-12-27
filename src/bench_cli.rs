//! `tessera bench`: compile each `bench` declaration and time its last line.
//!
//! Every round runs each program once in a new process, so one unlucky memory
//! layout or busy moment affects one run. A baseline keeps its programs and
//! runs them again beside the new ones, so both see the same machine.
use crate::{
    bench_stats::{FEWEST_RUNS, Interval, median, median_interval, ratio_interval},
    native_cargo,
    native_cli::Choice,
    native_tests, shell_command,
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
use tessera::{
    composite::CpuArtifact,
    modules::{NativeSuite, Project, TestDeclarationId, Workspace},
    native_build::{Backend, Bench as NativeBench},
};

pub const USAGE: &str = "tessera bench [PATH] [--only TITLE] [--release | --backend rust|cranelift|llvm] [--save NAME] [--against NAME] [--rounds N] [--csv FILE] [--json]";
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
    /// What built the program. Baselines from before this was saved are Rust's.
    #[serde(default = "rust")]
    backend: String,
}

fn rust() -> String {
    "rust".into()
}

/// A benchmark that a backend has accepted.
enum Program {
    Rust(CpuArtifact),
    Native(Box<NativeBench>, Backend),
}

impl Program {
    fn build(&self, folder: &Path) -> Result<(), String> {
        let destination = folder.join("bench");
        match self {
            Self::Rust(program) => {
                let (rust, components) = (&program.rust, &program.runtime_components);
                let built = native_cargo::program(folder, rust, components, false)
                    .map_err(|error| error.to_string())?;
                fs::rename(built, destination).map_err(|error| error.to_string())
            }
            Self::Native(program, backend) => program
                .build(*backend, &destination)
                .map_err(|error| error.to_string()),
        }
    }
}

#[derive(Default)]
struct Runs {
    /// Median time of one call, one per round.
    rounds: Vec<f64>,
    /// Round, then the time of one call in every sample.
    samples: Vec<(usize, f64)>,
}

/// The program of a baseline.
struct Old {
    program: PathBuf,
    backend: String,
    runs: Runs,
}

struct Bench {
    saved: Saved,
    program: PathBuf,
    /// What words the failures of the program, if it does not do so itself.
    native: Option<Box<NativeBench>>,
    runs: Runs,
    old: Option<Old>,
    changed: bool,
}

#[derive(Serialize)]
struct Report<'a> {
    backend: &'a str,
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
    baseline: Option<Comparison<'a>>,
}

#[derive(Serialize)]
struct Comparison<'a> {
    /// What built the old program.
    backend: &'a str,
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
    let mut args = args.to_vec();
    let choice = Choice::take(&mut args)?;
    let options = options(&args)?;
    let source = options.path.as_deref().unwrap_or(".");
    let backend = choice.or(Workspace::build_settings(Path::new(source)).backend);
    if let Some(backend) = backend {
        backend.check().map_err(|error| error.to_string())?;
    }
    let suite = Project::discover_tests(source)?;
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
    let mut benches = compile(&suite, &options, backend, work.path(), &progress)?;
    for bench in &mut benches {
        if let Some((saved, program)) = old.iter().find(|(old, _)| old.name == bench.saved.name) {
            bench.changed = saved.body != bench.saved.body;
            bench.old = Some(Old {
                program: program.clone(),
                backend: saved.backend.clone(),
                runs: Runs::default(),
            });
        }
    }
    let rounds = options.rounds.unwrap_or(ROUNDS);
    for round in 0..rounds {
        progress(&format!("round {} of {rounds}", round + 1));
        for bench in &mut benches {
            let name = &bench.saved.name;
            let native = bench.native.as_deref();
            let mut turns = vec![(&bench.program, &mut bench.runs, native)];
            turns.extend((bench.old.as_mut()).map(|old| (&old.program, &mut old.runs, None)));
            // Take turns going first.
            if round % 2 == 1 {
                turns.reverse();
            }
            for (program, runs, native) in turns {
                time(program, round, runs).map_err(|error| {
                    progress("");
                    let worded = native.and_then(|native| native.failure(&error));
                    format!("{name}: {}", worded.unwrap_or(error))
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
    let report = report(&benches, name_of(backend), rounds);
    if options.json {
        println!("{}", serde_json::to_string_pretty(&report).unwrap());
    } else {
        print!("{}", text(&report, options.against.as_deref()));
    }
    Ok(ExitCode::SUCCESS)
}

fn compile(
    suite: &NativeSuite,
    options: &Options,
    backend: Option<Backend>,
    work: &Path,
    progress: &(impl Fn(&str) + Sync),
) -> Result<Vec<Bench>, String> {
    let only = options.only.as_deref();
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
    for (case, name) in &selected {
        let Some(backend) = backend else {
            programs.push(Program::Rust(suite.bench_program(case)?));
            continue;
        };
        match suite.native_bench(case, options.path.as_deref().unwrap_or("."))? {
            Ok(program) => programs.push(Program::Native(Box::new(program), backend)),
            Err(refused) => {
                let mut message = format!("{}: {name}: {}", refused.place, refused.reason);
                message += ". To leave it out, choose others with --only TITLE";
                if suite.bench_program(case).is_ok() {
                    let mut words = vec!["tessera", "bench"];
                    words.extend(options.path.as_deref());
                    words.extend(["--backend", "rust"]);
                    let command = shell_command(words.iter());
                    message += &format!(". To time it with Rust, which needs rustc: {command}");
                }
                return Err(message);
            }
        }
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
                        .and_then(|()| program.build(&folder));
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
        .zip(programs)
        .enumerate()
        .map(|(at, ((case, name), program))| Bench {
            native: match program {
                Program::Native(native, _) => Some(native),
                Program::Rust(_) => None,
            },
            saved: Saved {
                name: name.clone(),
                file: String::new(),
                body: suite.bench_lines(case),
                backend: name_of(backend).into(),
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
                backend: bench.saved.backend.clone(),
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

fn report<'a>(benches: &'a [Bench], backend: &'a str, rounds: usize) -> Report<'a> {
    Report {
        backend,
        rounds,
        benchmarks: benches
            .iter()
            .map(|bench| Row {
                name: &bench.saved.name,
                time: median_interval(&bench.runs.rounds),
                samples: bench.runs.samples.len(),
                baseline: bench.old.as_ref().map(|old| {
                    let ratio = ratio_interval(&bench.runs.rounds, &old.runs.rounds);
                    Comparison {
                        backend: &old.backend,
                        time: median_interval(&old.runs.rounds),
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

/// A backend as `--backend` names it.
fn name_of(backend: Option<Backend>) -> &'static str {
    backend.map_or("rust", Backend::name)
}

/// The same in a sentence.
fn shown(backend: &str) -> &str {
    match backend {
        "rust" => "Rust",
        "cranelift" => "Cranelift",
        "llvm" => "LLVM",
        other => other,
    }
}

/// Nanoseconds of a call that may have done nothing. A native program is called
/// through its launcher, and Rust compiles the call away.
fn too_fast(backend: &str) -> f64 {
    if backend == "rust" { 1.0 } else { 3.0 }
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
    let mut other = None;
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
        let too_fast = time.value < too_fast(report.backend);
        if too_fast {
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
            let with = if old.backend == report.backend {
                String::new()
            } else {
                other = Some(old.backend);
                format!(" with {}", shown(old.backend))
            };
            writeln!(
                out,
                "  {}: {} {} (99% interval {} to {}), was {}{with}",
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
        if widest > NOISY && !too_fast {
            noisy = true;
            writeln!(out, "  noisy: runs disagree by {:.0}%", widest * 100.0).unwrap();
        }
    }
    writeln!(
        out,
        "\n{}, {} rounds. Each time is the median of one call.",
        shown(report.backend),
        report.rounds
    )
    .unwrap();
    if let Some(other) = other {
        let (name, now) = (against.unwrap_or("The baseline"), shown(report.backend));
        writeln!(
            out,
            "{name} was built with {}, this with {now}: the difference includes the change of backend.",
            shown(other)
        )
        .unwrap();
        if [other, report.backend].contains(&"rust") {
            out.push_str(
                "Rust gives each call its own copy of the inputs. The other backends lend them.\n",
            );
        }
    }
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
