use std::{fmt::Write as _, io, path::Path, process::ExitCode};
use tessera::observe::events::{Recording, write_trace};
use tessera::observe::{CapturePolicy, Classification, Grant, Mode, export, profile, query};
use tessera::{ExecutionFailure, Graph, RunOutput};

#[cfg(unix)]
#[path = "trace_cli/history.rs"]
mod history;

pub const RUN_USAGE: &str =
    "usage: tessera run PROGRAM.tes [INPUT|-] [--trace-out PATH | --trace-history]";
pub const CHECK_USAGE: &str = "usage: tessera trace check FILE [--salvage]";
pub const QUERY_USAGE: &str = "usage: tessera trace query FILE [--salvage] [--tessera]";
pub const COMPARE_USAGE: &str = "usage: tessera trace compare BASELINE.json CANDIDATE.json";
pub const EXPORT_USAGE: &str = "usage: tessera trace export FILE --to PATH [--events] [--salvage]";
pub const EXPLAIN_USAGE: &str = "usage: tessera explain --run PROGRAM.tes [INPUT|-] [--json] [--source] [--reconstruct] [--only NAME]";
pub const LAST_USAGE: &str = "usage: tessera trace last [--tessera]";
pub const UNSUPPORTED: &str =
    "--trace-out and --trace-history require the checked integer CPU interpreter on Unix";
const CAPACITY: usize = 16_384;

pub enum Destination {
    File(String),
    History,
}

pub fn take_destination(args: &mut Vec<String>) -> Result<Option<Destination>, &'static str> {
    let is_trace_flag = |arg: &String| matches!(arg.as_str(), "--trace-out" | "--trace-history");
    let Some(index) = args.iter().position(is_trace_flag) else {
        return Ok(None);
    };
    if args.first().is_none_or(|arg| arg != "run") || args[index + 1..].iter().any(is_trace_flag) {
        return Err(RUN_USAGE);
    }
    if !cfg!(unix) || args.iter().any(|arg| arg == "--dims") {
        return Err(UNSUPPORTED);
    }
    if args.remove(index) == "--trace-history" {
        return Ok(Some(Destination::History));
    }
    if args
        .get(index)
        .is_none_or(|path| path.is_empty() || path.starts_with('-'))
    {
        return Err(RUN_USAGE);
    }
    Ok(Some(Destination::File(args.remove(index))))
}

pub fn run(
    graph: &Graph,
    input: Vec<i64>,
    destination: &Destination,
    issue: &mut Option<&'static str>,
) -> Result<RunOutput, ExecutionFailure> {
    match destination {
        Destination::File(path) => record(graph, input, issue, |recording| {
            publish(Path::new(path), |writer| {
                write_trace(writer, recording).map_err(io::Error::other)
            })
            .map_err(|_| "cannot publish artifact")
        }),
        Destination::History => record_history(graph, input, issue),
    }
}

fn record(
    graph: &Graph,
    input: Vec<i64>,
    issue: &mut Option<&'static str>,
    publish: impl FnOnce(&Recording) -> Result<(), &'static str>,
) -> Result<RunOutput, ExecutionFailure> {
    use tessera::observe::events::MetadataRecorder;
    // The local request grants metadata only, including for history.
    let metadata = Grant::Metadata;
    let policy = CapturePolicy::new(metadata, metadata, metadata, metadata);
    let Ok(recorder) = MetadataRecorder::new(
        graph,
        Mode::Optimized,
        policy,
        Classification::Public,
        CAPACITY,
    ) else {
        *issue = Some("collector unavailable");
        return graph.run_with_failure(input, false, ToString::to_string);
    };
    let (result, recording) = recorder.run_with(input, ToString::to_string);
    if let Err(error) = publish(&recording) {
        *issue = Some(error);
    } else if !recording.trailer.collection_complete {
        *issue = Some("collection incomplete; artifact contains an observed prefix");
    }
    result
}

