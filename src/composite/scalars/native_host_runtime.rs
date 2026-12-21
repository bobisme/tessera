// Provider boundary shared by standalone ordered entries. Providers dispatch
// effects; the binding applies grants independently of the provider.
use super::{FailureClass, NativeFailure, Site};
use std::{
    collections::BTreeSet,
    ffi::{OsStr, OsString},
    io::{self, Write},
    path::PathBuf,
};

pub(crate) use super::scalar::IoError;

#[derive(Debug)]
pub(crate) enum ProviderError {
    Modeled(IoError),
}

impl From<IoError> for ProviderError {
    fn from(error: IoError) -> Self {
        Self::Modeled(error)
    }
}

impl From<ProviderError> for IoError {
    fn from(ProviderError::Modeled(error): ProviderError) -> Self {
        error
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Capability {
    ReadText,
    ReadFile,
    WriteText,
    Rename,
    ReplaceFileAtomic,
    Arguments,
    Stdout,
}

impl Capability {
    fn name(self) -> &'static str {
        match self {
            Self::ReadText => "fs.read",
            Self::ReadFile => "fs.readFile",
            Self::WriteText => "fs.write",
            Self::Rename => "fs.rename",
            Self::ReplaceFileAtomic => "fs.replace_atomic",
            Self::Arguments => "cli.args",
            Self::Stdout => "io.stdout",
        }
    }
}

pub(crate) trait ScopedFile {
    fn read_up_to(&mut self, limit: u64) -> Result<Vec<u8>, ProviderError>;

    fn join_pending(&mut self) -> Result<(), ProviderError> {
        Ok(())
    }

    fn release(self: Box<Self>) -> Result<(), ProviderError>;
}

// DirectoryProvider uses the same interface in both launchers.
pub(crate) trait EffectProvider {
    fn supports(&self, capability: Capability) -> bool;
    fn read_text(&mut self, key: &str) -> Result<String, ProviderError>;
    fn read_native_text(&mut self, key: &OsStr) -> Result<String, ProviderError>;
    fn open_read(&mut self, key: &OsStr) -> Result<Box<dyn ScopedFile>, ProviderError>;
    fn supports_bounded_read(&self) -> bool;
    fn read_bounded(
        &mut self,
        key: &OsStr,
        request: ReadRequest,
    ) -> Result<ReadOutput, ProviderError>;
    fn write_text(&mut self, key: &str, text: &str) -> Result<(), ProviderError>;
    fn write_native_text(&mut self, key: &OsStr, text: &str) -> Result<(), ProviderError>;
    fn rename(&mut self, from: &str, to: &str) -> Result<(), ProviderError>;
    fn rename_native(&mut self, from: &OsStr, to: &OsStr) -> Result<(), ProviderError>;
    fn replace_file_atomic(&mut self, key: &str, bytes: &[u8]) -> Result<(), ProviderError>;
    fn replace_native_file_atomic(
        &mut self,
        key: &OsStr,
        bytes: &[u8],
    ) -> Result<(), ProviderError>;
}

pub(crate) trait Provider {
    fn supports(&self, capability: Capability) -> bool;
    fn args(&mut self) -> Result<Vec<OsString>, IoError>;
    fn print(&mut self, text: &str) -> Result<(), IoError>;
    fn read_bounded(&mut self, key: &OsStr, request: ReadRequest) -> Result<ReadOutput, IoError>;
    fn open_read(&mut self, key: &OsStr) -> Result<Box<dyn ScopedFile>, IoError>;
    fn replace(&mut self, key: &OsStr, bytes: &[u8]) -> Result<(), IoError>;
}

pub(crate) struct PackageCeiling {
    pub reads: &'static [&'static [u8]],
    pub writes: &'static [&'static [u8]],
    pub args: bool,
    pub stdout: bool,
}

impl PackageCeiling {
    fn allows(&self, capability: Capability, key: &OsStr) -> bool {
        match capability {
            Capability::ReadText | Capability::ReadFile => {
                self.reads.contains(&key.as_encoded_bytes())
            }
            Capability::ReplaceFileAtomic => self.writes.contains(&key.as_encoded_bytes()),
            Capability::Arguments => self.args,
            Capability::Stdout => self.stdout,
            _ => unreachable!("unsupported native grants"),
        }
    }
}

