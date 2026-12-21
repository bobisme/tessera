// Provider boundary shared by standalone ordered entries. Providers dispatch
// effects; the binding applies grants independently of the provider.
use super::{FailureClass, NativeFailure, Site};
use crate::time_values::{Duration, Instant, SystemClock, Timestamp, sleep_duration};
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

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Capability {
    ReadText,
    ReadFile,
    WriteText,
    Rename,
    ReplaceFileAtomic,
    Arguments,
    Stdout,
    MonotonicClock,
    WallClock,
    Timer,
    NetResolve,
    NetConnect,
    NetListen,
    NetStream,
}

impl Capability {
    pub(crate) fn named(name: &str) -> bool {
        matches!(
            name,
            "fs.read"
                | "fs.readFile"
                | "fs.write"
                | "fs.rename"
                | "fs.replace_atomic"
                | "cli.args"
                | "io.stdout"
                | "time.monotonic"
                | "time.wall"
                | "time.timer"
                | "net.resolve"
                | "net.connect"
                | "net.listen"
                | "net.stream"
                | "io.stdin"
                | "io.stderr"
                | "env.get"
                | "random.system"
                | "crypto.entropy"
                | "tenant.restore"
        )
    }

    fn name(self) -> &'static str {
        match self {
            Self::ReadText => "fs.read",
            Self::ReadFile => "fs.readFile",
            Self::WriteText => "fs.write",
            Self::Rename => "fs.rename",
            Self::ReplaceFileAtomic => "fs.replace_atomic",
            Self::Arguments => "cli.args",
            Self::Stdout => "io.stdout",
            Self::MonotonicClock => "time.monotonic",
            Self::WallClock => "time.wall",
            Self::Timer => "time.timer",
            Self::NetResolve => "net.resolve",
            Self::NetConnect => "net.connect",
            Self::NetListen => "net.listen",
            Self::NetStream => "net.stream",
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
    fn monotonic_now(&mut self) -> Result<Instant, NativeFailure>;
    fn wall_now(&mut self) -> Result<Timestamp, NativeFailure>;
    fn sleep_until(&mut self, deadline: &Instant) -> Result<(), NativeFailure>;
    fn sleep(&mut self, duration: Duration) -> Result<(), NativeFailure>;
    #[cfg(tessera_simulation)]
    fn set_task_path(&mut self, path: &[u64]);
    #[cfg(tessera_simulation)]
    fn choose_task(&mut self, paths: &[&[u64]]) -> Result<usize, NativeFailure>;
    #[cfg(tessera_simulation)]
    fn check_simulation(&self) -> Result<(), NativeFailure>;
    #[cfg(feature = "network")]
    fn network(&mut self) -> Option<&mut dyn network::NetworkTransport>;
}

pub(crate) struct PackageCeiling {
    pub reads: &'static [&'static [u8]],
    pub writes: &'static [&'static [u8]],
    pub args: bool,
    pub stdout: bool,
    pub clock: (bool, bool, bool),
    pub net_listen: &'static [&'static str],
    pub net_connect: &'static [(&'static str, &'static str, &'static str)],
    pub net_resolve: &'static [(&'static str, u16)],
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
            Capability::MonotonicClock => self.clock.0,
            Capability::WallClock => self.clock.1,
            Capability::Timer => self.clock.2,
            _ => false,
        }
    }
}

#[derive(Default)]
pub(crate) struct Grants {
    reads: BTreeSet<OsString>,
    writes: BTreeSet<OsString>,
    args: bool,
    stdout: bool,
    clock: (bool, bool, bool),
    #[cfg(feature = "network")]
    network: NativeNetworkGrants,
}