pub fn dispatch(args: &[String]) -> Result<String, &'static str> {
    if let [verb, rest @ ..] = args
        && verb == "export"
    {
        return export_local(rest).map(|()| String::new());
    }
    if args.first().is_some_and(|verb| verb == "last") {
        let tessera = match args {
            [_] => false,
            [_, flag] if flag == "--tessera" => true,
            _ => return Err(LAST_USAGE),
        };
        return query_view(&read_last()?, false, tessera);
    }
    if let [verb, rest @ ..] = args
        && verb == "compare"
    {
        return compare_local(rest);
    }
    if args.first().is_some_and(|verb| verb == "query") {
        let [_, path, flags @ ..] = args else {
            return Err(QUERY_USAGE);
        };
        if path.starts_with('-') {
            return Err(QUERY_USAGE);
        }
        let (mut salvage, mut tessera) = (false, false);
        for flag in flags {
            match flag.as_str() {
                "--salvage" if !salvage => salvage = true,
                "--tessera" if !tessera => tessera = true,
                _ => return Err(QUERY_USAGE),
            }
        }
        return query_view(&read_private(Path::new(path))?, salvage, tessera);
    }
    let (path, salvage) = match args {
        [verb, path] if verb == "check" => (path, false),
        [verb, path, flag] if verb == "check" && flag == "--salvage" => (path, true),
        _ => return Err(CHECK_USAGE),
    };
    let bytes = read_private(Path::new(path))?;
    let report = tessera::observe::events::check_trace(&bytes, salvage)?;
    serde_json::to_string_pretty(&report).map_err(|_| "cannot encode trace report")
}

fn compare_local(args: &[String]) -> Result<String, &'static str> {
    let [baseline, candidate] = args else {
        return Err(COMPARE_USAGE);
    };
    let read = |path: &str| {
        if path.is_empty() || path.starts_with('-') {
            return Err(COMPARE_USAGE);
        }
        // Naming a private local profile authorizes its metadata on stdout.
        let bytes = read_private(Path::new(path))?;
        profile::Profile::read(
            &bytes,
            local_policy(Grant::Metadata),
            Classification::Public,
        )
    };
    let baseline = read(baseline)?;
    let candidate = read(candidate)?;
    serde_json::to_string_pretty(&baseline.compare(&candidate))
        .map_err(|_| "cannot encode release profile comparison")
}

fn export_local(args: &[String]) -> Result<(), &'static str> {
    let [source, flag, path, flags @ ..] = args else {
        return Err(EXPORT_USAGE);
    };
    if flag != "--to"
        || source.is_empty()
        || source.starts_with('-')
        || path.is_empty()
        || path.starts_with('-')
        || path.contains("://")
    {
        return Err(EXPORT_USAGE);
    }
    let (mut salvage, mut events) = (false, false);
    for flag in flags {
        match flag.as_str() {
            "--salvage" if !salvage => salvage = true,
            "--events" if !events => events = true,
            _ => return Err(EXPORT_USAGE),
        }
    }
    let input = if events {
        export::Input::BinaryEvents
    } else {
        export::Input::LocalTrace
    };
    // The local owner's explicit --to request grants only this private file.
    let path = Path::new(path);
    let destination = export::DestinationGrant::new(path, Grant::Metadata).authorize(
        path,
        local_policy(Grant::Metadata),
        Classification::Public,
    )?;
    let bytes = read_private(Path::new(source))?;
    let redacted = destination.prepare(&bytes, input, salvage)?;
    publish(destination.path(), |writer| {
        io::Write::write_all(writer, &redacted)
    })
    .map_err(|_| "cannot publish trace export")
}

fn query_view(bytes: &[u8], salvage: bool, tessera: bool) -> Result<String, &'static str> {
    let snapshot = query::Snapshot::read(
        bytes,
        salvage,
        local_policy(Grant::Metadata),
        Classification::Public,
    )?;
    if tessera {
        serde_json::to_string_pretty(&[snapshot.tessera_snapshot()])
    } else {
        serde_json::to_string_pretty(&snapshot.view())
    }
    .map_err(|_| "cannot encode trace query")
}

