use std::{io, path::Path};
use tessera::observe::events::Recording;
use tessera::{ExecutionFailure, Graph, RunOutput};

pub const RUN_USAGE: &str = "usage: tessera run PROGRAM.tes [INPUT|-] --trace-out PATH";
pub const CHECK_USAGE: &str = "usage: tessera trace check FILE [--salvage]";
pub const UNSUPPORTED: &str = "--trace-out requires the checked integer CPU interpreter on Unix";
const CAPACITY: usize = 16_384;

pub fn take_path(args: &mut Vec<String>) -> Result<Option<String>, &'static str> {
    let Some(index) = args.iter().position(|arg| arg == "--trace-out") else {
        return Ok(None);
    };
    if args.first().is_none_or(|arg| arg != "run")
        || args
            .get(index + 1)
            .is_none_or(|path| path.is_empty() || path.starts_with('-'))
        || args[index + 2..].iter().any(|arg| arg == "--trace-out")
    {
        return Err(RUN_USAGE);
    }
    if !cfg!(unix) || args.iter().any(|arg| arg == "--dims") {
        return Err(UNSUPPORTED);
    }
    args.remove(index);
    Ok(Some(args.remove(index)))
}

pub fn run(
    graph: &Graph,
    input: Vec<i64>,
    path: &Path,
    issue: &mut Option<&'static str>,
) -> Result<RunOutput, ExecutionFailure> {
    use tessera::observe::{CapturePolicy, Classification, Grant, Mode, events::MetadataRecorder};
    // A local --trace-out request authorizes the metadata view and the named
    // destination. It never authorizes source identities or application data.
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
    if publish(path, &recording).is_err() {
        *issue = Some("cannot publish artifact");
    } else if !recording.trailer.collection_complete {
        *issue = Some("collection incomplete; artifact contains an observed prefix");
    }
    result
}

pub fn check(args: &[String]) -> Result<String, &'static str> {
    let (path, salvage) = match args {
        [verb, path] if verb == "check" => (path, false),
        [verb, path, flag] if verb == "check" && flag == "--salvage" => (path, true),
        _ => return Err(CHECK_USAGE),
    };
    let bytes = read_private(Path::new(path))?;
    let report = tessera::observe::events::check_trace(&bytes, salvage)?;
    serde_json::to_string_pretty(&report).map_err(|_| "cannot encode trace report")
}

#[cfg(unix)]
fn publish(path: &Path, recording: &Recording) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    use tessera::observe::events::write_trace;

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
    let mut writer = io::BufWriter::new(temp.as_file_mut());
    write_trace(&mut writer, recording).map_err(io::Error::other)?;
    io::Write::flush(&mut writer)?;
    drop(writer);
    temp.as_file().sync_all()?;
    // Never clobber an existing trace, source, input or symlink.
    temp.persist_noclobber(path)?;
    Ok(())
}

#[cfg(unix)]
fn read_private(path: &Path) -> Result<Vec<u8>, &'static str> {
    use rustix::fs::{Mode, OFlags, open};
    use std::{io::Read, os::unix::fs::MetadataExt};
    use tessera::observe::events::MAX_BYTES;

    let file = open(
        path,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map(std::fs::File::from)
    .map_err(|_| "cannot open private trace file")?;
    let meta = file.metadata().map_err(|_| "cannot inspect trace file")?;
    if !meta.is_file()
        || meta.uid() != rustix::process::geteuid().as_raw()
        || meta.mode() & 0o077 != 0
    {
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

#[cfg(not(unix))]
fn publish(_: &Path, _: &Recording) -> io::Result<()> {
    Err(io::Error::other(UNSUPPORTED))
}

#[cfg(not(unix))]
fn read_private(_: &Path) -> Result<Vec<u8>, &'static str> {
    Err("private trace reading requires Unix")
}
