use std::process::ExitCode;
use tessera::ExecutionFailure;

pub const USAGE: &str = "tessera run-restricted SOURCE.tes INPUT [--json]";

#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64",
    target_env = "gnu"
))]
mod linux;

#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64",
    target_env = "gnu"
))]
use linux as platform;

#[cfg(not(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64",
    target_env = "gnu"
)))]
mod platform {
    use super::*;
    use std::path::Path;

    pub(super) fn run(_: &Path, _: &Path) -> Result<String, ExecutionFailure> {
        Err(ExecutionFailure::unsupported_target(
            "restricted",
            "restricted_interpreter",
            "restricted execution requires x86-64 Linux with glibc",
        ))
    }

    pub(super) fn worker() -> ExitCode {
        ExitCode::FAILURE
    }
}

pub fn run(args: &[String]) -> Result<String, ExecutionFailure> {
    let [source, input] = args else {
        return Err(format!("usage: {USAGE}").into());
    };
    if source.starts_with('-') || input.starts_with('-') {
        return Err(format!("usage: {USAGE}").into());
    }
    platform::run(source.as_ref(), input.as_ref())
}

pub fn worker(args: &[String]) -> ExitCode {
    if !args.is_empty() {
        return ExitCode::FAILURE;
    }
    platform::worker()
}
