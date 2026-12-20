//! Explicit host dispatch for the ordered scalar interpreter.
use super::{Duration, Instant, Timestamp, VirtualClock, time::SystemClock};
use crate::crypto::{EntropyError, OsEntropyProvider, SecretBytes, SigningKey};
use crate::observe::effects::{Attempts, EffectTrace, Outcome};
use crate::random::{Key, RandomError, VirtualSeedProvider};
use crate::{ExecutionFailure, FailureClass};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::{OsStr, OsString},
    io::Write,
    sync::Arc,
};

pub use crate::composite::scalars::IoError;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Capability {
    ReadText,
    ReadFile,
    WriteText,
    Rename,
    Stdout,
    Stderr,
    Arguments,
    Environment,
    RandomSystem,
    CryptoEntropy,
    MonotonicClock,
    WallClock,
    Timer,
}

impl Capability {
    pub const fn name(self) -> &'static str {
        match self {
            Self::ReadText => "fs.read",
            Self::ReadFile => "fs.readFile",
            Self::WriteText => "fs.write",
            Self::Rename => "fs.rename",
            Self::Stdout => "io.stdout",
            Self::Stderr => "io.stderr",
            Self::Arguments => "cli.args",
            Self::Environment => "env.get",
            Self::RandomSystem => "random.system",
            Self::CryptoEntropy => "crypto.entropy",
            Self::MonotonicClock => "time.monotonic",
            Self::WallClock => "time.wall",
            Self::Timer => "time.timer",
        }
    }
}

#[derive(Debug)]
pub enum ProviderError {
    Modeled(IoError),
    Abort(ExecutionFailure),
}

impl From<IoError> for ProviderError {
    fn from(error: IoError) -> Self {
        Self::Modeled(error)
    }
}

/// One owned, sequential read handle. Tessera lends access to the callback
/// and takes ownership back for release, even if callback execution fails.
pub trait ScopedFile {
    fn read_up_to(&mut self, limit: u64) -> Result<Vec<u8>, ProviderError>;

    /// Stop accepting work and wait for any outstanding work on this handle.
    /// Once this returns, all work must be quiescent, even on error.
    /// Local implementations performing synchronous reads have nothing to join.
    fn join_pending(&mut self) -> Result<(), ProviderError> {
        Ok(())
    }

    /// Release a quiescent handle. Called once, including after a failed join.
    fn release(self: Box<Self>) -> Result<(), ProviderError>;
}

/// Trusted implementations advertise which operations they support. Support
/// is independent of the rights with which the launcher binds the provider.
pub trait EffectProvider {
    /// A side-effect-free declaration, stable for a run. A provider that
    /// supports `Timer` implements both relative and absolute waits.
    fn supports(&self, capability: Capability) -> bool;

    /// Secure dispatch accepts only the fixed OS provider, including from
    /// embedders that implement other effects themselves.
    fn os_entropy(&self) -> Option<&OsEntropyProvider> {
        None
    }

    /// Meter an instruction before evaluation, including pure instructions.
    /// Launcher providers leave this unmetered.
    fn before_step(&mut self) -> Result<(), ExecutionFailure> {
        Ok(())
    }

    /// Visit source instructions even when a folded value could replace them.
    /// Use this when charging deterministic fuel in `before_step`.
    fn requires_source_steps(&self) -> bool {
        false
    }

    fn read_text(&mut self, _path: &str) -> Result<String, ProviderError> {
        Err(missing(Capability::ReadText).into())
    }

    /// Open a new independent cursor for the authorized provider key.
    fn open_read(&mut self, _path: &OsStr) -> Result<Box<dyn ScopedFile>, ProviderError> {
        Err(missing(Capability::ReadFile).into())
    }

    /// Ordered dispatch calls this in both observed and ordinary execution.
    /// Override when the provider has its own retry policy, using
    /// [`Attempts::read`] for each actual attempt when present.
    fn read_text_with_attempts(
        &mut self,
        path: &str,
        attempts: Option<&mut Attempts<'_>>,
    ) -> Result<String, ProviderError> {
        match attempts {
            Some(attempts) => attempts.read(|| self.read_text(path)),
            None => self.read_text(path),
        }
    }

    fn write_text(&mut self, _path: &str, _text: &str) -> Result<(), ProviderError> {
        Err(missing(Capability::WriteText).into())
    }

    fn write_text_with_attempts(
        &mut self,
        path: &str,
        text: &str,
        attempts: Option<&mut Attempts<'_>>,
    ) -> Result<(), ProviderError> {
        observe_mutation(attempts, || self.write_text(path, text))
    }

    fn rename(&mut self, _source: &str, _destination: &str) -> Result<(), ProviderError> {
        Err(missing(Capability::Rename).into())
    }

    fn rename_with_attempts(
        &mut self,
        source: &str,
        destination: &str,
        attempts: Option<&mut Attempts<'_>>,
    ) -> Result<(), ProviderError> {
        observe_mutation(attempts, || self.rename(source, destination))
    }

