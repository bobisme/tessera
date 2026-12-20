use serde_json::json;
#[cfg(unix)]
use std::io::Write;
use std::{
    fs::File,
    io::{self, Read},
    path::Path,
    process::ExitCode,
};
use tessera::replay::{self, Eligibility, MAX_BYTES, MinimizeRefusal, Mode, Recording, Report};

mod regression;
pub use regression::{APPLY_USAGE, PROPOSE_USAGE};

pub const USAGE: &str = "tessera replay RECORDING [--experiment [SOURCE.tes]] [--json]";
pub const CHECK_USAGE: &str = "tessera replay check RECORDING [--json]";
pub const RECORD_USAGE: &str = "tessera replay record PUBLIC_FIXTURE.json RECORDING";
pub const MINIMIZE_USAGE: &str = "tessera replay minimize RECORDING NEW_RECORDING [--json]";

fn read(path: &str) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    File::open(path)
        .and_then(|file| file.take(MAX_BYTES as u64 + 1).read_to_end(&mut bytes))
        .map_err(|error| format!("cannot read replay input: {error}"))?;
    Ok(bytes)
}

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    if args == ["--help"] {
        println!(
            "{USAGE}\n{CHECK_USAGE}\n{RECORD_USAGE}\n{MINIMIZE_USAGE}\n{PROPOSE_USAGE}\n{APPLY_USAGE}"
        );
        return Ok(ExitCode::SUCCESS);
    }
    if let ["record", fixture, destination] = args.as_slice() {
        let bytes = read(fixture)?;
        if bytes.len() > MAX_BYTES {
            return Err("replay fixture exceeds the byte limit".into());
        }
        let scenario = serde_json::from_slice(&bytes)
            .map_err(|error| format!("invalid replay fixture: {error}"))?;
        let recording = replay::record(scenario)
            .map_err(|eligibility| format!("cannot record fixture: {}", label(&eligibility)))?;
        publish(Path::new(destination), &recording)
            .map_err(|error| format!("cannot publish replay recording: {error}"))?;
        let status = replay::check(&recording);
        return Ok(print_check(status, false));
    }
    let (args, json) = args
        .strip_suffix(&["--json"])
        .map_or((args.as_slice(), false), |args| (args, true));
    if matches!(args, ["propose" | "apply", _, ..]) {
        return regression::run(args, json);
    }
    if let ["check", path] = args {
        let status =
            Recording::decode(&read(path)?).and_then(|recording| replay::check(&recording));
        return Ok(print_check(status, json));
    }
    if let ["minimize", path, destination] = args {
        let result = Recording::decode(&read(path)?)
            .map_err(|_| MinimizeRefusal::InsufficientRecording)
            .and_then(|recording| replay::minimize(&recording));
        let (report, evidence) = match result {
            Ok(value) => value,
            Err(refusal) => {
                print_status(refusal, json);
                return Ok(ExitCode::FAILURE);
            }
        };
        publish(Path::new(destination), &evidence)
            .map_err(|error| format!("cannot publish minimized recording: {error}"))?;
        if json {
            println!(
                "{}",
                serde_json::to_string(&report).map_err(|error| error.to_string())?
            );
        } else {
            let result = if report.locally_minimal {
                "locally minimal"
            } else {
                "attempt limit reached"
            };
            println!(
                "{}: {} → {} events, {} reductions in {} trials ({result})",
                report.obligation,
                report.original_events,
                report.minimized_events,
                report.accepted,
                report.attempts,
            );
        }
        return Ok(ExitCode::SUCCESS);
    }
    let (path, mode, source) = match args {
        [path] => (*path, Mode::Strict, None),
        [path, "--experiment"] => (*path, Mode::Experiment, None),
        [path, "--experiment", source] => (*path, Mode::Experiment, Some(*source)),
        _ => {
            return Err(format!(
                "usage: {USAGE}\n       {CHECK_USAGE}\n       {RECORD_USAGE}\n       {MINIMIZE_USAGE}\n       {PROPOSE_USAGE}\n       {APPLY_USAGE}"
            ));
        }
    };
    let bytes = read(path)?;
    let report = match Recording::decode(&bytes) {
        Ok(recording) => {
            let replacement = source.map(read).transpose()?;
            let source = match replacement.as_deref() {
                Some(bytes) if bytes.len() <= MAX_BYTES => Some(
                    std::str::from_utf8(bytes)
                        .map_err(|_| "replay experiment source is not UTF-8")?,
                ),
                Some(_) => return Err("replay experiment source exceeds the byte limit".into()),
                None => None,
            };
            replay::reexecute(&recording, source, mode)
        }
        Err(eligibility) => Report::refused(mode, eligibility),
    };
    if json {
        println!(
            "{}",
            serde_json::to_string(&report).map_err(|error| error.to_string())?
        );
    } else {
        let mode = match mode {
            Mode::Strict => "strict replay",
            Mode::Experiment => "changed-build experiment",
        };
        if let Some(total) = report.total {
            println!("{mode}: {}/{} events matched", report.matched, total);
        } else {
            println!("{mode}: {}", label(&report.eligibility));
        }
        if let Some(event) = report.first_destructive_event {
            println!(
                "Preservation violated after restart. First destructive action: open/truncate (#{event})."
            );
        }
        if let Some(divergence) = &report.first_divergence {
            println!(
                "First divergence at event {} ({}): expected {}, observed {}",
                divergence.event,
                label(&divergence.difference),
                divergence
                    .expected_site
                    .as_deref()
                    .unwrap_or("end of recording")
                    .escape_default(),
                divergence
                    .observed_site
                    .as_deref()
                    .unwrap_or("end of execution")
                    .escape_default(),
            );
        }
    }
    Ok(
        if report.eligibility == Eligibility::Complete && report.first_divergence.is_none() {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        },
    )
}

