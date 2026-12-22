use super::TARGET;
use std::{
    ffi::OsStr,
    fmt, io,
    path::{Path, PathBuf},
    process::{Command, ExitStatus},
};

const MAJOR: &str = "23";

#[derive(Clone, Copy, Debug)]
pub(crate) enum Optimization {
    O0,
    O3,
}

#[derive(Debug)]
pub(crate) enum Error {
    Launch {
        program: PathBuf,
        action: &'static str,
        source: io::Error,
    },
    Command {
        program: PathBuf,
        action: &'static str,
        status: ExitStatus,
        stderr: String,
    },
    Version {
        program: PathBuf,
        version: String,
    },
    Target {
        program: PathBuf,
        target: String,
    },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Launch {
                program,
                action,
                source,
            } => write!(
                f,
                "could not launch {} to {action}: {source}",
                program.display()
            ),
            Self::Command {
                program,
                action,
                status,
                stderr,
            } => write!(
                f,
                "{} could not {action} ({status}): {stderr}",
                program.display()
            ),
            Self::Version { program, version } => write!(
                f,
                "{}: expected clang {MAJOR}.x, got {version:?}",
                program.display()
            ),
            Self::Target { program, target } => write!(
                f,
                "{}: expected x86-64 GNU/Linux target, got {target:?}",
                program.display()
            ),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Launch { source, .. } => Some(source),
            _ => None,
        }
    }
}

/// A clang 23 driver for the v1 x86-64 GNU/Linux object profile.
#[derive(Debug)]
pub(crate) struct Clang {
    program: PathBuf,
}

impl Clang {
    pub(crate) fn discover() -> Result<Self, Error> {
        Self::probe("clang-23")
    }

    pub(crate) fn probe(program: impl AsRef<Path>) -> Result<Self, Error> {
        let program = program.as_ref().to_owned();
        let version = run(&program, "query version", ["--version"])?;
        let version = version.lines().next().unwrap_or_default();
        let major = version
            .strip_prefix("clang version ")
            .and_then(|number| number.split_once('.'))
            .map(|(major, _)| major);
        if major != Some(MAJOR) {
            return Err(Error::Version {
                program,
                version: version.into(),
            });
        }

        let target = run(&program, "query target", ["-dumpmachine"])?;
        let target = target.trim();
        if !matches!(
            target,
            TARGET | "x86_64-unknown-linux-gnu" | "x86_64-linux-gnu"
        ) {
            return Err(Error::Target {
                program,
                target: target.into(),
            });
        }
        Ok(Self { program })
    }

    /// Compile textual LLVM IR without linking. Paths must be distinct and
    /// identify the input and caller-managed output, respectively.
    pub(crate) fn compile_object(
        &self,
        ir: &Path,
        object: &Path,
        optimization: Optimization,
    ) -> Result<(), Error> {
        let level = match optimization {
            Optimization::O0 => "-O0",
            Optimization::O3 => "-O3",
        };
        // clang always verifies the module it is given. Verifying again after
        // every pass checks LLVM itself: it doubles the time of a large
        // program and does not change its object.
        let each_pass: &[&str] = if cfg!(debug_assertions) {
            &["-Xclang", "-llvm-verify-each"]
        } else {
            &[]
        };
        let mut args = vec![
            OsStr::new("-target"),
            OsStr::new(TARGET),
            OsStr::new("-Werror=override-module"),
            OsStr::new(level),
            OsStr::new("-x"),
            OsStr::new("ir"),
            OsStr::new("-c"),
            OsStr::new("-o"),
            object.as_os_str(),
            OsStr::new("--"),
            ir.as_os_str(),
        ];
        args.splice(0..0, each_pass.iter().map(OsStr::new));
        run(&self.program, "compile LLVM IR", args)?;
        Ok(())
    }
}

fn run(
    program: &Path,
    action: &'static str,
    args: impl IntoIterator<Item = impl AsRef<OsStr>>,
) -> Result<String, Error> {
    let output = Command::new(program)
        .args(args)
        .output()
        .map_err(|source| Error::Launch {
            program: program.into(),
            action,
            source,
        })?;
    if !output.status.success() {
        return Err(Error::Command {
            program: program.into(),
            action,
            status: output.status,
            stderr: String::from_utf8_lossy(&output.stderr).trim().into(),
        });
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}