    fn print(&mut self, _text: &str) -> Result<(), ProviderError> {
        Err(missing(Capability::Stdout).into())
    }

    fn print_with_attempts(
        &mut self,
        text: &str,
        attempts: Option<&mut Attempts<'_>>,
    ) -> Result<(), ProviderError> {
        observe_mutation(attempts, || self.print(text))
    }

    fn print_error(&mut self, _text: &str) -> Result<(), ProviderError> {
        Err(missing(Capability::Stderr).into())
    }

    fn print_error_with_attempts(
        &mut self,
        text: &str,
        attempts: Option<&mut Attempts<'_>>,
    ) -> Result<(), ProviderError> {
        observe_mutation(attempts, || self.print_error(text))
    }

    fn args(&mut self) -> Result<Vec<OsString>, ProviderError> {
        Err(missing(Capability::Arguments).into())
    }

    fn args_with_attempts(
        &mut self,
        attempts: Option<&mut Attempts<'_>>,
    ) -> Result<Vec<OsString>, ProviderError> {
        observe_read(attempts, || self.args())
    }

    fn env(&mut self, _name: &str) -> Result<Option<OsString>, ProviderError> {
        Err(missing(Capability::Environment).into())
    }

    fn env_with_attempts(
        &mut self,
        name: &str,
        attempts: Option<&mut Attempts<'_>>,
    ) -> Result<Option<OsString>, ProviderError> {
        observe_read(attempts, || self.env(name))
    }

    /// Handle a native name. Ordered dispatch keeps using the corresponding
    /// `*_with_attempts` method for Unicode names, preserving retry policies
    /// already supplied by text providers.
    fn read_native_text(&mut self, path: &OsStr) -> Result<String, ProviderError> {
        self.read_text(path.to_str().ok_or(IoError::InvalidText)?)
    }

    fn write_native_text(&mut self, path: &OsStr, text: &str) -> Result<(), ProviderError> {
        self.write_text(path.to_str().ok_or(IoError::InvalidText)?, text)
    }

    fn rename_native(&mut self, source: &OsStr, destination: &OsStr) -> Result<(), ProviderError> {
        self.rename(
            source.to_str().ok_or(IoError::InvalidText)?,
            destination.to_str().ok_or(IoError::InvalidText)?,
        )
    }

    /// Return an ordinary numerical seed. The outer error stops execution;
    /// the inner error is the modeled outcome of the request.
    fn system_seed(&mut self) -> Result<Result<u64, RandomError>, ExecutionFailure> {
        Err(missing(Capability::RandomSystem))
    }

    fn system_seed_with_attempts(
        &mut self,
        attempts: Option<&mut Attempts<'_>>,
    ) -> Result<Result<u64, RandomError>, ExecutionFailure> {
        match attempts {
            Some(attempts) => attempts.seed(|| self.system_seed()),
            None => self.system_seed(),
        }
    }
    fn monotonic_now(&mut self) -> Result<Instant, ProviderError> {
        Err(missing(Capability::MonotonicClock).into())
    }

    fn wall_now(&mut self) -> Result<Timestamp, ProviderError> {
        Err(missing(Capability::WallClock).into())
    }

    fn sleep(&mut self, _duration: Duration) -> Result<(), ProviderError> {
        Err(missing(Capability::Timer).into())
    }

    /// Wait in the instant's monotonic domain, failing for foreign instants.
    fn sleep_until(&mut self, _deadline: &Instant) -> Result<(), ProviderError> {
        Err(missing(Capability::Timer).into())
    }
}

fn observe_mutation(
    attempts: Option<&mut Attempts<'_>>,
    mutate: impl FnOnce() -> Result<(), ProviderError>,
) -> Result<(), ProviderError> {
    match attempts {
        Some(attempts) => attempts.mutation(mutate),
        None => mutate(),
    }
}

fn observe_read<T>(
    attempts: Option<&mut Attempts<'_>>,
    read: impl FnOnce() -> Result<T, ProviderError>,
) -> Result<T, ProviderError> {
    match attempts {
        Some(attempts) => attempts.io(read, false),
        None => read(),
    }
}

impl From<ExecutionFailure> for ProviderError {
    fn from(error: ExecutionFailure) -> Self {
        Self::Abort(error)
    }
}

/// One participant's allowlist. File names are exact provider keys; read
/// and write rights are independent. The empty policy denies everything.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct EffectGrants {
    #[serde(deserialize_with = "native_keys")]
    reads: BTreeSet<OsString>,
    #[serde(deserialize_with = "native_keys")]
    writes: BTreeSet<OsString>,
    stdout: bool,
    stderr: bool,
    args: bool,
    env: BTreeSet<String>,
    random_system: bool,
    crypto_entropy: bool,
    monotonic_clock: bool,
    wall_clock: bool,
    timer: bool,
}

