//! Explicit host dispatch for the ordered scalar interpreter.
use super::{Duration, Instant, Timestamp, VirtualClock, time::SystemClock};
use crate::crypto::{EntropyError, OsEntropyProvider, SecretBytes, SigningKey};
use crate::observe::effects::{Attempts, EffectTrace, Outcome};
use crate::random::{Key, RandomError, VirtualSeedProvider};
use crate::{ExecutionFailure, FailureClass};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Write,
    sync::Arc,
};

pub use crate::composite::scalars::IoError;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Capability {
    ReadText,
    WriteText,
    Rename,
    Stdout,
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
            Self::WriteText => "fs.write",
            Self::Rename => "fs.rename",
            Self::Stdout => "io.stdout",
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
    reads: BTreeSet<String>,
    writes: BTreeSet<String>,
    stdout: bool,
    random_system: bool,
    crypto_entropy: bool,
    monotonic_clock: bool,
    wall_clock: bool,
    timer: bool,
}

impl EffectGrants {
    pub fn read(mut self, path: impl Into<String>) -> Self {
        self.reads.insert(path.into());
        self
    }

    pub fn write(mut self, path: impl Into<String>) -> Self {
        self.writes.insert(path.into());
        self
    }

    pub fn stdout(mut self) -> Self {
        self.stdout = true;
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

    pub(crate) fn read_text(&mut self, path: &str) -> Result<Arc<str>, ProviderError> {
        let allowed = self.allows(|grants| grants.reads.contains(path));
        let mut attempts = self
            .trace
            .as_deref_mut()
            .and_then(|trace| trace.call(Capability::ReadText, self.virtual_tick));
        let result = if allowed {
            self.provider
                .read_text_with_attempts(path, attempts.as_mut())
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

    pub(crate) fn write_text(&mut self, path: &str, text: &str) -> Result<(), ProviderError> {
        self.dispatch(
            Capability::WriteText,
            |grants| grants.writes.contains(path),
            |provider, attempts| provider.write_text_with_attempts(path, text, attempts),
        )
    }

    pub(crate) fn rename(&mut self, source: &str, destination: &str) -> Result<(), ProviderError> {
        self.dispatch(
            Capability::Rename,
            |grants| grants.writes.contains(source) && grants.writes.contains(destination),
            |provider, attempts| provider.rename_with_attempts(source, destination, attempts),
        )
    }

    pub(crate) fn print(&mut self, text: &str) -> Result<(), ProviderError> {
        self.dispatch(
            Capability::Stdout,
            |grants| grants.stdout,
            |provider, attempts| provider.print_with_attempts(text, attempts),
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
    clock: Option<SystemClock>,
    seeds: Option<OsSeedProvider>,
    entropy: Option<OsEntropyProvider>,
}

impl<W: Write> StreamProvider<W> {
    pub fn new(stdout: Option<W>) -> Self {
        Self {
            stdout,
            clock: None,
            seeds: None,
            entropy: None,
        }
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
            Capability::RandomSystem => self.seeds.is_some(),
            Capability::CryptoEntropy => self.entropy.is_some(),
            Capability::MonotonicClock | Capability::WallClock | Capability::Timer => {
                self.clock.is_some()
            }
            Capability::ReadText | Capability::WriteText | Capability::Rename => false,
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
        writeln!(stdout, "{text}")
            .and_then(|()| stdout.flush())
            .map_err(|_| {
                ExecutionFailure::new(FailureClass::HostAbort, "print", "output stream failed")
                    .into()
            })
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

/// Deterministic in-memory file and stdout implementation. It never
/// interprets a file key as an operating-system path.
#[derive(Default)]
pub struct VirtualProvider {
    files: BTreeMap<String, String>,
    stdout: String,
    seeds: Option<VirtualSeedProvider>,
    clock: Option<VirtualClock>,
}

impl VirtualProvider {
    pub fn with_file(mut self, path: impl Into<String>, text: impl Into<String>) -> Self {
        self.files.insert(path.into(), text.into());
        self
    }

    pub fn with_seed_provider(mut self, seeds: VirtualSeedProvider) -> Self {
        self.seeds = Some(seeds);
        self
    }

    pub fn file(&self, path: &str) -> Option<&str> {
        self.files.get(path).map(String::as_str)
    }

    pub fn stdout(&self) -> &str {
        &self.stdout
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
            | Capability::WriteText
            | Capability::Rename
            | Capability::Stdout => true,
        }
    }

    fn system_seed(&mut self) -> Result<Result<u64, RandomError>, ExecutionFailure> {
        self.seeds
            .as_mut()
            .ok_or_else(|| missing(Capability::RandomSystem))?
            .system_seed()
    }

    fn read_text(&mut self, path: &str) -> Result<String, ProviderError> {
        self.files
            .get(path)
            .cloned()
            .ok_or(IoError::NotFound.into())
    }

    fn write_text(&mut self, path: &str, text: &str) -> Result<(), ProviderError> {
        self.files.insert(path.into(), text.into());
        Ok(())
    }

    fn rename(&mut self, source: &str, destination: &str) -> Result<(), ProviderError> {
        let text = self.files.remove(source).ok_or(IoError::NotFound)?;
        self.files.insert(destination.into(), text);
        Ok(())
    }

    fn print(&mut self, text: &str) -> Result<(), ProviderError> {
        self.stdout.push_str(text);
        self.stdout.push('\n');
        Ok(())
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

#[derive(Clone, Copy, Debug)]
pub(crate) enum HostOp {
    ReadText,
    WriteText,
    Rename,
    Print,
    TryReadText,
    TryWriteText,
    TryRename,
    TryPrint,
    SystemSeed,
    Crypto(CryptoOp),
    Time(TimeOp),
}

impl HostOp {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::ReadText => "readText",
            Self::WriteText => "writeText",
            Self::Rename => "rename",
            Self::Print => "print",
            Self::TryReadText => "tryReadText",
            Self::TryWriteText => "tryWriteText",
            Self::TryRename => "tryRename",
            Self::TryPrint => "tryPrint",
            Self::SystemSeed => "systemSeed",
            Self::Crypto(op) => op.name(),
            Self::Time(op) => op.name(),
        }
    }

    pub(crate) fn capability(self) -> Option<Capability> {
        Some(match self {
            Self::ReadText | Self::TryReadText => Capability::ReadText,
            Self::WriteText | Self::TryWriteText => Capability::WriteText,
            Self::Rename | Self::TryRename => Capability::Rename,
            Self::Print | Self::TryPrint => Capability::Stdout,
            Self::SystemSeed => Capability::RandomSystem,
            Self::Crypto(op) => return op.capability(),
            Self::Time(op) => return op.capability(),
        })
    }

    pub(crate) fn returns_result(self) -> bool {
        matches!(
            self,
            Self::TryReadText
                | Self::TryWriteText
                | Self::TryRename
                | Self::TryPrint
                | Self::SystemSeed
        )
    }

    pub(crate) fn effect(self) -> Option<&'static str> {
        self.capability().map(|capability| match capability {
            Capability::Rename => Capability::WriteText.name(),
            capability => capability.name(),
        })
    }

    pub(crate) fn arity(self) -> usize {
        match self {
            Self::SystemSeed => 0,
            Self::WriteText | Self::TryWriteText | Self::Rename | Self::TryRename => 2,
            Self::ReadText | Self::TryReadText | Self::Print | Self::TryPrint => 1,
            Self::Crypto(op) => op.arity(),
            Self::Time(op) => op.arity(),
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
