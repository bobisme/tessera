use std::{path::Path, process::ExitCode};
use tessera::testing::roundtrip::{self, Campaign, Regression};

const RUN_USAGE: &str =
    "usage: tessera test --roundtrip [--seed N] [--draws N] [--save-private FILE]";
const CASE_USAGE: &str = "usage: tessera case roundtrip replay PRIVATE.json INDEX\n       tessera case roundtrip promote PRIVATE.json INDEX --reviewed-public --to REGRESSION.json\n       tessera case roundtrip check REGRESSION.json";

pub fn run(args: &[String]) -> Result<ExitCode, String> {
    if matches!(args, [arg] if arg == "--help") {
        println!("{RUN_USAGE}");
        return Ok(ExitCode::SUCCESS);
    }
    let (mut seed, mut draws, mut destination) = (None, None, None);
    let (pairs, remainder) = args.as_chunks::<2>();
    if !remainder.is_empty() {
        return Err(RUN_USAGE.into());
    }
    for [flag, value] in pairs {
        match flag.as_str() {
            "--seed" if seed.is_none() => {
                seed = Some(
                    value
                        .parse()
                        .map_err(|_| "expected a u64 round-trip seed")?,
                );
            }
            "--draws" if draws.is_none() => {
                draws = Some(
                    value
                        .parse()
                        .map_err(|_| "expected a round-trip draw count")?,
                );
            }
            "--save-private" if destination.is_none() && !value.starts_with('-') => {
                destination = Some(Path::new(value));
            }
            _ => return Err(RUN_USAGE.into()),
        }
    }
    let (report, campaign) = roundtrip::run(seed.unwrap_or(0), draws.unwrap_or(256))?;
    if let Some(path) = destination {
        write(path, &campaign.to_json()?)?;
    }
    println!(
        "{}",
        serde_json::to_string_pretty(&report).map_err(|_| "cannot encode round-trip report")?
    );
    Ok(if report.passed() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

pub fn case(args: &[String]) -> Result<String, String> {
    let index = |raw: &str| {
        raw.parse::<usize>()
            .map_err(|_| "expected a zero-based case index")
    };
    match args {
        [] => Err(CASE_USAGE.into()),
        [flag] | [_, flag] if flag == "--help" => Ok(CASE_USAGE.into()),
        [cmd, file, selected] if cmd == "replay" => {
            Campaign::from_json(&read(Path::new(file), true)?)?.replay(index(selected)?)?;
            Ok("Retained round-trip case reproduced its recorded outcome.".into())
        }
        [cmd, file, selected, review, to, output]
            if cmd == "promote" && review == "--reviewed-public" && to == "--to" =>
        {
            let campaign = Campaign::from_json(&read(Path::new(file), true)?)?;
            let regression = campaign.reviewed_case(index(selected)?)?;
            write(Path::new(output), &regression.to_json()?)?;
            Ok("Wrote reviewed round-trip regression.".into())
        }
        [cmd, file] if cmd == "check" => {
            Regression::from_json(&read(Path::new(file), false)?)?.check()?;
            Ok("Reviewed round-trip regression agrees with its oracle.".into())
        }
        _ => Err(CASE_USAGE.into()),
    }
}

#[cfg(unix)]
fn read(path: &Path, private: bool) -> Result<Vec<u8>, String> {
    use roundtrip::MAX_ARTIFACT_BYTES;
    use rustix::fs::{Mode, OFlags, open};
    use std::{io::Read, os::unix::fs::MetadataExt};
    let file = open(
        path,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map(std::fs::File::from)
    .map_err(|_| "cannot open round-trip artifact")?;
    let meta = file
        .metadata()
        .map_err(|_| "cannot inspect round-trip artifact")?;
    if !meta.is_file()
        || (private
            && (meta.uid() != rustix::process::geteuid().as_raw() || meta.mode() & 0o077 != 0))
    {
        return Err(
            "round-trip artifact must be a regular file (owner-only for private cases)".into(),
        );
    }
    if meta.len() > MAX_ARTIFACT_BYTES as u64 {
        return Err("round-trip artifact exceeds byte budget".into());
    }
    let mut bytes = Vec::new();
    file.take(MAX_ARTIFACT_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "cannot read round-trip artifact")?;
    Ok(bytes)
}

#[cfg(unix)]
fn write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::{fs::Permissions, io::Write, os::unix::fs::PermissionsExt};
    let write = || -> std::io::Result<()> {
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let mode = Permissions::from_mode(0o600);
        let mut temp = tempfile::Builder::new()
            .prefix(".tessera-roundtrip-")
            .permissions(mode.clone())
            .tempfile_in(parent)?;
        temp.as_file().set_permissions(mode)?;
        temp.write_all(bytes)?;
        temp.as_file().sync_all()?;
        temp.persist_noclobber(path)?;
        Ok(())
    };
    write().map_err(|_| "cannot write new round-trip artifact (destination must not exist)".into())
}

#[cfg(not(unix))]
fn read(_: &Path, _: bool) -> Result<Vec<u8>, String> {
    Err("round-trip artifact I/O requires Unix".into())
}

#[cfg(not(unix))]
fn write(_: &Path, _: &[u8]) -> Result<(), String> {
    Err("round-trip artifact I/O requires Unix".into())
}