fn native_keys<'de, D: serde::Deserializer<'de>>(input: D) -> Result<BTreeSet<OsString>, D::Error> {
    Ok(BTreeSet::<String>::deserialize(input)?
        .into_iter()
        .map(OsString::from)
        .collect())
}

impl EffectGrants {
    pub fn read(mut self, path: impl Into<String>) -> Self {
        self.reads.insert(path.into().into());
        self
    }

    pub fn write(mut self, path: impl Into<String>) -> Self {
        self.writes.insert(path.into().into());
        self
    }

    pub fn read_native(mut self, path: impl Into<OsString>) -> Self {
        self.reads.insert(path.into());
        self
    }

    pub fn write_native(mut self, path: impl Into<OsString>) -> Self {
        self.writes.insert(path.into());
        self
    }

    pub fn stdout(mut self) -> Self {
        self.stdout = true;
        self
    }

    pub fn stderr(mut self) -> Self {
        self.stderr = true;
        self
    }

    pub fn args(mut self) -> Self {
        self.args = true;
        self
    }

    pub fn env(mut self, name: impl Into<String>) -> Self {
        self.env.insert(name.into());
        self
    }

    pub fn random_system(mut self) -> Self {
        self.random_system = true;
        self
    }

    pub fn crypto_entropy(mut self) -> Self {
        self.crypto_entropy = true;
        self
    }

    pub fn monotonic_clock(mut self) -> Self {
        self.monotonic_clock = true;
        self
    }

    pub fn wall_clock(mut self) -> Self {
        self.wall_clock = true;
        self
    }

    pub fn timer(mut self) -> Self {
        self.timer = true;
        self
    }
}

/// Run-scoped provider and independently supplied authority ceilings.
pub struct EffectBindings<'a> {
    provider: &'a mut dyn EffectProvider,
    grants: [&'a EffectGrants; 3],
    restrictions: &'a [EffectGrants],
    trace: Option<&'a mut EffectTrace>,
    virtual_tick: Option<u64>,
}

impl<'a> EffectBindings<'a> {
    pub fn new(
        provider: &'a mut dyn EffectProvider,
        operator: &'a EffectGrants,
        package: &'a EffectGrants,
        delegated: &'a EffectGrants,
    ) -> Self {
        Self {
            provider,
            grants: [operator, package, delegated],
            restrictions: &[],
            trace: None,
            virtual_tick: None,
        }
    }

    /// Attach a separately authorized recorder. This grants no effects.
    pub fn with_trace(mut self, trace: &'a mut EffectTrace) -> Self {
        self.trace = Some(trace);
        self
    }

    pub(crate) fn at_virtual_tick(mut self, tick: u64) -> Self {
        self.virtual_tick = Some(tick);
        self
    }