pub(crate) struct Bindings<'a> {
    pub provider: &'a mut dyn Provider,
    pub grants: &'a Grants,
    pub packages: &'static [PackageCeiling],
    pub task_rights: Option<BTreeSet<String>>,
    #[cfg(feature = "network")]
    sockets: network::SocketScope,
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
            Capability::MonotonicClock => self.grants.clock.0,
            Capability::WallClock => self.grants.clock.1,
            Capability::Timer => self.grants.clock.2,
            _ => false,
        };
        if granted
            && self.task_allows(capability)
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

    fn task_allows(&self, capability: Capability) -> bool {
        self.task_rights
            .as_ref()
            .is_none_or(|rights| rights.contains(capability.name()))
    }

    pub(crate) fn allow_clock(
        &self,
        capability: Capability,
        site: Site,
    ) -> Result<(), NativeFailure> {
        self.allow(capability, OsStr::new("")).map_err(|error| {
            site.fail(
                FailureClass::HostOperation,
                format!("{}: {error}", site.operation),
            )
        })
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

#[cfg(not(tessera_simulation))]
#[derive(Default)]
struct Launch {
    root: Option<PathBuf>,
    grants: Grants,
    arguments: Vec<OsString>,
    json: bool,
}

#[cfg(not(tessera_simulation))]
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
                b"--clock-monotonic" => launch.grants.clock.0 = true,
                b"--clock-wall" => launch.grants.clock.1 = true,
                b"--timer" => launch.grants.clock.2 = true,
                #[cfg(feature = "network")]
                flag if flag.starts_with(b"--net-") || flag == b"--network" => {
                    launch.grants.network.parse(flag).map_err(usage)?;
                }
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
                        "invalid deployment flag (expected a provider binding, grant, --json, or -- ARG...)",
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

#[cfg(not(tessera_simulation))]
struct LocalProvider {
    fs: Option<directory_provider::DirectoryProvider>,
    reserve_staging: bool,
    show_stdout: bool,
    args: Option<Vec<OsString>>,
    clock: SystemClock,
    clock_grants: (bool, bool, bool),
    #[cfg(feature = "network")]
    network: Option<network::LoopbackTransport>,
}

#[cfg(not(tessera_simulation))]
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

#[cfg(not(tessera_simulation))]
impl Provider for LocalProvider {
    fn supports(&self, capability: Capability) -> bool {
        match capability {
            Capability::ReadText | Capability::ReadFile | Capability::ReplaceFileAtomic => {
                self.fs.is_some()
            }
            Capability::Arguments => self.args.is_some(),
            Capability::Stdout => self.show_stdout,
            Capability::MonotonicClock | Capability::WallClock | Capability::Timer => {
                self.clock_grants.0 || self.clock_grants.1 || self.clock_grants.2
            }
            #[cfg(feature = "network")]
            Capability::NetResolve
            | Capability::NetConnect
            | Capability::NetListen
            | Capability::NetStream => self.network.is_some(),
            _ => false,
        }
    }

    fn monotonic_now(&mut self) -> Result<Instant, NativeFailure> {
        self.clock.monotonic_now()
    }

    fn wall_now(&mut self) -> Result<Timestamp, NativeFailure> {
        SystemClock::wall_now()
    }

    fn sleep_until(&mut self, deadline: &Instant) -> Result<(), NativeFailure> {
        self.clock.sleep_until(deadline)
    }

    fn sleep(&mut self, duration: Duration) -> Result<(), NativeFailure> {
        std::thread::sleep(sleep_duration(duration)?);
        Ok(())
    }

    #[cfg(feature = "network")]
    fn network(&mut self) -> Option<&mut dyn network::NetworkTransport> {
        self.network.as_mut().map(|transport| transport as _)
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

#[cfg(not(tessera_simulation))]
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
            clock: SystemClock::default(),
            clock_grants: launch.grants.clock,
            #[cfg(feature = "network")]
            network: launch.grants.network.provider(),
        };
        let mut bindings = Bindings {
            provider: &mut provider,
            grants: &launch.grants,
            packages,
            task_rights: None,
            #[cfg(feature = "network")]
            sockets: network::SocketScope::default(),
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
