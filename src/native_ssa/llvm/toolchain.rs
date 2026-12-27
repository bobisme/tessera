//! Run `tessera-llvm` (`runtime/native_llvm`), which turns LLVM IR into an object.
use std::{
    ffi::OsStr,
    fmt,
    io::{self, Read},
    path::{Path, PathBuf},
    process::{Command, ExitStatus, Stdio},
    sync::mpsc,
    thread,
    time::Duration,
};

/// Far above any program we have; a loaded machine must not reach them.
const CPU_LIMIT: Duration = Duration::from_secs(600);
const WALL_LIMIT: Duration = Duration::from_secs(1800);

/// Set to `1` to verify the module after every LLVM pass. It checks LLVM, not
/// our IR, never changes the object, and makes a large program many times
/// slower to build. The module that we emit is always verified.
const VERIFY_EACH: &str = "TESSERA_LLVM_VERIFY_EACH";

#[derive(Clone, Copy, Debug)]
pub(crate) enum Optimization {
    #[cfg_attr(not(test), allow(dead_code))]
    O0,
    O3,
}

#[derive(Debug)]
pub(crate) enum Error {
    Launch {
        program: PathBuf,
        source: io::Error,
    },
    /// The helper refused the module, or something ended it.
    Failed {
        status: ExitStatus,
        stderr: String,
    },
    TimedOut {
        limit: Duration,
    },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Launch { program, source } => {
                write!(f, "could not run {}: {source}", program.display())
            }
            Self::Failed { status, stderr } => {
                // `crate::os` is for the browser build of the website.
                match crate::os::signal(*status) {
                    Some(signal) => write!(f, "tessera-llvm was ended by signal {signal}")?,
                    None => write!(f, "tessera-llvm failed ({status})")?,
                }
                if !stderr.is_empty() {
                    write!(f, ": {stderr}")?;
                }
                Ok(())
            }
            Self::TimedOut { limit } => write!(
                f,
                "tessera-llvm did not finish within {} seconds",
                limit.as_secs_f64()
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

/// One verified helper program. There is no other way to compile LLVM IR: a
/// failure is a build error, never a reason to try another compiler.
#[derive(Debug)]
pub(crate) struct Helper {
    program: PathBuf,
    verify_each: bool,
    cpu_limit: Duration,
    wall_limit: Duration,
}

impl Helper {
    pub(crate) fn new(program: PathBuf) -> Self {
        Self {
            program,
            verify_each: std::env::var_os(VERIFY_EACH).is_some_and(|v| v == "1"),
            cpu_limit: CPU_LIMIT,
            wall_limit: WALL_LIMIT,
        }
    }

    /// Compile textual LLVM IR without linking. Paths must be distinct and
    /// identify the input and caller-managed output, respectively. The object
    /// appears only if the whole compilation succeeds.
    pub(crate) fn compile_object(
        &self,
        ir: &Path,
        object: &Path,
        optimization: Optimization,
    ) -> Result<(), Error> {
        let mut args = vec![OsStr::new(match optimization {
            Optimization::O0 => "-O0",
            Optimization::O3 => "-O3",
        })];
        if self.verify_each {
            args.push(OsStr::new("--verify-each"));
        }
        let seconds = self.cpu_limit.as_secs().to_string();
        args.extend([OsStr::new("--max-cpu-seconds"), OsStr::new(&seconds)]);
        args.extend([ir.as_os_str(), object.as_os_str()]);
        self.run(&args)?;
        #[cfg(test)]
        parity::check(ir, object, optimization);
        Ok(())
    }

    fn run(&self, args: &[&OsStr]) -> Result<(), Error> {
        let launch = |source| Error::Launch {
            program: self.program.clone(),
            source,
        };
        let mut child = Command::new(&self.program)
            .args(args)
            .env_clear()
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(launch)?;
        // The helper holds the only other end, so this ends when it does. It
        // starts no processes of its own.
        let mut pipe = child.stderr.take().expect("stderr is piped");
        let (send, ended) = mpsc::channel();
        thread::spawn(move || {
            let mut stderr = Vec::new();
            pipe.read_to_end(&mut stderr).ok();
            send.send(stderr).ok();
        });
        let Ok(stderr) = ended.recv_timeout(self.wall_limit) else {
            child.kill().ok();
            child.wait().ok();
            return Err(Error::TimedOut {
                limit: self.wall_limit,
            });
        };
        let status = child.wait().map_err(launch)?;
        if status.success() {
            return Ok(());
        }
        Err(Error::Failed {
            status,
            stderr: String::from_utf8_lossy(&stderr).trim().into(),
        })
    }
}

#[cfg(test)]
#[path = "../../../runtime/native_llvm/locate.rs"]
mod locate;

#[cfg(test)]
impl Helper {
    /// The helper of this checkout. Absent, it is `None` with a message, or a
    /// failure in CI.
    pub(crate) fn for_tests() -> Option<Self> {
        locate::for_tests(Path::new(env!("CARGO_MANIFEST_DIR"))).map(Self::new)
    }

    pub(super) fn limits(mut self, cpu: Duration, wall: Duration) -> Self {
        (self.cpu_limit, self.wall_limit) = (cpu, wall);
        self
    }
}

/// With `TESSERA_LLVM_PARITY=/path/to/clang`, every object that a test compiles
/// must equal the one that clang makes from the same module.
#[cfg(test)]
mod parity {
    use super::{super::TARGET, *};
    use std::fs;

    pub(super) fn check(ir: &Path, object: &Path, optimization: Optimization) {
        let Some(clang) = std::env::var_os("TESSERA_LLVM_PARITY") else {
            return;
        };
        let other = object.with_extension("clang.o");
        let output = Command::new(&clang)
            .args(["-target", TARGET, "-Werror=override-module"])
            .arg(match optimization {
                Optimization::O0 => "-O0",
                Optimization::O3 => "-O3",
            })
            .args(["-x", "ir", "-c", "-o"])
            .args([&other, Path::new("--"), ir])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(
            fs::read(object).unwrap() == fs::read(&other).unwrap(),
            "tessera-llvm and {} differ for {optimization:?} {}",
            clang.display(),
            ir.display()
        );
        fs::remove_file(other).unwrap();
    }
}