    pub(crate) fn restrict<'run>(
        &'run mut self,
        restrictions: &'run [EffectGrants],
    ) -> EffectBindings<'run> {
        EffectBindings {
            provider: self.provider,
            grants: self.grants,
            restrictions,
            trace: self.trace.as_deref_mut(),
            virtual_tick: self.virtual_tick,
        }
    }

    pub(crate) fn preflight(&self, capability: Capability) -> Result<(), ExecutionFailure> {
        let supported = if capability == Capability::CryptoEntropy {
            self.provider.os_entropy().is_some()
        } else {
            self.provider.supports(capability)
        };
        if supported {
            Ok(())
        } else {
            Err(missing(capability))
        }
    }

    fn allows(&self, predicate: impl Fn(&EffectGrants) -> bool) -> bool {
        self.grants
            .into_iter()
            .chain(self.restrictions)
            .all(predicate)
    }

    pub(crate) fn before_step(&mut self) -> Result<(), ExecutionFailure> {
        self.provider.before_step()
    }

    pub(crate) fn requires_source_steps(&self) -> bool {
        self.provider.requires_source_steps()
    }

    pub(crate) fn read_text(&mut self, path: &OsStr) -> Result<Arc<str>, ProviderError> {
        let allowed = self.allows(|grants| grants.reads.contains(path));
        let mut attempts = self
            .trace
            .as_deref_mut()
            .and_then(|trace| trace.call(Capability::ReadText, self.virtual_tick));
        let result = if allowed {
            match (path.to_str(), attempts.as_mut()) {
                (Some(path), attempts) => self.provider.read_text_with_attempts(path, attempts),
                (None, Some(attempts)) => attempts.read(|| self.provider.read_native_text(path)),
                (None, None) => self.provider.read_native_text(path),
            }
        } else {
            Err(IoError::Denied.into())
        }
        .map(Arc::<str>::from);
        if let Some(mut attempts) = attempts {
            if result.is_ok() {
                attempts.allocated_read_result();
            }
            attempts.finish(Outcome::provider(&result));
        }
        result
    }

    pub(crate) fn open_read(&mut self, path: &OsStr) -> Result<Box<dyn ScopedFile>, ProviderError> {
        self.dispatch(
            Capability::ReadFile,
            |grants| grants.reads.contains(path),
            |provider, attempts| match attempts {
                Some(attempts) => attempts.io(|| provider.open_read(path), false),
                None => provider.open_read(path),
            },
        )
    }

    pub(crate) fn file_operation<T>(
        &mut self,
        invoke: impl FnOnce() -> Result<T, ProviderError>,
    ) -> Result<T, ProviderError> {
        // The handle already carries the capability authorized at open.
        // In particular, cleanup must not run through a fresh grant check.
        self.dispatch(
            Capability::ReadFile,
            |_| true,
            |_, attempts| match attempts {
                Some(attempts) => attempts.io(invoke, false),
                None => invoke(),
            },
        )
    }

    pub(crate) fn write_text(&mut self, path: &OsStr, text: &str) -> Result<(), ProviderError> {
        self.dispatch(
            Capability::WriteText,
            |grants| grants.writes.contains(path),
            |provider, attempts| match path.to_str() {
                Some(path) => provider.write_text_with_attempts(path, text, attempts),
                None => observe_mutation(attempts, || provider.write_native_text(path, text)),
            },
        )
    }

    pub(crate) fn rename(
        &mut self,
        source: &OsStr,
        destination: &OsStr,
    ) -> Result<(), ProviderError> {
        self.dispatch(
            Capability::Rename,
            |grants| grants.writes.contains(source) && grants.writes.contains(destination),
            |provider, attempts| match (source.to_str(), destination.to_str()) {
                (Some(source), Some(destination)) => {
                    provider.rename_with_attempts(source, destination, attempts)
                }
                _ => observe_mutation(attempts, || provider.rename_native(source, destination)),
            },
        )
    }

    pub(crate) fn print(&mut self, text: &str) -> Result<(), ProviderError> {
        self.dispatch(
            Capability::Stdout,
            |grants| grants.stdout,
            |provider, attempts| provider.print_with_attempts(text, attempts),
        )
    }

    pub(crate) fn print_error(&mut self, text: &str) -> Result<(), ProviderError> {
        self.dispatch(
            Capability::Stderr,
            |grants| grants.stderr,
            |provider, attempts| provider.print_error_with_attempts(text, attempts),
        )
    }

    pub(crate) fn args(&mut self) -> Result<Vec<OsString>, ProviderError> {
        self.dispatch(
            Capability::Arguments,
            |grants| grants.args,
            |provider, attempts| provider.args_with_attempts(attempts),
        )
    }

    pub(crate) fn env(&mut self, name: &str) -> Result<Option<OsString>, ProviderError> {
        self.dispatch(
            Capability::Environment,
            |grants| grants.env.contains(name),
            |provider, attempts| {
                if name.is_empty() || name.contains(['=', '\0']) {
                    return Err(IoError::InvalidName.into());
                }
                provider.env_with_attempts(name, attempts)
            },
        )
    }

    fn dispatch<T>(
        &mut self,
        capability: Capability,
        allows: impl Fn(&EffectGrants) -> bool,
        invoke: impl FnOnce(
            &mut dyn EffectProvider,
            Option<&mut Attempts<'_>>,
        ) -> Result<T, ProviderError>,
    ) -> Result<T, ProviderError> {
        let allowed = self.allows(allows);
        let mut attempts = self
            .trace
            .as_deref_mut()
            .and_then(|trace| trace.call(capability, self.virtual_tick));
        let result = if allowed {
            invoke(self.provider, attempts.as_mut())
        } else {
            Err(IoError::Denied.into())
        };
        if let Some(attempts) = attempts {
            attempts.finish(Outcome::provider(&result));
        }
        result
    }

    /// Check support and authority before requesting a reusable numerical key.
    pub fn system_seed(&mut self) -> Result<Result<Key, RandomError>, ExecutionFailure> {
        let supported = self.preflight(Capability::RandomSystem);
        let allowed = self.allows(|grants| grants.random_system);
        let mut attempts = self
            .trace
            .as_deref_mut()
            .and_then(|trace| trace.call(Capability::RandomSystem, self.virtual_tick));
        let available = supported.is_ok();
        let result = match (supported, allowed) {
            (Err(failure), _) => Err(failure),
            (Ok(()), false) => Ok(Err(RandomError::Denied)),
            (Ok(()), true) => self.provider.system_seed_with_attempts(attempts.as_mut()),
        };
        if let Some(attempts) = attempts {
            let outcome = if available {
                Outcome::seed(&result)
            } else {
                Outcome::MissingProvider
            };
            attempts.finish(outcome);
        }
        result.map(|seed| seed.map(Key::new))
    }

    /// Request opaque OS entropy. This call does not record replay material.
    pub fn secure_bytes(
        &self,
        count: i64,
    ) -> Result<Result<SecretBytes, EntropyError>, ExecutionFailure> {
        self.entropy_call(|provider| provider.secure_bytes(count))
    }

    /// Generate an opaque Ed25519 signing key from OS entropy.
    pub fn generate_signing_key(
        &self,
    ) -> Result<Result<SigningKey, EntropyError>, ExecutionFailure> {
        self.entropy_call(OsEntropyProvider::generate_signing_key)
    }

    fn entropy_call<T>(
        &self,
        invoke: impl FnOnce(&OsEntropyProvider) -> Result<T, EntropyError>,
    ) -> Result<Result<T, EntropyError>, ExecutionFailure> {
        let provider = self
            .provider
            .os_entropy()
            .ok_or_else(|| missing(Capability::CryptoEntropy))?;
        if !self.allows(|grants| grants.crypto_entropy) {
            return Ok(Err(EntropyError::Denied));
        }
        Ok(invoke(provider))
    }

    fn clock_call<T>(
        &mut self,
        capability: Capability,
        allows: impl Fn(&EffectGrants) -> bool,
        invoke: impl FnOnce(&mut dyn EffectProvider) -> Result<T, ProviderError>,
    ) -> Result<T, ProviderError> {
        self.dispatch(capability, allows, |provider, attempts| match attempts {
            Some(attempts) => attempts.io(|| invoke(provider), capability == Capability::Timer),
            None => invoke(provider),
        })
    }

    pub(crate) fn monotonic_now(&mut self) -> Result<Instant, ProviderError> {
        self.clock_call(
            Capability::MonotonicClock,
            |g| g.monotonic_clock,
            |p| p.monotonic_now(),
        )
    }

    pub(crate) fn wall_now(&mut self) -> Result<Timestamp, ProviderError> {
        self.clock_call(Capability::WallClock, |g| g.wall_clock, |p| p.wall_now())
    }

    pub(crate) fn sleep(&mut self, duration: Duration) -> Result<(), ProviderError> {
        self.dispatch(
            Capability::Timer,
            |g| g.timer,
            |provider, attempts| {
                duration.for_sleep()?;
                match attempts {
                    Some(attempts) => attempts.mutation(|| provider.sleep(duration)),
                    None => provider.sleep(duration),
                }
            },
        )
    }

    pub(crate) fn sleep_until(&mut self, deadline: &Instant) -> Result<(), ProviderError> {
        self.clock_call(Capability::Timer, |g| g.timer, |p| p.sleep_until(deadline))
    }
}