fn local_policy(grant: Grant) -> CapturePolicy {
    CapturePolicy::new(grant, grant, grant, grant)
}

pub fn explain(args: &[String]) -> Result<ExitCode, String> {
    let mut args = args.to_vec();
    let edition = super::take_edition(&mut args)?;
    let only = super::take_only(&mut args)?;
    let [flag, path, rest @ ..] = args.as_slice() else {
        return Err(EXPLAIN_USAGE.into());
    };
    if flag != "--run" || path.starts_with('-') {
        return Err(EXPLAIN_USAGE.into());
    }
    let (mut json, mut source, mut reconstruct) = (false, false, false);
    let mut input = None;
    for arg in rest {
        match arg.as_str() {
            "--json" if !json => json = true,
            "--source" if !source => source = true,
            "--reconstruct" if !reconstruct => reconstruct = true,
            file if input.is_none() && (file == "-" || !file.starts_with('-')) => {
                input = Some(file)
            }
            _ => return Err(EXPLAIN_USAGE.into()),
        }
    }
    let access = query::Access {
        policy: local_policy(if source {
            Grant::Source
        } else {
            Grant::Metadata
        }),
        metadata: Classification::Public,
        source: if source {
            Classification::Public
        } else {
            Classification::Unknown
        },
    };
    let explain =
        query::Explain::prepare(path.as_ref(), only.as_deref(), edition, access, reconstruct)?;
    // Input diagnostics can include raw values. They are outside this view.
    let input = super::read_input(input.unwrap_or("-"))
        .map_err(|_| "invalid or unavailable integer input")?;
    let result = explain.run(input, CAPACITY)?;
    let observed = result.observed.view();
    let reconstructed = result.reconstructed.as_ref().map(query::Snapshot::view);
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "version": 1, "observed": observed, "reconstructed": reconstructed
            }))
            .map_err(|_| "cannot encode run explanation")?
        );
    } else {
        print!("{}", explain_text("Observed execution", &observed, source));
        if let Some(view) = reconstructed {
            print!(
                "{}",
                explain_text(
                    "Reference reconstruction (separate execution)",
                    &view,
                    false
                )
            );
        }
    }
    Ok(
        if matches!(
            observed.summary.application,
            Some(tessera::observe::events::Application::Ok)
        ) {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        },
    )
}

fn explain_text(label: &str, view: &query::View<'_>, source_requested: bool) -> String {
    use tessera::observe::{Location, events::Application};
    let application = match view.summary.application {
        Some(Application::Ok) => "ok",
        Some(Application::Failed) => "failed",
        _ => "unknown",
    };
    let mut text = format!(
        "{label} ({:?}): {application}\nSummary: {} attempts, collection {}\nStatic plan: {} work alternatives\n",
        view.mode,
        view.summary.observed_attempts.value,
        if view.summary.complete {
            "complete"
        } else {
            "incomplete"
        },
        view.static_work.len(),
    );
    if let Some(admission) = &view.admission {
        writeln!(text, "Admission: {:?}", admission.outcome).unwrap();
    }
    for attempt in &view.attempts {
        writeln!(
            text,
            "Work {} {:?}: {:?}",
            attempt.work, attempt.kind, attempt.outcome
        )
        .unwrap();
        if source_requested && attempt.failed && attempt.sources.is_empty() {
            writeln!(text, "  source unavailable").unwrap();
        }
        for source in &attempt.sources {
            let detail = match source.location {
                Location::Line { line } => format!("{} (line precision)", line + 1),
                Location::Token { line, bytes } | Location::Expression { line, bytes } => {
                    format!("{} (bytes {}..{})", line + 1, bytes.start, bytes.end)
                }
            };
            writeln!(
                text,
                "  {:?}:{detail} [snapshot {}]",
                source.path, source.snapshot
            )
            .unwrap();
        }
    }
    text
}