#[derive(Default)]
pub(crate) struct Grants {
    reads: BTreeSet<OsString>,
    writes: BTreeSet<OsString>,
    args: bool,
    stdout: bool,
}

pub(crate) struct Bindings<'a> {
    pub provider: &'a mut dyn Provider,
    pub grants: &'a Grants,
    pub packages: &'static [PackageCeiling],
}

impl Bindings<'_> {
    pub(crate) fn require(&self, capability: Capability, site: Site) -> Result<(), NativeFailure> {
        if self.provider.supports(capability) {
            return Ok(());
        }
        let name = capability.name();
        Err(Site {
            operation: name,
            ..site
        }
        .fail(
            FailureClass::MissingProvider,
            format!("no provider bound for {name}"),
        )
        .with_target("provider"))
    }

    fn allow(&self, capability: Capability, key: &OsStr) -> Result<(), IoError> {
        let granted = match capability {
            Capability::ReadText | Capability::ReadFile => self.grants.reads.contains(key),
            Capability::ReplaceFileAtomic => self.grants.writes.contains(key),
            Capability::Arguments => self.grants.args,
            Capability::Stdout => self.grants.stdout,
            _ => unreachable!("unsupported native grants"),
        };
        if granted
            && self
                .packages
                .iter()
                .all(|grant| grant.allows(capability, key))
        {
            Ok(())
        } else {
            Err(IoError::Denied)
        }
    }

    pub(crate) fn args(&mut self) -> Result<Vec<OsString>, IoError> {
        self.allow(Capability::Arguments, OsStr::new(""))?;
        self.provider.args()
    }

    pub(crate) fn print(&mut self, text: &str) -> Result<(), IoError> {
        self.allow(Capability::Stdout, OsStr::new(""))?;
        self.provider.print(text)
    }

    pub(crate) fn read(
        &mut self,
        key: &OsStr,
        limit: i64,
        text: bool,
    ) -> Result<ReadOutput, IoError> {
        self.allow(Capability::ReadText, key)?;
        let limit = usize::try_from(limit).map_err(|_| IoError::InvalidLimit)?;
        self.provider.read_bounded(
            key,
            if text {
                ReadRequest::Text(limit)
            } else {
                ReadRequest::Bytes(limit)
            },
        )
    }

    pub(crate) fn open_read(&mut self, key: &OsStr) -> Result<Box<dyn ScopedFile>, IoError> {
        self.allow(Capability::ReadFile, key)?;
        self.provider.open_read(key)
    }

    pub(crate) fn replace(&mut self, key: &OsStr, bytes: &[u8]) -> Result<(), IoError> {
        self.allow(Capability::ReplaceFileAtomic, key)?;
        self.provider.replace(key, bytes)
    }
}

#[derive(Default)]
struct Launch {
    root: Option<PathBuf>,
    grants: Grants,
    arguments: Vec<OsString>,
    json: bool,
}

impl Launch {
    fn parse() -> Result<Self, NativeFailure> {
        use std::os::unix::ffi::OsStrExt;
        let mut launch = Self::default();
        let mut args = std::env::args_os().skip(1);
        let usage = |message| Site::new("launch").fail(FailureClass::Precondition, message);
        for arg in args.by_ref() {
            match arg.as_bytes() {
                b"--" => break,
                b"--json" => launch.json = true,
                b"--args" => launch.grants.args = true,
                b"--stdout" => launch.grants.stdout = true,
                flag if flag.starts_with(b"--fs-root=")
                    && flag.len() > 10
                    && launch.root.is_none() =>
                {
                    launch.root = Some(OsStr::from_bytes(&flag[10..]).into());
                }
                flag if flag.starts_with(b"--read=") && flag.len() > 7 => {
                    launch
                        .grants
                        .reads
                        .insert(OsStr::from_bytes(&flag[7..]).into());
                }
                flag if flag.starts_with(b"--write=") && flag.len() > 8 => {
                    launch
                        .grants
                        .writes
                        .insert(OsStr::from_bytes(&flag[8..]).into());
                }
                _ => {
                    return Err(usage(
                        "expected --fs-root=DIR, --read=KEY, --write=KEY, --stdout, --args, --json, or -- ARG...",
                    ));
                }
            }
        }
        launch.arguments.extend(args);
        if !launch.arguments.is_empty() && !launch.grants.args {
            return Err(usage("-- ARG... requires --args"));
        }
        Ok(launch)
    }
}