/// OS-backed source for ordinary numerical seeds. Entropy failure becomes
/// `RandomError::Unavailable`; there is no alternate source.
pub struct OsSeedProvider;

impl EffectProvider for OsEntropyProvider {
    fn supports(&self, capability: Capability) -> bool {
        capability == Capability::CryptoEntropy
    }

    fn os_entropy(&self) -> Option<&OsEntropyProvider> {
        Some(self)
    }
}

impl EffectProvider for OsSeedProvider {
    fn supports(&self, capability: Capability) -> bool {
        capability == Capability::RandomSystem
    }

    fn system_seed(&mut self) -> Result<Result<u64, RandomError>, ExecutionFailure> {
        Ok(getrandom::u64().map_err(|_| RandomError::Unavailable))
    }
}

impl EffectProvider for VirtualSeedProvider {
    fn supports(&self, capability: Capability) -> bool {
        capability == Capability::RandomSystem
    }

    fn system_seed(&mut self) -> Result<Result<u64, RandomError>, ExecutionFailure> {
        Ok(self.next_seed())
    }
}

fn missing(capability: Capability) -> ExecutionFailure {
    let mut failure = ExecutionFailure::new(
        FailureClass::MissingProvider,
        capability.name(),
        format!("no provider bound for {}", capability.name()),
    );
    failure.target = Some("provider".into());
    failure
}

/// The launcher supplies the writer and can independently bind system time,
/// numerical seed and secure entropy providers.
pub struct StreamProvider<W> {
    stdout: Option<W>,
    stderr: Option<Box<dyn Write>>,
    args: Option<Vec<OsString>>,
    environment: bool,
    clock: Option<SystemClock>,
    seeds: Option<OsSeedProvider>,
    entropy: Option<OsEntropyProvider>,
}

impl<W: Write> StreamProvider<W> {
    pub fn new(stdout: Option<W>) -> Self {
        Self {
            stdout,
            stderr: None,
            args: None,
            environment: false,
            clock: None,
            seeds: None,
            entropy: None,
        }
    }

    pub fn with_stderr(mut self, stderr: impl Write + 'static) -> Self {
        self.stderr = Some(Box::new(stderr));
        self
    }

    /// Bind the application's arguments, excluding the executable name.
    pub fn with_args(mut self, args: Vec<OsString>) -> Self {
        self.args = Some(args);
        self
    }

    pub fn with_os_environment(mut self) -> Self {
        self.environment = true;
        self
    }

    pub fn with_os_seeds(mut self) -> Self {
        self.seeds = Some(OsSeedProvider);
        self
    }

    pub fn with_os_entropy(mut self) -> Self {
        self.entropy = Some(OsEntropyProvider);
        self
    }