#[cfg(unix)]
fn publish(
    path: &Path,
    write: impl FnOnce(&mut dyn io::Write) -> io::Result<()>,
) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;

    if path.file_name().is_some_and(history::is_managed_name) {
        return Err(io::Error::other("reserved trace history name"));
    }
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let permissions = std::fs::Permissions::from_mode(0o600);
    let mut temp = tempfile::Builder::new()
        .prefix(".tessera-trace-")
        .permissions(permissions.clone())
        .tempfile_in(parent)?;
    // Honor restrictive umasks during creation, then grant access to the owner.
    temp.as_file().set_permissions(permissions)?;
    write_private_file(temp.as_file_mut(), write)?;
    // Never clobber an existing trace, source, input or symlink.
    temp.persist_noclobber(path)?;
    Ok(())
}

#[cfg(unix)]
fn write_snapshot(file: &mut std::fs::File, recording: &Recording) -> io::Result<()> {
    write_private_file(file, |writer| {
        write_trace(writer, recording).map_err(io::Error::other)
    })
}

#[cfg(unix)]
fn write_private_file(
    file: &mut std::fs::File,
    write: impl FnOnce(&mut dyn io::Write) -> io::Result<()>,
) -> io::Result<()> {
    let mut writer = io::BufWriter::new(file);
    write(&mut writer)?;
    io::Write::flush(&mut writer)?;
    writer.get_ref().sync_all()
}

#[cfg(unix)]
fn read_private(path: &Path) -> Result<Vec<u8>, &'static str> {
    use rustix::fs::{Mode, OFlags, open};

    if path.file_name().is_some_and(history::is_managed_name) {
        return Err("managed trace files must be read with trace last");
    }
    let file = open(
        path,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map(std::fs::File::from)
    .map_err(|_| "cannot open private trace file")?;
    read_private_file(file)
}

#[cfg(unix)]
fn read_private_file(file: std::fs::File) -> Result<Vec<u8>, &'static str> {
    use std::io::Read;
    use tessera::observe::events::MAX_BYTES;

    let meta = file.metadata().map_err(|_| "cannot inspect trace file")?;
    if !meta.is_file() || !owner_only(&meta) {
        return Err("trace must be a private regular file owned by the current user");
    }
    if meta.len() > MAX_BYTES as u64 {
        return Err("trace exceeds byte budget");
    }
    let mut bytes = Vec::new();
    file.take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "cannot read trace file")?;
    Ok(bytes)
}

#[cfg(unix)]
fn owner_only(meta: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;

    meta.uid() == rustix::process::geteuid().as_raw() && meta.mode() & 0o077 == 0
}

fn record_history(
    graph: &Graph,
    input: Vec<i64>,
    issue: &mut Option<&'static str>,
) -> Result<RunOutput, ExecutionFailure> {
    #[cfg(unix)]
    match history::reserve() {
        Ok(reservation) => {
            return record(graph, input, issue, |recording| {
                reservation.publish(recording)
            });
        }
        Err(error) => *issue = Some(error),
    }
    #[cfg(not(unix))]
    {
        *issue = Some(UNSUPPORTED);
    }
    graph.run_with_failure(input, false, ToString::to_string)
}

#[cfg(unix)]
fn read_last() -> Result<Vec<u8>, &'static str> {
    history::read_last()
}

#[cfg(not(unix))]
fn read_last() -> Result<Vec<u8>, &'static str> {
    Err("private trace history requires Unix")
}

#[cfg(not(unix))]
fn publish(_: &Path, _: impl FnOnce(&mut dyn io::Write) -> io::Result<()>) -> io::Result<()> {
    Err(io::Error::other(UNSUPPORTED))
}

#[cfg(not(unix))]
fn read_private(_: &Path) -> Result<Vec<u8>, &'static str> {
    Err("private trace reading requires Unix")
}