fn label(value: &impl serde::Serialize) -> String {
    serde_json::to_value(value)
        .expect("serializable replay status")
        .as_str()
        .expect("named replay status")
        .to_owned()
}

fn print_status(status: impl serde::Serialize, json: bool) {
    if json {
        println!("{}", json!({"schema": 1, "status": status}));
    } else {
        println!("{}", label(&status));
    }
}

fn print_check(status: Result<usize, Eligibility>, json: bool) -> ExitCode {
    let (eligibility, events) = match status {
        Ok(events) => (Eligibility::Complete, Some(events)),
        Err(eligibility) => (eligibility, None),
    };
    if json {
        println!(
            "{}",
            json!({"schema": 1, "eligibility": eligibility, "events": events})
        );
    } else if let Some(events) = events {
        println!("complete recording: {events} events");
    } else {
        println!("recording: {}", label(&eligibility));
    }
    if events.is_some() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn publish(path: &Path, recording: &Recording) -> io::Result<()> {
    publish_with(path, |writer| Ok(serde_json::to_writer(writer, recording)?))
}

#[cfg(unix)]
fn publish_with(
    path: &Path,
    write: impl FnOnce(&mut io::BufWriter<&mut File>) -> io::Result<()>,
) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let permissions = std::fs::Permissions::from_mode(0o600);
    let mut file = tempfile::Builder::new()
        .prefix(".tessera-replay-")
        .permissions(permissions.clone())
        .tempfile_in(parent)?;
    file.as_file().set_permissions(permissions)?;
    let mut writer = io::BufWriter::new(file.as_file_mut());
    write(&mut writer)?;
    writer.flush()?;
    writer.get_ref().sync_all()?;
    drop(writer);
    file.persist_noclobber(path)?;
    Ok(())
}

#[cfg(not(unix))]
fn publish_with(
    _path: &Path,
    _write: impl FnOnce(&mut io::BufWriter<&mut File>) -> io::Result<()>,
) -> io::Result<()> {
    Err(io::Error::other(
        "private recording publication requires Unix",
    ))
}