    pub fn with_system_clock(mut self) -> Self {
        self.clock = Some(SystemClock::default());
        self
    }
}

impl<W: Write> EffectProvider for StreamProvider<W> {
    fn supports(&self, capability: Capability) -> bool {
        match capability {
            Capability::Stdout => self.stdout.is_some(),
            Capability::Stderr => self.stderr.is_some(),
            Capability::Arguments => self.args.is_some(),
            Capability::Environment => self.environment,
            Capability::RandomSystem => self.seeds.is_some(),
            Capability::CryptoEntropy => self.entropy.is_some(),
            Capability::MonotonicClock | Capability::WallClock | Capability::Timer => {
                self.clock.is_some()
            }
            Capability::ReadText
            | Capability::ReadFile
            | Capability::WriteText
            | Capability::Rename => false,
        }
    }

    fn os_entropy(&self) -> Option<&OsEntropyProvider> {
        self.entropy.as_ref()
    }

    fn system_seed(&mut self) -> Result<Result<u64, RandomError>, ExecutionFailure> {
        self.seeds
            .as_mut()
            .ok_or_else(|| missing(Capability::RandomSystem))?
            .system_seed()
    }

    fn print(&mut self, text: &str) -> Result<(), ProviderError> {
        let stdout = self
            .stdout
            .as_mut()
            .ok_or_else(|| missing(Capability::Stdout))?;
        write_line(stdout, text)
    }

    fn print_error(&mut self, text: &str) -> Result<(), ProviderError> {
        let stderr = self
            .stderr
            .as_mut()
            .ok_or_else(|| missing(Capability::Stderr))?;
        write_line(stderr, text)
    }

    fn args(&mut self) -> Result<Vec<OsString>, ProviderError> {
        self.args
            .clone()
            .ok_or_else(|| missing(Capability::Arguments).into())
    }

    fn env(&mut self, name: &str) -> Result<Option<OsString>, ProviderError> {
        if !self.environment {
            return Err(missing(Capability::Environment).into());
        }
        Ok(std::env::var_os(name))
    }

    fn monotonic_now(&mut self) -> Result<Instant, ProviderError> {
        Ok(self
            .clock
            .as_mut()
            .ok_or_else(|| missing(Capability::MonotonicClock))?
            .monotonic_now()?)
    }

    fn wall_now(&mut self) -> Result<Timestamp, ProviderError> {
        self.clock
            .as_ref()
            .ok_or_else(|| missing(Capability::WallClock))?;
        Ok(SystemClock::wall_now()?)
    }

    fn sleep(&mut self, duration: Duration) -> Result<(), ProviderError> {
        self.clock
            .as_ref()
            .ok_or_else(|| missing(Capability::Timer))?;
        std::thread::sleep(duration.for_sleep()?);
        Ok(())
    }

    fn sleep_until(&mut self, deadline: &Instant) -> Result<(), ProviderError> {
        Ok(self
            .clock
            .as_mut()
            .ok_or_else(|| missing(Capability::Timer))?
            .sleep_until(deadline)?)
    }
}

fn write_line(writer: &mut impl Write, text: &str) -> Result<(), ProviderError> {
    writeln!(writer, "{text}")
        .and_then(|()| writer.flush())
        .map_err(|error| match error.kind() {
            std::io::ErrorKind::BrokenPipe => IoError::BrokenPipe.into(),
            _ => IoError::Unavailable.into(),
        })
}

/// Deterministic in-memory files, process inputs and streams. It never
/// interprets a file key as an operating-system path.
#[derive(Default)]
pub struct VirtualProvider {
    files: BTreeMap<OsString, String>,
    stdout: String,
    stderr: String,
    args: Vec<OsString>,
    env: BTreeMap<String, OsString>,
    seeds: Option<VirtualSeedProvider>,
    clock: Option<VirtualClock>,
}

impl VirtualProvider {
    pub fn with_file(mut self, path: impl Into<String>, text: impl Into<String>) -> Self {
        self.files.insert(path.into().into(), text.into());
        self
    }

    pub fn with_native_file(mut self, path: impl Into<OsString>, text: impl Into<String>) -> Self {
        self.files.insert(path.into(), text.into());
        self
    }

    pub fn with_args(mut self, args: Vec<OsString>) -> Self {
        self.args = args;
        self
    }

    pub fn with_env(mut self, name: impl Into<String>, value: impl Into<OsString>) -> Self {
        self.env.insert(name.into(), value.into());
        self
    }

    pub fn with_seed_provider(mut self, seeds: VirtualSeedProvider) -> Self {
        self.seeds = Some(seeds);
        self
    }

    pub fn file(&self, path: &str) -> Option<&str> {
        self.native_file(OsStr::new(path))
    }

    pub fn native_file(&self, path: &OsStr) -> Option<&str> {
        self.files.get(path).map(String::as_str)
    }

    pub fn stdout(&self) -> &str {
        &self.stdout
    }

    pub fn stderr(&self) -> &str {
        &self.stderr
    }