struct LocalProvider {
    fs: Option<directory_provider::DirectoryProvider>,
    reserve_staging: bool,
    show_stdout: bool,
    args: Option<Vec<OsString>>,
}

impl LocalProvider {
    fn directory(&mut self) -> Result<&mut directory_provider::DirectoryProvider, IoError> {
        self.fs.as_mut().ok_or(IoError::Unavailable)
    }

    fn file_key(&self, key: &OsStr) -> Result<(), IoError> {
        if self.reserve_staging && directory_atomic::reserved(key.as_encoded_bytes()) {
            Err(IoError::Denied)
        } else {
            Ok(())
        }
    }
}

impl Provider for LocalProvider {
    fn supports(&self, capability: Capability) -> bool {
        match capability {
            Capability::ReadText | Capability::ReadFile | Capability::ReplaceFileAtomic => {
                self.fs.is_some()
            }
            Capability::Arguments => self.args.is_some(),
            Capability::Stdout => self.show_stdout,
            _ => false,
        }
    }

    fn args(&mut self) -> Result<Vec<OsString>, IoError> {
        self.args.clone().ok_or(IoError::Unavailable)
    }

    fn print(&mut self, text: &str) -> Result<(), IoError> {
        let mut stdout = io::stdout().lock();
        writeln!(stdout, "{text}")
            .and_then(|()| stdout.flush())
            .map_err(|error| match error.kind() {
                io::ErrorKind::BrokenPipe => IoError::BrokenPipe,
                _ => IoError::Unavailable,
            })
    }

    fn read_bounded(&mut self, key: &OsStr, request: ReadRequest) -> Result<ReadOutput, IoError> {
        self.file_key(key)?;
        self.directory()?
            .read_bounded(key, request)
            .map_err(Into::into)
    }

    fn open_read(&mut self, key: &OsStr) -> Result<Box<dyn ScopedFile>, IoError> {
        self.file_key(key)?;
        self.directory()?.open_read(key).map_err(Into::into)
    }

    fn replace(&mut self, key: &OsStr, bytes: &[u8]) -> Result<(), IoError> {
        self.file_key(key)?;
        if key.as_encoded_bytes().contains(&b'/') {
            return Err(IoError::Denied);
        }
        let directory = self.directory()?;
        directory.path(key)?;
        directory
            .enable_atomic_replacement()
            .map_err(|_| IoError::Unavailable)?;
        directory
            .replace_native_file_atomic(key, bytes)
            .map_err(Into::into)
    }
}

pub(crate) fn main(
    packages: &'static [PackageCeiling],
    reserve_staging: bool,
    preflight: impl FnOnce(&Bindings<'_>) -> Result<(), NativeFailure>,
    run: impl FnOnce(&mut Bindings<'_>) -> Result<String, NativeFailure>,
) -> std::process::ExitCode {
    let mut json = std::env::args_os()
        .skip(1)
        .take_while(|arg| arg != "--")
        .any(|arg| arg == "--json");
    let result = (|| {
        let launch = Launch::parse()?;
        json = launch.json;
        let fs = launch
            .root
            .as_deref()
            .map(directory_provider::DirectoryProvider::open_root)
            .transpose()
            .map_err(|error| {
                Site::new("fs-root").fail(FailureClass::HostOperation, error.to_string())
            })?;
        let mut provider = LocalProvider {
            fs,
            reserve_staging,
            show_stdout: launch.grants.stdout,
            args: launch.grants.args.then_some(launch.arguments),
        };
        let mut bindings = Bindings {
            provider: &mut provider,
            grants: &launch.grants,
            packages,
        };
        preflight(&bindings)?;
        let output = run(&mut bindings)?;
        writeln!(io::stdout().lock(), "{output}").map_err(|error| {
            Site::new("result").fail(FailureClass::HostOperation, error.to_string())
        })
    })();
    match result {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            if json {
                eprintln!("{}", error.json());
            } else {
                eprintln!("{error}");
            }
            std::process::ExitCode::FAILURE
        }
    }
}