    pub fn with_clock(mut self, clock: VirtualClock) -> Self {
        self.clock = Some(clock);
        self
    }

    fn clock(&mut self, capability: Capability) -> Result<&mut VirtualClock, ProviderError> {
        self.clock
            .as_mut()
            .ok_or_else(|| missing(capability).into())
    }
}

impl EffectProvider for VirtualProvider {
    fn supports(&self, capability: Capability) -> bool {
        match capability {
            Capability::RandomSystem => self.seeds.is_some(),
            Capability::CryptoEntropy => false,
            Capability::MonotonicClock | Capability::WallClock | Capability::Timer => {
                self.clock.is_some()
            }
            Capability::ReadText
            | Capability::ReadFile
            | Capability::WriteText
            | Capability::Rename
            | Capability::Stdout
            | Capability::Stderr
            | Capability::Arguments
            | Capability::Environment => true,
        }
    }

    fn system_seed(&mut self) -> Result<Result<u64, RandomError>, ExecutionFailure> {
        self.seeds
            .as_mut()
            .ok_or_else(|| missing(Capability::RandomSystem))?
            .system_seed()
    }

    fn read_text(&mut self, path: &str) -> Result<String, ProviderError> {
        self.read_native_text(OsStr::new(path))
    }

    fn read_native_text(&mut self, path: &OsStr) -> Result<String, ProviderError> {
        self.files
            .get(path)
            .cloned()
            .ok_or(IoError::NotFound.into())
    }

    fn open_read(&mut self, path: &OsStr) -> Result<Box<dyn ScopedFile>, ProviderError> {
        let text = self.files.get(path).ok_or(IoError::NotFound)?;
        Ok(Box::new(std::io::Cursor::new(text.clone())))
    }

    fn write_text(&mut self, path: &str, text: &str) -> Result<(), ProviderError> {
        self.write_native_text(OsStr::new(path), text)
    }

    fn write_native_text(&mut self, path: &OsStr, text: &str) -> Result<(), ProviderError> {
        self.files.insert(path.into(), text.into());
        Ok(())
    }

    fn rename(&mut self, source: &str, destination: &str) -> Result<(), ProviderError> {
        self.rename_native(OsStr::new(source), OsStr::new(destination))
    }

    fn rename_native(&mut self, source: &OsStr, destination: &OsStr) -> Result<(), ProviderError> {
        let text = self.files.remove(source).ok_or(IoError::NotFound)?;
        self.files.insert(destination.into(), text);
        Ok(())
    }

    fn print(&mut self, text: &str) -> Result<(), ProviderError> {
        self.stdout.push_str(text);
        self.stdout.push('\n');
        Ok(())
    }

    fn print_error(&mut self, text: &str) -> Result<(), ProviderError> {
        self.stderr.push_str(text);
        self.stderr.push('\n');
        Ok(())
    }

    fn args(&mut self) -> Result<Vec<OsString>, ProviderError> {
        Ok(self.args.clone())
    }

    fn env(&mut self, name: &str) -> Result<Option<OsString>, ProviderError> {
        Ok(self.env.get(name).cloned())
    }

    fn monotonic_now(&mut self) -> Result<Instant, ProviderError> {
        Ok(self.clock(Capability::MonotonicClock)?.monotonic_now())
    }

    fn wall_now(&mut self) -> Result<Timestamp, ProviderError> {
        Ok(self.clock(Capability::WallClock)?.wall_now()?)
    }

    fn sleep(&mut self, duration: Duration) -> Result<(), ProviderError> {
        Ok(self.clock(Capability::Timer)?.sleep(duration)?)
    }

    fn sleep_until(&mut self, deadline: &Instant) -> Result<(), ProviderError> {
        Ok(self.clock(Capability::Timer)?.sleep_until(deadline)?)
    }
}

impl ScopedFile for std::io::Cursor<String> {
    fn read_up_to(&mut self, limit: u64) -> Result<Vec<u8>, ProviderError> {
        use std::io::Read;
        let mut bytes = Vec::new();
        self.take(limit)
            .read_to_end(&mut bytes)
            .map_err(|_| IoError::Unavailable)?;
        Ok(bytes)
    }

    fn release(self: Box<Self>) -> Result<(), ProviderError> {
        Ok(())
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum HostOp {
    ReadText,
    WithFile,
    ReadUpTo,
    WriteText,
    Rename,
    Print,
    PrintOrFail,
    TryReadText,
    TryWriteText,
    TryRename,
    TryPrint,
    PrintError,
    SystemSeed,
    Crypto(CryptoOp),
    Time(TimeOp),
    Process(ProcessOp),
}

impl HostOp {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::ReadText => "readText",
            Self::WithFile => "withFile",
            Self::ReadUpTo => "readUpTo",
            Self::WriteText => "writeText",
            Self::Rename => "rename",
            Self::Print => "print",
            Self::PrintOrFail => "printOrFail",
            Self::TryReadText => "tryReadText",
            Self::TryWriteText => "tryWriteText",
            Self::TryRename => "tryRename",
            Self::TryPrint => "tryPrint",
            Self::PrintError => "printError",
            Self::SystemSeed => "systemSeed",
            Self::Crypto(op) => op.name(),
            Self::Time(op) => op.name(),
            Self::Process(op) => op.name(),
        }
    }

    pub(crate) fn capability(self) -> Option<Capability> {
        Some(match self {
            Self::ReadText | Self::TryReadText => Capability::ReadText,
            Self::WithFile | Self::ReadUpTo => Capability::ReadFile,
            Self::WriteText | Self::TryWriteText => Capability::WriteText,
            Self::Rename | Self::TryRename => Capability::Rename,
            Self::Print | Self::TryPrint | Self::PrintOrFail => Capability::Stdout,
            Self::PrintError => Capability::Stderr,
            Self::SystemSeed => Capability::RandomSystem,
            Self::Crypto(op) => return op.capability(),
            Self::Time(op) => return op.capability(),
            Self::Process(op) => return op.capability(),
        })
    }

    pub(crate) fn returns_result(self) -> bool {
        matches!(
            self,
            Self::TryReadText
                | Self::TryWriteText
                | Self::TryRename
                | Self::TryPrint
                | Self::Print
                | Self::PrintError
                | Self::SystemSeed
        ) || matches!(self, Self::Process(op) if op.returns_result())
    }

    pub(crate) fn effect(self) -> Option<&'static str> {
        self.capability().map(|capability| match capability {
            Capability::Rename => Capability::WriteText.name(),
            Capability::ReadFile => Capability::ReadText.name(),
            capability => capability.name(),
        })
    }

    pub(crate) fn arity(self) -> usize {
        match self {
            Self::SystemSeed => 0,
            Self::WithFile => 3,
            Self::ReadUpTo => 2,
            Self::WriteText | Self::TryWriteText | Self::Rename | Self::TryRename => 2,
            Self::ReadText
            | Self::TryReadText
            | Self::Print
            | Self::TryPrint
            | Self::PrintOrFail
            | Self::PrintError => 1,
            Self::Crypto(op) => op.arity(),
            Self::Time(op) => op.arity(),
            Self::Process(op) => op.arity(),
        }
    }
}

macro_rules! host_ops {
    ($ops:ident { $($variant:ident, $name:literal, $arity:literal, $cap:expr;)* }) => {
        #[derive(Clone, Copy, Debug)]
        pub(crate) enum $ops { $($variant),* }

        impl $ops {
            pub(super) fn named(name: &str) -> Option<Self> {
                match name {
                    $($name => Some(Self::$variant),)*
                    _ => None,
                }
            }

            pub(crate) fn name(self) -> &'static str {
                match self { $(Self::$variant => $name,)* }
            }

            fn arity(self) -> usize {
                match self { $(Self::$variant => $arity,)* }
            }

            fn capability(self) -> Option<Capability> {
                match self { $(Self::$variant => $cap,)* }
            }
        }
    };
}

host_ops! { CryptoOp {
    SecureBytes, "secureBytes", 1, Some(Capability::CryptoEntropy);
    GenerateSigningKey, "generateSigningKey", 0, Some(Capability::CryptoEntropy);
    EntropyStatus, "entropyStatus", 1, None;
    PublicKey, "publicKey", 1, None;
    Sign, "signMessage", 2, None;
    Verify, "verify", 3, None;
} }

host_ops! { TimeOp {
    Nanoseconds, "nanoseconds", 1, None;
    Milliseconds, "milliseconds", 1, None;
    Seconds, "seconds", 1, None;
    AsNanoseconds, "asNanoseconds", 1, None;
    AddDuration, "addDuration", 2, None;
    SubtractDuration, "subtractDuration", 2, None;
    After, "after", 2, None;
    Since, "since", 2, None;
    Reached, "reached", 2, None;
    FromUnixNanoseconds, "fromUnixNanoseconds", 1, None;
    UnixNanoseconds, "unixNanoseconds", 1, None;
    FormatTimestamp, "formatTimestamp", 3, None;
    MonotonicNow, "monotonicNow", 0, Some(Capability::MonotonicClock);
    WallNow, "wallNow", 0, Some(Capability::WallClock);
    Sleep, "sleep", 1, Some(Capability::Timer);
    SleepUntil, "sleepUntil", 1, Some(Capability::Timer);
} }

host_ops! { ProcessOp {
    PathFromText, "fromText", 1, None;
    PathFromNative, "fromNative", 1, None;
    Join, "join", 2, None;
    Display, "display", 1, None;
    Decode, "decode", 1, None;
    Args, "args", 0, Some(Capability::Arguments);
    EnvGet, "get", 1, Some(Capability::Environment);
} }

impl ProcessOp {
    pub(crate) fn returns_result(self) -> bool {
        matches!(self, Self::Join | Self::Decode | Self::Args | Self::EnvGet)
    }
}
