//! Explicit host dispatch for the ordered scalar interpreter.
use super::network::{
    ConnectTarget, NetworkTransport, ResolveTarget, SocketScope, SocketWait, wait_for,
};
use super::{DEFAULT_READ_LIMIT, ReadOutput, ReadRequest, bounded_read, stop};
use super::{Duration, Instant, Timestamp, VirtualClock, time::SystemClock};
use super::{Interrupt, Stop};
use crate::crypto::{EntropyError, OsEntropyProvider, SecretBytes, SigningKey};
use crate::observe::effects::{Attempts, EffectTrace, Outcome, Paused};
use crate::random::{Key, RandomError, VirtualSeedProvider};
use crate::replay::Request as ReplayRequest;
use crate::{ExecutionFailure, FailureClass};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::{OsStr, OsString},
    io::{Cursor, Read, Write},
    net::SocketAddr,
    sync::Arc,
};

pub use crate::composite::scalars::IoError;
mod contract;
pub(crate) use flow::flow_failure;
pub use flow::{FlowPolicy, Release, ReleaseAudit};
mod flow;
mod network;
pub(crate) use contract::denied as provider_grant_denied;
pub use contract::{ProviderContract, ProviderRecovery, ProviderRequirements, ProviderSignature};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Capability {
    ReadText,
    ReadFile,
    WriteText,
    Rename,
    Stdin,
    ReplaceFileAtomic,
    Stdout,
    Stderr,
    Arguments,
    Environment,
    RandomSystem,
    CryptoEntropy,
    MonotonicClock,
    WallClock,
    Timer,
    NetResolve,
    NetConnect,
    NetListen,
    NetStream,
    TenantRestore,
}

impl Capability {
    pub fn named(name: &str) -> Option<Self> {
        let mut all = Self::ALL.into_iter();
        all.find(|capability| capability.name() == name)
    }

    pub(crate) const ALL: [Self; 20] = [
        Self::ReadText,
        Self::ReadFile,
        Self::WriteText,
        Self::Rename,
        Self::Stdin,
        Self::ReplaceFileAtomic,
        Self::Stdout,
        Self::Stderr,
        Self::Arguments,
        Self::Environment,
        Self::RandomSystem,
        Self::CryptoEntropy,
        Self::MonotonicClock,
        Self::WallClock,
        Self::Timer,
        Self::NetResolve,
        Self::NetConnect,
        Self::NetListen,
        Self::NetStream,
        Self::TenantRestore,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Self::ReadText => "fs.read",
            Self::ReadFile => "fs.readFile",
            Self::WriteText => "fs.write",
            Self::Rename => "fs.rename",
            Self::Stdin => "io.stdin",
            Self::ReplaceFileAtomic => "fs.replace_atomic",
            Self::Stdout => "io.stdout",
            Self::Stderr => "io.stderr",
            Self::Arguments => "cli.args",
            Self::Environment => "env.get",
            Self::RandomSystem => "random.system",
            Self::CryptoEntropy => "crypto.entropy",
            Self::MonotonicClock => "time.monotonic",
            Self::WallClock => "time.wall",
            Self::Timer => "time.timer",
            Self::NetResolve => "net.resolve",
            Self::NetConnect => "net.connect",
            Self::NetListen => "net.listen",
            Self::NetStream => "net.stream",
            Self::TenantRestore => "tenant.restore",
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

    /// Advertise a stable, side-effect-free contract for a typed dispatch.
    /// Existing providers advertise their supported V1 methods with no
    /// recovery guarantee. An implementation may supply a narrower contract.
    fn provider_contract(&self, signature: ProviderSignature) -> Option<ProviderContract> {
        signature
            .supported_by(self)
            .then_some(ProviderContract::new(
                signature,
                ProviderRecovery::NonRecoverable,
            ))
    }

    /// Revalidate a stable, non-recycled tenant ID against the current
    /// authoritative registry. Called only after all grant layers allow
    /// this ID. Return a modeled error for an absent or inactive tenant.
    fn validate_tenant(&mut self, _id: &str) -> Result<(), ProviderError> {
        Err(missing(Capability::TenantRestore).into())
    }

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

    /// Say which request to stop the program, such as SIGTERM, ends the waits
    /// that follow early. Return how far a request has gone.
    fn interrupt_waits(&mut self, _by: Interrupt) -> Stop {
        Stop::Running
    }

    /// Opt into deterministic, resumable scheduling for scalar task scopes.
    fn schedules_tasks(&self) -> bool {
        false
    }

    fn choose_task(
        &mut self,
        _runnable: Vec<crate::simulation::scheduler::SpawnPath>,
    ) -> Result<usize, ExecutionFailure> {
        unreachable!("only task-scheduling providers choose tasks")
    }

    fn set_task_path(&mut self, _path: &crate::simulation::scheduler::SpawnPath) {}

    /// Whether the run has ended, for example in a simulated crash. Nothing
    /// is released then.
    fn halted(&self) -> bool {
        false
    }

    /// A deadline operation compared `deadline` with the clock, or closed.
    fn observe_deadline(&mut self, _deadline: &Instant) {}

    /// A task was cancelled while it waited at `site`, or before it started.
    fn observe_cancelled(
        &mut self,
        _path: &crate::simulation::scheduler::SpawnPath,
        _site: Option<&crate::SourceSpan>,
    ) {
    }

    fn schedule_task_timer(
        &mut self,
        _request: crate::simulation::SleepRequest,
    ) -> Result<crate::simulation::Timer, ProviderError> {
        Err(missing(Capability::Timer).into())
    }

    fn admit_task_timers(
        &mut self,
        _advance: bool,
        _deadline: Option<&Instant>,
    ) -> Result<Vec<crate::simulation::Timer>, ExecutionFailure> {
        Ok(Vec::new())
    }

    fn cancel_task_timer(&mut self, _timer: crate::simulation::Timer) {}

    /// The instant at which a pending timer is due, if the provider keeps
    /// task timers on its own clock.
    fn task_timer_deadline(&self, _timer: crate::simulation::Timer) -> Option<Instant> {
        None
    }

    /// Whether the task clock follows real time. Tasks can then wait for real
    /// sockets while others run. Otherwise a socket operation blocks them all.
    fn waits_for_sockets(&self) -> bool {
        false
    }

    /// The clock that task timers use. Scheduling providers can read it
    /// without charging or recording an effect. A provider that supports
    /// `Timer` needs a clock here for tasks to sleep.
    fn task_clock(&mut self) -> Result<Instant, ProviderError> {
        self.monotonic_now()
    }

    fn task_timer_pending(&self, _timer: crate::simulation::Timer) -> bool {
        false
    }

    fn virtual_tick(&self) -> Option<u64> {
        None
    }

    #[doc(hidden)]
    fn replay_position(&self) -> Option<(u64, u64)> {
        None
    }

    #[doc(hidden)]
    fn replay_before(&mut self, _request: &ReplayRequest) -> Result<(), ExecutionFailure> {
        Ok(())
    }

    #[doc(hidden)]
    fn replay_after(
        &mut self,
        _request: ReplayRequest,
        _outcome: serde_json::Value,
    ) -> Result<(), ExecutionFailure> {
        Ok(())
    }

    /// Read strict UTF-8 with [`DEFAULT_READ_LIMIT`] as the byte quota.
    fn read_text(&mut self, _path: &str) -> Result<String, ProviderError> {
        Err(missing(Capability::ReadText).into())
    }

    /// Open a new independent cursor for the authorized provider key.
    fn open_read(&mut self, _path: &OsStr) -> Result<Box<dyn ScopedFile>, ProviderError> {
        Err(missing(Capability::ReadFile).into())
    }

    fn read_file(
        &mut self,
        file: &mut dyn ScopedFile,
        limit: u64,
    ) -> Result<Vec<u8>, ProviderError> {
        file.read_up_to(limit)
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

    /// Read at most the requested number of content bytes, probing one
    /// extra byte to detect overflow. Return the requested output variant.
    fn read_bounded(
        &mut self,
        _path: &OsStr,
        _request: ReadRequest,
    ) -> Result<ReadOutput, ProviderError> {
        Err(IoError::Unavailable.into())
    }

    /// Support explicit byte and text limits under the existing `fs.read`
    /// authority. Legacy providers may still implement only `read_text`.
    fn supports_bounded_read(&self) -> bool {
        false
    }

    fn read_bounded_with_attempts(
        &mut self,
        path: &OsStr,
        request: ReadRequest,
        attempts: Option<&mut Attempts<'_>>,
    ) -> Result<ReadOutput, ProviderError> {
        match attempts {
            Some(attempts) => attempts.read(|| self.read_bounded(path, request)),
            None => self.read_bounded(path, request),
        }
    }

    /// Consume the bound input stream through EOF, or stop at overflow or
    /// another error. Return the requested output variant.
    fn read_stdin(&mut self, _request: ReadRequest) -> Result<ReadOutput, ProviderError> {
        Err(missing(Capability::Stdin).into())
    }

    fn read_stdin_with_attempts(
        &mut self,
        request: ReadRequest,
        attempts: Option<&mut Attempts<'_>>,
    ) -> Result<ReadOutput, ProviderError> {
        match attempts {
            Some(attempts) => attempts.read(|| self.read_stdin(request)),
            None => self.read_stdin(request),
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

    /// Replace one file atomically and sync both the data and the directory.
    /// Do not advertise this capability for ordinary writes or a model that
    /// does not implement this durability contract.
    fn replace_file_atomic(&mut self, _path: &str, _bytes: &[u8]) -> Result<(), ProviderError> {
        Err(missing(Capability::ReplaceFileAtomic).into())
    }

    fn replace_file_atomic_with_attempts(
        &mut self,
        path: &str,
        bytes: &[u8],
        attempts: Option<&mut Attempts<'_>>,
    ) -> Result<(), ProviderError> {
        observe_mutation(attempts, || self.replace_file_atomic(path, bytes))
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

    fn replace_native_file_atomic(
        &mut self,
        path: &OsStr,
        bytes: &[u8],
    ) -> Result<(), ProviderError> {
        self.replace_file_atomic(path.to_str().ok_or(IoError::InvalidText)?, bytes)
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
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct EffectGrants {
    // `crate::os` is for the browser build of the website.
    #[serde(
        deserialize_with = "native_keys",
        serialize_with = "crate::os::json_set"
    )]
    reads: BTreeSet<OsString>,
    #[serde(
        deserialize_with = "native_keys",
        serialize_with = "crate::os::json_set"
    )]
    writes: BTreeSet<OsString>,
    stdin: bool,
    stdout: bool,
    stderr: bool,
    args: bool,
    env: BTreeSet<String>,
    random_system: bool,
    crypto_entropy: bool,
    monotonic_clock: bool,
    wall_clock: bool,
    timer: bool,
    net_resolve: BTreeSet<ResolveTarget>,
    net_connect: BTreeSet<ConnectTarget>,
    net_listen: BTreeSet<SocketAddr>,
    releases: BTreeSet<String>,
    tenant_restore: BTreeSet<String>,
}

fn native_keys<'de, D: serde::Deserializer<'de>>(input: D) -> Result<BTreeSet<OsString>, D::Error> {
    Ok(BTreeSet::<String>::deserialize(input)?
        .into_iter()
        .map(OsString::from)
        .collect())
}

/// What a package may connect to, listen at and resolve.
pub(crate) type NetworkCeiling<'a> = (
    &'a BTreeSet<ConnectTarget>,
    &'a BTreeSet<SocketAddr>,
    &'a BTreeSet<ResolveTarget>,
);

impl EffectGrants {
    pub(crate) fn native_ceiling(&self) -> (&BTreeSet<OsString>, &BTreeSet<OsString>, bool, bool) {
        (&self.reads, &self.writes, self.args, self.stdout)
    }
    pub(crate) fn native_clock_ceiling(&self) -> (bool, bool, bool) {
        (self.monotonic_clock, self.wall_clock, self.timer)
    }
    pub(crate) fn native_environment_ceiling(&self) -> &BTreeSet<String> {
        &self.env
    }
    pub(crate) fn native_network_ceiling(&self) -> NetworkCeiling<'_> {
        (&self.net_connect, &self.net_listen, &self.net_resolve)
    }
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

    pub fn stdin(mut self) -> Self {
        self.stdin = true;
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

    pub fn restore_tenant(mut self, id: impl Into<String>) -> Self {
        self.tenant_restore.insert(id.into());
        self
    }

    pub(crate) fn allows_write(&self, path: &OsStr) -> bool {
        self.writes.contains(path)
    }

    pub(crate) fn allows_read(&self, path: &OsStr) -> bool {
        self.reads.contains(path)
    }

    pub(crate) fn allows_stderr(&self) -> bool {
        self.stderr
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

    pub fn net_resolve(mut self, target: ResolveTarget) -> Self {
        self.net_resolve.insert(target);
        self
    }

    pub fn net_connect(mut self, target: ConnectTarget) -> Self {
        self.net_connect.insert(target);
        self
    }

    pub fn net_listen(mut self, endpoint: SocketAddr) -> Self {
        self.net_listen.insert(endpoint);
        self
    }
}

/// Timers of parked tasks, for providers that do not schedule tasks.
#[derive(Default)]
struct TaskTimers {
    next: u64,
    pending: BTreeMap<crate::simulation::Timer, PendingTimer>,
    /// How often tasks took turns since the last look at the sockets.
    turns: u32,
}

struct PendingTimer {
    deadline: Instant,
    /// The timer is also due when this socket is ready.
    socket: Option<SocketWait>,
}

/// If there is always a task that can run, the sockets of waiting tasks are
/// looked at after this many turns.
pub(crate) const TURNS_PER_LOOK: u32 = 64;

/// Only a signal that ends the wait can cause this.
fn early_timer() -> ExecutionFailure {
    ExecutionFailure::new(
        FailureClass::HostAbort,
        "task.schedule",
        "timer returned before the deadline",
    )
}

/// Run-scoped provider and independently supplied authority ceilings.
pub struct EffectBindings<'a> {
    provider: &'a mut dyn EffectProvider,
    grants: [&'a EffectGrants; 3],
    restrictions: &'a [EffectGrants],
    trace: Option<&'a mut EffectTrace>,
    virtual_tick: Option<u64>,
    replay_site: usize,
    network: Option<&'a mut dyn NetworkTransport>,
    sockets: SocketScope,
    paused_calls: BTreeMap<crate::task::Path, Paused>,
    task_ceiling: Option<BTreeSet<Capability>>,
    task_timers: TaskTimers,
    requirements: ProviderRequirements,
    flow: Option<&'a FlowPolicy>,
    audit: Option<&'a mut dyn ReleaseAudit>,
    suppress_replay: bool,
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
            replay_site: 0,
            network: None,
            sockets: Default::default(),
            paused_calls: BTreeMap::new(),
            task_ceiling: None,
            task_timers: TaskTimers::default(),
            requirements: ProviderRequirements::default(),
            flow: None,
            audit: None,
            suppress_replay: false,
        }
    }

    /// Set launch checks without changing the bound provider or granting rights.
    pub fn with_requirements(mut self, requirements: ProviderRequirements) -> Self {
        self.requirements = requirements;
        self
    }

    /// Attach a separately authorized recorder. This grants no effects.
    pub fn with_trace(mut self, trace: &'a mut EffectTrace) -> Self {
        self.trace = Some(trace);
        self
    }

    /// Bind a transport without granting any network authority.
    pub fn with_network(mut self, transport: &'a mut dyn NetworkTransport) -> Self {
        self.network = Some(transport);
        self
    }

    pub(crate) fn at_virtual_tick(mut self, tick: u64) -> Self {
        self.virtual_tick = Some(tick);
        self
    }

    /// Borrow launcher providers for one application, with fresh owned
    /// resources and any additional package restrictions.
    pub(crate) fn for_application<'run>(
        &'run mut self,
        restrictions: &'run [EffectGrants],
    ) -> EffectBindings<'run> {
        EffectBindings {
            provider: self.provider,
            grants: self.grants,
            restrictions,
            trace: self.trace.as_deref_mut(),
            virtual_tick: self.virtual_tick,
            replay_site: self.replay_site,
            network: self
                .network
                .as_deref_mut()
                .map(|network| network as &mut dyn NetworkTransport),
            // An ordered invocation owns its sockets. No resource survives
            // into a later run using the same launcher bindings.
            sockets: Default::default(),
            paused_calls: BTreeMap::new(),
            task_ceiling: self.task_ceiling.clone(),
            task_timers: TaskTimers::default(),
            requirements: self.requirements,
            flow: self.flow,
            audit: self
                .audit
                .as_mut()
                .map(|audit| &mut **audit as &mut dyn ReleaseAudit),
            suppress_replay: self.suppress_replay,
        }
    }

    pub(crate) fn replace_task_ceiling(
        &mut self,
        ceiling: Option<BTreeSet<Capability>>,
    ) -> Option<BTreeSet<Capability>> {
        std::mem::replace(&mut self.task_ceiling, ceiling)
    }

    pub(crate) fn preflight(&self, capability: Capability) -> Result<(), ExecutionFailure> {
        let supported = match capability {
            Capability::CryptoEntropy => self.provider.os_entropy().is_some(),
            Capability::NetResolve
            | Capability::NetConnect
            | Capability::NetListen
            | Capability::NetStream => self.network.is_some(),
            _ => self.provider.supports(capability),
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

    pub(crate) fn task_allows(&self, capability: Capability) -> bool {
        self.task_ceiling
            .as_ref()
            .is_none_or(|ceiling| ceiling.contains(&capability))
    }

    pub(crate) fn validate_tenant(&mut self, id: &str) -> Result<(), ProviderError> {
        self.dispatch_effect(
            Capability::TenantRestore,
            |grants| grants.tenant_restore.contains(id),
            |provider, attempts| observe_read(attempts, || provider.validate_tenant(id)),
        )
    }

    pub(crate) fn require_task_timer(&self) -> Result<(), ProviderError> {
        if self.task_allows(Capability::Timer) && self.allows(|grants| grants.timer) {
            Ok(())
        } else {
            Err(IoError::Denied.into())
        }
    }

    pub(crate) fn before_step(&mut self) -> Result<(), ExecutionFailure> {
        self.virtual_tick = self.provider.virtual_tick().or(self.virtual_tick);
        self.provider.before_step()
    }

    pub(crate) fn requires_source_steps(&self) -> bool {
        self.provider.requires_source_steps()
    }

    pub(crate) fn interrupt_waits(&mut self, by: Interrupt) -> Stop {
        self.provider.interrupt_waits(by)
    }

    pub(crate) fn schedules_tasks(&self) -> bool {
        self.provider.schedules_tasks()
    }

    pub(crate) fn choose_task(
        &mut self,
        runnable: Vec<crate::simulation::scheduler::SpawnPath>,
    ) -> Result<usize, ExecutionFailure> {
        self.provider.choose_task(runnable)
    }

    pub(crate) fn set_task_path(&mut self, path: &crate::simulation::scheduler::SpawnPath) {
        self.provider.set_task_path(path);
    }

    pub(crate) fn halted(&self) -> bool {
        self.provider.halted()
    }

    pub(crate) fn observe_deadline(&mut self, deadline: &Instant) {
        self.provider.observe_deadline(deadline);
    }

    pub(crate) fn observe_cancelled(
        &mut self,
        path: &crate::simulation::scheduler::SpawnPath,
        site: Option<&crate::SourceSpan>,
    ) {
        self.provider.observe_cancelled(path, site);
    }

    pub(crate) fn schedule_task_timer(
        &mut self,
        request: crate::simulation::SleepRequest,
    ) -> Result<crate::simulation::Timer, ProviderError> {
        use crate::simulation::SleepRequest;
        if self.schedules_tasks() {
            return self.clock_call(
                Capability::Timer,
                |g| g.timer,
                |p| p.schedule_task_timer(request),
            );
        }
        let deadline = self.clock_call(
            Capability::Timer,
            |g| g.timer,
            |p| {
                if let SleepRequest::For(duration) = &request {
                    duration.for_sleep()?;
                }
                let now = p.task_clock()?;
                Ok(match request {
                    SleepRequest::For(duration) => now.checked_add(duration)?,
                    SleepRequest::Until(deadline) => {
                        // Refuse an instant from another clock now, not at the wait.
                        now.reached(&deadline)?;
                        deadline
                    }
                })
            },
        )?;
        Ok(self.start_timer(deadline, None))
    }

    fn start_timer(
        &mut self,
        deadline: Instant,
        socket: Option<SocketWait>,
    ) -> crate::simulation::Timer {
        let timer = crate::simulation::Timer {
            tick: 0,
            source: 0,
            ordinal: self.task_timers.next,
            task: crate::simulation::TaskId::ROOT,
        };
        self.task_timers.next += 1;
        let pending = PendingTimer { deadline, socket };
        self.task_timers.pending.insert(timer, pending);
        timer
    }

    /// Whether tasks can wait for sockets while others run.
    pub(crate) fn waits_for_sockets(&self) -> bool {
        !self.schedules_tasks() && self.provider.waits_for_sockets()
    }

    /// Start a timer that is due when the socket is ready, or when the
    /// operation gives up. The scheduler does this, so it needs no clock right.
    pub(crate) fn schedule_socket(
        &mut self,
        wait: SocketWait,
    ) -> Result<crate::simulation::Timer, ProviderError> {
        let left = wait
            .deadline
            .saturating_duration_since(std::time::Instant::now());
        let left = Duration::from_nanos(left.as_nanos().try_into().unwrap_or(i64::MAX));
        let deadline = self.provider.task_clock()?.checked_add(left)?;
        Ok(self.start_timer(deadline, Some(wait)))
    }

    /// Wait until a socket is ready, or until `end`. Return the timers of the
    /// sockets that are ready.
    fn wait_for_sockets(
        &mut self,
        now: &Instant,
        end: &Instant,
    ) -> Result<Vec<crate::simulation::Timer>, ProviderError> {
        self.task_timers.turns = 0;
        let limit = if now.reached(end)? {
            std::time::Duration::ZERO
        } else {
            std::time::Duration::from_nanos(end.since(now)?.as_nanos().unsigned_abs())
        };
        let waits = (self.task_timers.pending.iter())
            .filter_map(|(&timer, pending)| Some((timer, pending.socket.as_ref()?)));
        let (timers, sockets): (Vec<_>, Vec<_>) = waits.unzip();
        let ready = wait_for(sockets, limit);
        let mut ready = ready.into_iter();
        let mut timers = timers;
        timers.retain(|_| ready.next().expect("one answer per socket"));
        for timer in &timers {
            self.task_timers.pending.remove(timer);
        }
        Ok(timers)
    }

    /// Return the timers that are due, but none later than `ceiling`. With
    /// `advance` and no due timer, wait for the next one within the ceiling.
    pub(crate) fn admit_task_timers(
        &mut self,
        advance: bool,
        ceiling: Option<&Instant>,
    ) -> Result<Vec<crate::simulation::Timer>, ProviderError> {
        if self.schedules_tasks() {
            let timers = self.provider.admit_task_timers(advance, ceiling)?;
            self.virtual_tick = self.provider.virtual_tick().or(self.virtual_tick);
            return Ok(timers);
        }
        if self.task_timers.pending.is_empty() {
            return Ok(Vec::new());
        }
        let now = self.provider.task_clock()?;
        let mut due = self.take_due_timers(&now, ceiling)?;
        let sockets = (self.task_timers.pending.values()).any(|timer| timer.socket.is_some());
        if !due.is_empty() || !advance {
            self.task_timers.turns += u32::from(sockets);
            if self.task_timers.turns >= TURNS_PER_LOOK {
                due.extend(self.wait_for_sockets(&now, &now)?);
                due.sort_unstable();
            }
            return Ok(due);
        }
        // A socket can be ready before the ceiling although its own deadline
        // is later.
        let mut next = ceiling.filter(|_| sockets);
        for PendingTimer { deadline, .. } in self.task_timers.pending.values() {
            let within = match ceiling {
                Some(ceiling) => ceiling.reached(deadline)?,
                None => true,
            };
            if within
                && match next {
                    Some(next) => !deadline.reached(next)?,
                    None => true,
                }
            {
                next = Some(deadline);
            }
        }
        let Some(next) = next.cloned() else {
            return Ok(due);
        };
        if !sockets {
            let now = self.wait_until(&next)?;
            return self.take_due_timers(&now, ceiling);
        }
        let mut due = self.wait_for_sockets(&now, &next)?;
        let now = self.provider.task_clock()?;
        due.extend(self.take_due_timers(&now, ceiling)?);
        due.sort_unstable();
        if due.is_empty() && !now.reached(&next)? {
            return Err(early_timer().into());
        }
        Ok(due)
    }

    fn take_due_timers(
        &mut self,
        now: &Instant,
        ceiling: Option<&Instant>,
    ) -> Result<Vec<crate::simulation::Timer>, ProviderError> {
        let mut due = Vec::new();
        for (&timer, PendingTimer { deadline, .. }) in &self.task_timers.pending {
            let within = match ceiling {
                Some(ceiling) => ceiling.reached(deadline)?,
                None => true,
            };
            if within && now.reached(deadline)? {
                due.push(timer);
            }
        }
        for timer in &due {
            self.task_timers.pending.remove(timer);
        }
        Ok(due)
    }

    fn wait_until(&mut self, deadline: &Instant) -> Result<Instant, ProviderError> {
        self.provider.sleep_until(deadline)?;
        let now = self.provider.task_clock()?;
        if !now.reached(deadline)? {
            return Err(early_timer().into());
        }
        Ok(now)
    }

    /// Whether the task clock has reached `deadline`.
    pub(crate) fn task_deadline_passed(
        &mut self,
        deadline: &Instant,
    ) -> Result<bool, ProviderError> {
        Ok(self.provider.task_clock()?.reached(deadline)?)
    }

    /// Move the task clock to `deadline`. Return the timers that came due,
    /// whose tasks the caller must wake.
    pub(crate) fn wait_task_clock(
        &mut self,
        deadline: &Instant,
    ) -> Result<Vec<crate::simulation::Timer>, ProviderError> {
        let mut due = Vec::new();
        if !self.schedules_tasks() {
            self.wait_until(deadline)?;
            return Ok(due);
        }
        let request = crate::simulation::SleepRequest::Until(deadline.clone());
        let timer = self.provider.schedule_task_timer(request)?;
        while self.provider.task_timer_pending(timer) {
            due.extend(self.admit_task_timers(true, None)?);
        }
        Ok(due)
    }

    pub(crate) fn cancel_task_timer(&mut self, timer: crate::simulation::Timer) {
        self.task_timers.pending.remove(&timer);
        self.provider.cancel_task_timer(timer);
    }

    pub(crate) fn task_timer_deadline(&self, timer: crate::simulation::Timer) -> Option<Instant> {
        let own = self.task_timers.pending.get(&timer);
        let own = own.map(|pending| pending.deadline.clone());
        own.or_else(|| self.provider.task_timer_deadline(timer))
    }

    pub(crate) fn task_timer_pending(&self, timer: crate::simulation::Timer) -> bool {
        self.task_timers.pending.contains_key(&timer) || self.provider.task_timer_pending(timer)
    }

    pub(crate) fn replay_site(&mut self, index: usize) {
        self.replay_site = index;
    }

    fn replay_before(
        &mut self,
        capability: Capability,
        arguments: impl serde::Serialize,
    ) -> Result<Option<ReplayRequest>, ExecutionFailure> {
        if self.suppress_replay {
            return Ok(None);
        }
        let Some((task, tick)) = self.provider.replay_position() else {
            return Ok(None);
        };
        let request = ReplayRequest {
            site: format!("{}#{}", capability.name(), self.replay_site),
            task,
            tick,
            attempt: 1,
            arguments: serde_json::json!(arguments),
        };
        self.provider.replay_before(&request)?;
        Ok(Some(request))
    }

    fn replay_io<T>(
        &mut self,
        request: Option<ReplayRequest>,
        result: &Result<T, ProviderError>,
        value: impl FnOnce(&T) -> serde_json::Value,
    ) -> Result<(), ExecutionFailure> {
        if let Some(request) = request {
            use serde_json::json;
            let outcome = match result {
                Ok(result) => json!({"ok": value(result)}),
                Err(ProviderError::Modeled(IoError::InvalidUtf8(offset))) => {
                    json!({"error": "invalid_utf8", "byte_offset": offset})
                }
                Err(ProviderError::Modeled(error)) => json!({"error": error.code()}),
                Err(ProviderError::Abort(error)) => json!({"abort": error}),
            };
            self.provider.replay_after(request, outcome)?;
        }
        Ok(())
    }

    pub(crate) fn read_text(&mut self, path: &OsStr) -> Result<Arc<str>, ProviderError> {
        let request = self.replay_before(Capability::ReadText, [path.as_encoded_bytes()])?;
        let result = self.dispatch_effect(
            Capability::ReadText,
            |grants| grants.reads.contains(path),
            |provider, attempts| {
                let text = match (path.to_str(), attempts) {
                    (Some(path), attempts) => provider.read_text_with_attempts(path, attempts),
                    (None, Some(attempts)) => attempts.read(|| provider.read_native_text(path)),
                    (None, None) => provider.read_native_text(path),
                }?;
                // Older embedding providers implement only the text hook.
                if text.len() > DEFAULT_READ_LIMIT {
                    return Err(IoError::LimitExceeded.into());
                }
                Ok(Arc::<str>::from(text))
            },
        );
        self.replay_io(request, &result, |text| serde_json::json!(&**text))?;
        result
    }

    pub(crate) fn read_bounded(
        &mut self,
        path: Option<&OsStr>,
        limit: i64,
        text: bool,
    ) -> Result<ReadOutput, ProviderError> {
        let capability = if path.is_some() {
            Capability::ReadText
        } else {
            Capability::Stdin
        };
        let request =
            self.replay_before(capability, (path.map(OsStr::as_encoded_bytes), limit, text))?;
        let result = self.dispatch_effect(
            capability,
            |grants| path.map_or(grants.stdin, |path| grants.reads.contains(path)),
            |provider, attempts| {
                let limit = usize::try_from(limit).map_err(|_| IoError::InvalidLimit)?;
                let request = if text {
                    ReadRequest::Text(limit)
                } else {
                    ReadRequest::Bytes(limit)
                };
                match path {
                    Some(path) => provider.read_bounded_with_attempts(path, request, attempts),
                    None => provider.read_stdin_with_attempts(request, attempts),
                }
            },
        );
        self.replay_io(request, &result, |output| match output {
            ReadOutput::Bytes(bytes) => serde_json::json!({"bytes": bytes}),
            ReadOutput::Text(text) => serde_json::json!({"text": text}),
        })?;
        result
    }

    pub(crate) fn open_read(&mut self, path: &OsStr) -> Result<Box<dyn ScopedFile>, ProviderError> {
        self.dispatch_effect(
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
        let attempts = self
            .trace
            .as_deref_mut()
            .and_then(|trace| trace.call(Capability::ReadFile, self.virtual_tick));
        match attempts {
            Some(mut attempts) => {
                let result = attempts.io(invoke, false);
                attempts.finish(Outcome::provider(&result));
                result
            }
            None => invoke(),
        }
    }

    pub(crate) fn read_file(
        &mut self,
        file: &mut dyn ScopedFile,
        limit: u64,
    ) -> Result<Vec<u8>, ProviderError> {
        let attempts = self
            .trace
            .as_deref_mut()
            .and_then(|trace| trace.call(Capability::ReadFile, self.virtual_tick));
        match attempts {
            Some(mut attempts) => {
                let result = attempts.io(|| self.provider.read_file(file, limit), false);
                attempts.finish(Outcome::provider(&result));
                result
            }
            None => self.provider.read_file(file, limit),
        }
    }

    pub(crate) fn write_text(&mut self, path: &OsStr, text: &str) -> Result<(), ProviderError> {
        self.dispatch(
            Capability::WriteText,
            (path.as_encoded_bytes(), text),
            |grants| grants.allows_write(path),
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
            [source.as_encoded_bytes(), destination.as_encoded_bytes()],
            |grants| grants.writes.contains(source) && grants.writes.contains(destination),
            |provider, attempts| match (source.to_str(), destination.to_str()) {
                (Some(source), Some(destination)) => {
                    provider.rename_with_attempts(source, destination, attempts)
                }
                _ => observe_mutation(attempts, || provider.rename_native(source, destination)),
            },
        )
    }

    pub(crate) fn replace_file_atomic(
        &mut self,
        path: &OsStr,
        bytes: &[u8],
    ) -> Result<(), ProviderError> {
        self.dispatch(
            Capability::ReplaceFileAtomic,
            [path.as_encoded_bytes(), bytes],
            |grants| grants.writes.contains(path),
            |provider, attempts| match path.to_str() {
                Some(path) => provider.replace_file_atomic_with_attempts(path, bytes, attempts),
                None => observe_mutation(attempts, || {
                    provider.replace_native_file_atomic(path, bytes)
                }),
            },
        )
    }

    pub(crate) fn print(&mut self, text: &str) -> Result<(), ProviderError> {
        self.dispatch(
            Capability::Stdout,
            [text],
            |grants| grants.stdout,
            |provider, attempts| provider.print_with_attempts(text, attempts),
        )
    }

    pub(crate) fn print_error(&mut self, text: &str) -> Result<(), ProviderError> {
        self.dispatch(
            Capability::Stderr,
            [text],
            |grants| grants.stderr,
            |provider, attempts| provider.print_error_with_attempts(text, attempts),
        )
    }

    pub(crate) fn args(&mut self) -> Result<Vec<OsString>, ProviderError> {
        self.dispatch_effect(
            Capability::Arguments,
            |grants| grants.args,
            |provider, attempts| provider.args_with_attempts(attempts),
        )
    }

    pub(crate) fn env(&mut self, name: &str) -> Result<Option<OsString>, ProviderError> {
        self.dispatch_effect(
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

    fn dispatch(
        &mut self,
        capability: Capability,
        arguments: impl serde::Serialize,
        allows: impl Fn(&EffectGrants) -> bool,
        invoke: impl FnOnce(
            &mut dyn EffectProvider,
            Option<&mut Attempts<'_>>,
        ) -> Result<(), ProviderError>,
    ) -> Result<(), ProviderError> {
        let request = self.replay_before(capability, arguments)?;
        let result = self.dispatch_effect(capability, allows, invoke);
        self.replay_io(request, &result, |_| serde_json::Value::Null)?;
        result
    }

    fn dispatch_effect<T>(
        &mut self,
        capability: Capability,
        allows: impl Fn(&EffectGrants) -> bool,
        invoke: impl FnOnce(
            &mut dyn EffectProvider,
            Option<&mut Attempts<'_>>,
        ) -> Result<T, ProviderError>,
    ) -> Result<T, ProviderError> {
        let allowed = self.task_allows(capability) && self.allows(allows);
        if allowed {
            self.audit_release(capability)?;
        }
        let mut attempts = self
            .trace
            .as_deref_mut()
            .and_then(|trace| trace.call(capability, self.virtual_tick));
        let mut result = if allowed {
            invoke(self.provider, attempts.as_mut())
        } else {
            Err(IoError::Denied.into())
        };
        if self.flow.is_some_and(|policy| policy.protects(capability))
            && matches!(result, Err(ProviderError::Abort(_)))
        {
            result = Err(IoError::Unavailable.into());
        }
        if let Some(mut attempts) = attempts {
            if matches!(capability, Capability::ReadText | Capability::Stdin) && result.is_ok() {
                attempts.allocated_read_result();
            }
            attempts.finish(Outcome::provider(&result));
        }
        result
    }

    /// Check support and authority before requesting a reusable numerical key.
    pub fn system_seed(&mut self) -> Result<Result<Key, RandomError>, ExecutionFailure> {
        let request = self.replay_before(Capability::RandomSystem, ())?;
        let supported = self.preflight(Capability::RandomSystem);
        let allowed = self.task_allows(Capability::RandomSystem)
            && self.allows(|grants| grants.random_system);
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
        if let Some(request) = request {
            use serde_json::json;
            let outcome = match &result {
                Ok(Ok(seed)) => json!({"ok": seed}),
                Ok(Err(error)) => json!({"error": error}),
                Err(error) => json!({"abort": error}),
            };
            self.provider.replay_after(request, outcome)?;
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
        if !self.task_allows(Capability::CryptoEntropy)
            || !self.allows(|grants| grants.crypto_entropy)
        {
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
        self.dispatch_effect(capability, allows, |provider, attempts| match attempts {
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
        self.dispatch_effect(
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

/// The launcher can independently bind standard streams, process inputs,
/// system time, numerical seeds and secure entropy.
pub struct StreamProvider<W> {
    stdin: Option<Box<dyn Read + Send>>,
    stdout: Option<W>,
    stderr: Option<Box<dyn Write>>,
    directory: Option<super::DirectoryProvider>,
    /// Whether the directory also takes writes, renames and replacements.
    writable: bool,
    args: Option<Vec<OsString>>,
    environment: bool,
    clock: SystemClock,
    /// Whether the program may use the clock. Tasks that wait for sockets
    /// always do.
    clock_bound: bool,
    seeds: Option<OsSeedProvider>,
    entropy: Option<OsEntropyProvider>,
    signals: bool,
}

impl<W: Write> StreamProvider<W> {
    pub fn new(stdout: Option<W>) -> Self {
        Self {
            stdin: None,
            stdout,
            stderr: None,
            directory: None,
            writable: false,
            args: None,
            environment: false,
            clock: SystemClock::default(),
            clock_bound: false,
            seeds: None,
            entropy: None,
            signals: false,
        }
    }

    pub fn with_stdin(mut self, stdin: impl Read + Send + 'static) -> Self {
        self.stdin = Some(Box::new(stdin));
        self
    }

    /// Bind the standard input of this process. Nothing else may read it.
    pub fn with_os_stdin(self) -> Self {
        self.with_stdin(stop::Stdin)
    }

    /// From now on, let Ctrl-C, SIGTERM and SIGHUP end the serve loops of the
    /// program, or cancel it while a bracket is open. Pass its failure to
    /// [`finish_stopped`].
    pub fn with_signals(mut self) -> std::io::Result<Self> {
        stop::install()?;
        self.signals = true;
        Ok(self)
    }

    pub fn with_stderr(mut self, stderr: impl Write + 'static) -> Self {
        self.stderr = Some(Box::new(stderr));
        self
    }

    /// Bind read operations to an authorized directory. This does not enable
    /// file writes or renames.
    pub fn with_read_directory(mut self, directory: super::DirectoryProvider) -> Self {
        self.directory = Some(directory);
        self.writable = false;
        self
    }

    /// Bind reads, writes, renames and atomic replacement to an authorized
    /// directory. Each name still needs its own read or write grant.
    pub fn with_directory(mut self, directory: super::DirectoryProvider) -> Self {
        self.directory = Some(directory);
        self.writable = true;
        self
    }

    fn writable_directory(
        &mut self,
        capability: Capability,
    ) -> Result<&mut super::DirectoryProvider, ProviderError> {
        self.directory
            .as_mut()
            .filter(|_| self.writable)
            .ok_or_else(|| missing(capability).into())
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

    fn require_clock(&self, capability: Capability) -> Result<(), ProviderError> {
        if self.clock_bound {
            Ok(())
        } else {
            Err(missing(capability).into())
        }
    }

    pub fn with_system_clock(mut self) -> Self {
        self.clock_bound = true;
        self
    }
}

impl<W: Write> EffectProvider for StreamProvider<W> {
    fn supports(&self, capability: Capability) -> bool {
        match capability {
            Capability::Stdin => self.stdin.is_some(),
            Capability::Stdout => self.stdout.is_some(),
            Capability::Stderr => self.stderr.is_some(),
            Capability::Arguments => self.args.is_some(),
            Capability::Environment => self.environment,
            Capability::RandomSystem => self.seeds.is_some(),
            Capability::CryptoEntropy => self.entropy.is_some(),
            Capability::MonotonicClock | Capability::WallClock | Capability::Timer => {
                self.clock_bound
            }
            Capability::ReadText | Capability::ReadFile => self.directory.is_some(),
            Capability::WriteText | Capability::Rename | Capability::ReplaceFileAtomic => {
                self.directory.is_some() && self.writable
            }
            Capability::NetResolve
            | Capability::NetConnect
            | Capability::NetListen
            | Capability::NetStream
            | Capability::TenantRestore => false,
        }
    }

    fn read_stdin(&mut self, request: ReadRequest) -> Result<ReadOutput, ProviderError> {
        let stdin = self
            .stdin
            .as_mut()
            .ok_or_else(|| missing(Capability::Stdin))?;
        bounded_read::read(stdin, request, |error| match error.kind() {
            std::io::ErrorKind::PermissionDenied => IoError::Denied,
            _ => IoError::Unavailable,
        })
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

    fn read_text(&mut self, path: &str) -> Result<String, ProviderError> {
        self.read_native_text(OsStr::new(path))
    }

    fn read_native_text(&mut self, path: &OsStr) -> Result<String, ProviderError> {
        self.directory
            .as_mut()
            .ok_or_else(|| missing(Capability::ReadText))?
            .read_native_text(path)
    }

    fn supports_bounded_read(&self) -> bool {
        self.directory
            .as_ref()
            .is_some_and(EffectProvider::supports_bounded_read)
    }

    fn read_bounded(
        &mut self,
        path: &OsStr,
        request: ReadRequest,
    ) -> Result<ReadOutput, ProviderError> {
        self.directory
            .as_mut()
            .ok_or_else(|| missing(Capability::ReadText))?
            .read_bounded(path, request)
    }

    fn open_read(&mut self, path: &OsStr) -> Result<Box<dyn ScopedFile>, ProviderError> {
        self.directory
            .as_mut()
            .ok_or_else(|| missing(Capability::ReadFile))?
            .open_read(path)
    }

    fn write_text(&mut self, path: &str, text: &str) -> Result<(), ProviderError> {
        self.write_native_text(OsStr::new(path), text)
    }

    fn write_native_text(&mut self, path: &OsStr, text: &str) -> Result<(), ProviderError> {
        self.writable_directory(Capability::WriteText)?
            .write_native_text(path, text)
    }

    fn rename(&mut self, source: &str, destination: &str) -> Result<(), ProviderError> {
        self.rename_native(OsStr::new(source), OsStr::new(destination))
    }

    fn rename_native(&mut self, source: &OsStr, destination: &OsStr) -> Result<(), ProviderError> {
        self.writable_directory(Capability::Rename)?
            .rename_native(source, destination)
    }

    fn replace_file_atomic(&mut self, path: &str, bytes: &[u8]) -> Result<(), ProviderError> {
        self.replace_native_file_atomic(OsStr::new(path), bytes)
    }

    fn replace_native_file_atomic(
        &mut self,
        path: &OsStr,
        bytes: &[u8],
    ) -> Result<(), ProviderError> {
        self.writable_directory(Capability::ReplaceFileAtomic)?
            .replace_on_demand(path, bytes)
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
        self.require_clock(Capability::MonotonicClock)?;
        self.task_clock()
    }

    fn wall_now(&mut self) -> Result<Timestamp, ProviderError> {
        self.require_clock(Capability::WallClock)?;
        Ok(SystemClock::wall_now()?)
    }

    fn sleep(&mut self, duration: Duration) -> Result<(), ProviderError> {
        self.require_clock(Capability::Timer)?;
        stop::sleep(duration.for_sleep()?);
        Ok(())
    }

    fn sleep_until(&mut self, deadline: &Instant) -> Result<(), ProviderError> {
        self.require_clock(Capability::Timer)?;
        Ok(self.clock.sleep_until(deadline)?)
    }

    fn task_clock(&mut self) -> Result<Instant, ProviderError> {
        Ok(self.clock.monotonic_now()?)
    }

    fn waits_for_sockets(&self) -> bool {
        true
    }

    fn interrupt_waits(&mut self, by: Interrupt) -> Stop {
        if self.signals {
            stop::interrupt_waits(by)
        } else {
            Stop::Running
        }
    }
}

pub(crate) const STOPPED: &str = "task.cancelled";

/// If a signal cancelled the program, end this process with that signal.
pub fn finish_stopped(failure: &ExecutionFailure) {
    if failure.operation.as_deref() == Some(STOPPED) {
        stop::finish();
    }
}

#[path = "../../runtime/native_cpu/stdio_v1.rs"]
pub(crate) mod stdio;

impl From<stdio::WriteError> for IoError {
    fn from(error: stdio::WriteError) -> Self {
        match error {
            stdio::WriteError::BrokenPipe => Self::BrokenPipe,
            stdio::WriteError::Unavailable => Self::Unavailable,
        }
    }
}

fn write_line(writer: &mut impl Write, text: &str) -> Result<(), ProviderError> {
    stdio::write_line(writer, text).map_err(|error| IoError::from(error).into())
}

/// Deterministic in-memory files, process inputs and streams. It never
/// interprets a file key as an operating-system path.
#[derive(Default)]
pub struct VirtualProvider {
    files: BTreeMap<OsString, Vec<u8>>,
    stdin: Option<Cursor<Vec<u8>>>,
    stdout: String,
    stderr: String,
    args: Vec<OsString>,
    env: BTreeMap<String, OsString>,
    seeds: Option<VirtualSeedProvider>,
    clock: Option<VirtualClock>,
}

impl VirtualProvider {
    pub fn with_file(self, path: impl Into<String>, text: impl Into<String>) -> Self {
        self.with_native_file(path.into(), text)
    }

    pub fn with_file_bytes(self, path: impl Into<String>, bytes: impl Into<Vec<u8>>) -> Self {
        self.with_native_file_bytes(path.into(), bytes)
    }

    pub fn with_native_file(self, path: impl Into<OsString>, text: impl Into<String>) -> Self {
        self.with_native_file_bytes(path, text.into().into_bytes())
    }

    pub fn with_native_file_bytes(
        mut self,
        path: impl Into<OsString>,
        bytes: impl Into<Vec<u8>>,
    ) -> Self {
        self.files.insert(path.into(), bytes.into());
        self
    }

    pub fn with_stdin(mut self, bytes: impl Into<Vec<u8>>) -> Self {
        self.stdin = Some(Cursor::new(bytes.into()));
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

    pub fn file_bytes(&self, path: &str) -> Option<&[u8]> {
        self.native_file_bytes(OsStr::new(path))
    }

    pub fn native_file(&self, path: &OsStr) -> Option<&str> {
        std::str::from_utf8(self.native_file_bytes(path)?).ok()
    }

    pub fn native_file_bytes(&self, path: &OsStr) -> Option<&[u8]> {
        self.files.get(path).map(Vec::as_slice)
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
            Capability::Stdin => self.stdin.is_some(),
            Capability::RandomSystem => self.seeds.is_some(),
            Capability::CryptoEntropy => false,
            Capability::NetResolve
            | Capability::NetConnect
            | Capability::NetListen
            | Capability::NetStream
            | Capability::TenantRestore => false,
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
            Capability::ReplaceFileAtomic => false,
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
        let ReadOutput::Text(text) =
            self.read_bounded(path, ReadRequest::Text(DEFAULT_READ_LIMIT))?
        else {
            unreachable!("text read")
        };
        Ok(text)
    }

    fn supports_bounded_read(&self) -> bool {
        true
    }

    fn read_bounded(
        &mut self,
        path: &OsStr,
        request: ReadRequest,
    ) -> Result<ReadOutput, ProviderError> {
        let mut source = self.native_file_bytes(path).ok_or(IoError::NotFound)?;
        bounded_read::read(&mut source, request, |_| IoError::Unavailable)
    }

    fn read_stdin(&mut self, request: ReadRequest) -> Result<ReadOutput, ProviderError> {
        let stdin = self
            .stdin
            .as_mut()
            .ok_or_else(|| missing(Capability::Stdin))?;
        bounded_read::read(stdin, request, |_| IoError::Unavailable)
    }

    fn open_read(&mut self, path: &OsStr) -> Result<Box<dyn ScopedFile>, ProviderError> {
        let text = self.files.get(path).ok_or(IoError::NotFound)?;
        Ok(Box::new(std::io::Cursor::new(text.clone())))
    }

    fn write_text(&mut self, path: &str, text: &str) -> Result<(), ProviderError> {
        self.write_native_text(OsStr::new(path), text)
    }

    fn write_native_text(&mut self, path: &OsStr, text: &str) -> Result<(), ProviderError> {
        self.files.insert(path.into(), text.as_bytes().to_owned());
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

impl ScopedFile for std::io::Cursor<Vec<u8>> {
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

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum HostOp {
    ReadText,
    WithFile,
    ReadUpTo,
    StreamFile,
    WriteText,
    Rename,
    Print,
    PrintOrFail,
    TryReadText,
    ReadBytes,
    TryReadBytes,
    ReadStdinText,
    ReadStdinBytes,
    TryWriteText,
    TryRename,
    ReplaceFileAtomic,
    TryPrint,
    PrintError,
    SystemSeed,
    Crypto(CryptoOp),
    Time(TimeOp),
    Task(TaskOp),
    Channel(ChannelOp),
    Process(ProcessOp),
    Network(NetworkOp),
    Origin(crate::composite::scalars::origins::Intrinsic),
}

impl HostOp {
    /// Whether it is a wait that a request to stop the program can end.
    pub(crate) fn interruptible(self) -> bool {
        match self {
            Self::Time(op) => matches!(op, TimeOp::Sleep | TimeOp::SleepUntil),
            Self::Network(op) => op.receives(),
            Self::ReadStdinText | Self::ReadStdinBytes => true,
            _ => false,
        }
    }

    pub(crate) fn catalogue_name(self) -> &'static str {
        match self {
            Self::Network(op) => op.catalogue_name(),
            Self::Origin(op) => op.catalogue_name(),
            _ => self.name(),
        }
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::WithFile => "withFile",
            Self::ReadUpTo => "readUpTo",
            Self::ReadText | Self::ReadStdinText => "readText",
            Self::ReadBytes | Self::ReadStdinBytes => "readBytes",
            Self::TryReadBytes => "tryReadBytes",
            Self::StreamFile => "streamFile",
            Self::WriteText => "writeText",
            Self::Rename => "rename",
            Self::Print => "print",
            Self::PrintOrFail => "printOrFail",
            Self::TryReadText => "tryReadText",
            Self::TryWriteText => "tryWriteText",
            Self::TryRename => "tryRename",
            Self::ReplaceFileAtomic => "replaceFileAtomic",
            Self::TryPrint => "tryPrint",
            Self::PrintError => "printError",
            Self::SystemSeed => "systemSeed",
            Self::Crypto(op) => op.name(),
            Self::Time(op) => op.name(),
            Self::Task(op) => op.name(),
            Self::Channel(op) => op.name(),
            Self::Process(op) => op.name(),
            Self::Network(op) => op.name(),
            Self::Origin(op) => op.name(),
        }
    }

    pub(crate) fn capability(self) -> Option<Capability> {
        Some(match self {
            Self::WithFile | Self::ReadUpTo => Capability::ReadFile,
            Self::ReadText | Self::TryReadText | Self::ReadBytes | Self::TryReadBytes => {
                Capability::ReadText
            }
            Self::ReadStdinText | Self::ReadStdinBytes => Capability::Stdin,
            Self::StreamFile => return None,
            Self::WriteText | Self::TryWriteText => Capability::WriteText,
            Self::Rename | Self::TryRename => Capability::Rename,
            Self::ReplaceFileAtomic => Capability::ReplaceFileAtomic,
            Self::Print | Self::TryPrint | Self::PrintOrFail => Capability::Stdout,
            Self::PrintError => Capability::Stderr,
            Self::SystemSeed => Capability::RandomSystem,
            Self::Crypto(op) => return op.capability(),
            Self::Time(op) => return op.capability(),
            Self::Task(op) => return op.capability(),
            Self::Channel(op) => return op.capability(),
            Self::Process(op) => return op.capability(),
            Self::Network(op) => return op.capability(),
            Self::Origin(op) => return op.capability(),
        })
    }

    pub(crate) fn returns_result(self) -> bool {
        matches!(
            self,
            Self::TryReadText
                | Self::TryReadBytes
                | Self::ReadStdinText
                | Self::ReadStdinBytes
                | Self::TryWriteText
                | Self::TryRename
                | Self::ReplaceFileAtomic
                | Self::TryPrint
                | Self::Print
                | Self::PrintError
                | Self::SystemSeed
        ) || matches!(self, Self::Process(op) if op.returns_result())
            || matches!(self, Self::Network(_))
            || matches!(self, Self::Origin(op) if op.capability().is_some())
    }

    pub(crate) fn capabilities(self) -> impl Iterator<Item = Capability> {
        match self {
            Self::Network(NetworkOp::HttpGet) => [self.capability(), Some(Capability::NetResolve)],
            Self::Channel(op) if op.timed() => {
                [Some(Capability::MonotonicClock), self.capability()]
            }
            Self::Task(op) if op.timed() => [Some(Capability::MonotonicClock), self.capability()],
            _ => [self.capability(), None],
        }
        .into_iter()
        .flatten()
    }

    pub(crate) fn effects(self) -> impl Iterator<Item = &'static str> {
        let schedule = matches!(self, Self::Task(_) | Self::Channel(_));
        schedule.then_some("task.schedule").into_iter().chain(
            self.capabilities()
                .filter(move |_| !schedule)
                .map(|capability| match capability {
                    Capability::ReadFile => Capability::ReadText.name(),
                    Capability::Rename | Capability::ReplaceFileAtomic => {
                        Capability::WriteText.name()
                    }
                    capability => capability.name(),
                }),
        )
    }

    pub(crate) fn arity(self) -> usize {
        match self {
            Self::SystemSeed => 0,
            Self::WithFile => 3,
            Self::ReadUpTo
            | Self::StreamFile
            | Self::ReadBytes
            | Self::TryReadBytes
            | Self::WriteText
            | Self::TryWriteText
            | Self::Rename
            | Self::TryRename
            | Self::ReplaceFileAtomic => 2,
            Self::ReadText
            | Self::TryReadText
            | Self::ReadStdinText
            | Self::ReadStdinBytes
            | Self::Print
            | Self::TryPrint
            | Self::PrintOrFail
            | Self::PrintError => 1,
            Self::Crypto(op) => op.arity(),
            Self::Time(op) => op.arity(),
            Self::Task(op) => op.arity(),
            Self::Channel(op) => op.arity(),
            Self::Process(op) => op.arity(),
            Self::Network(op) => op.arity(),
            Self::Origin(op) => op.arity(),
        }
    }

    pub(crate) fn has_optional_read_limit(self) -> bool {
        matches!(self, Self::ReadText | Self::TryReadText)
    }

    pub(crate) fn read_is_text(self) -> Option<bool> {
        match self {
            Self::ReadText | Self::TryReadText | Self::ReadStdinText => Some(true),
            Self::ReadBytes | Self::TryReadBytes | Self::ReadStdinBytes => Some(false),
            _ => None,
        }
    }
}

macro_rules! host_ops {
    ($ops:ident { $($variant:ident, $name:literal, $arity:literal, $cap:expr;)* }) => {
        #[derive(Clone, Copy, Debug, PartialEq)]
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

            pub(crate) fn capability(self) -> Option<Capability> {
                match self { $(Self::$variant => $cap,)* }
            }
        }
    };
}

host_ops! { TaskOp {
    Scope, "scope", 1, None;
    Spawn, "spawn", 2, None;
    Join, "join", 1, None;
    Cancel, "cancel", 1, None;
    Yield, "yield", 0, None;
    Both, "both", 3, None;
    BothUntil, "bothUntil", 4, Some(Capability::Timer);
    MapConcurrent, "mapConcurrent", 4, None;
    MapConcurrentUntil, "mapConcurrentUntil", 5, Some(Capability::Timer);
    Bracket, "runBracket", 2, None;
    Serve, "runServe", 2, None;
    RequestStop, "requestStop", 0, None;
} }

impl TaskOp {
    pub(crate) fn group(self) -> bool {
        matches!(
            self,
            Self::Both | Self::BothUntil | Self::MapConcurrent | Self::MapConcurrentUntil
        )
    }

    /// Whether it runs two callbacks in turn; see `TaskPair`.
    pub(crate) fn pairs(self) -> bool {
        matches!(self, Self::Bracket | Self::Serve)
    }

    pub(crate) fn serves(self) -> bool {
        matches!(self, Self::Serve)
    }

    /// The library function around an operation that `pairs`.
    pub(crate) fn pair_name(self) -> &'static str {
        if self.serves() { "serve" } else { "bracket" }
    }

    pub(crate) fn maps(self) -> bool {
        matches!(self, Self::MapConcurrent | Self::MapConcurrentUntil)
    }

    pub(crate) fn timed(self) -> bool {
        matches!(self, Self::BothUntil | Self::MapConcurrentUntil)
    }

    pub(crate) fn callbacks(self) -> &'static [usize] {
        match self {
            Self::Scope | Self::Spawn => &[0],
            Self::Both | Self::BothUntil | Self::Bracket | Self::Serve => &[0, 1],
            Self::MapConcurrent | Self::MapConcurrentUntil => &[1],
            _ => &[],
        }
    }
}

host_ops! { ChannelOp {
    Channel, "channel", 2, None;
    Send, "send", 2, None;
    Receive, "receive", 1, None;
    CloseSend, "closeSend", 1, None;
    CloseReceive, "closeReceive", 1, None;
    FileChannel, "fileChannel", 1, None;
    OpenFile, "openFile", 1, Some(Capability::ReadFile);
    ReadFile, "readFile", 2, Some(Capability::ReadFile);
    JoinUntil, "joinUntil", 2, Some(Capability::Timer);
    ReceiveUntil, "receiveUntil", 2, Some(Capability::Timer);
    DrainUntil, "drainUntil", 2, Some(Capability::Timer);
} }

impl ChannelOp {
    pub(crate) fn timed(self) -> bool {
        matches!(
            self,
            Self::JoinUntil | Self::ReceiveUntil | Self::DrainUntil
        )
    }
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

host_ops! { NetworkOp {
    Resolve, "resolve", 2, Some(Capability::NetResolve);
    Connect, "connect", 1, Some(Capability::NetConnect);
    Listen, "listen", 1, Some(Capability::NetListen);
    Accept, "accept", 1, Some(Capability::NetListen);
    Read, "read", 2, Some(Capability::NetStream);
    Write, "write", 2, Some(Capability::NetStream);
    Close, "close", 1, Some(Capability::NetStream);
    HttpGet, "get", 2, Some(Capability::NetConnect);
    Receive, "receive", 2, Some(Capability::NetStream);
    Respond, "respond", 3, Some(Capability::NetStream);
} }

impl NetworkOp {
    /// Whether it waits to receive something. A signal can end such a wait,
    /// but never a write, which would be half done.
    pub(crate) fn receives(self) -> bool {
        matches!(
            self,
            Self::Accept | Self::Read | Self::HttpGet | Self::Receive
        )
    }

    fn catalogue_name(self) -> &'static str {
        match self {
            Self::Resolve => "std.net.resolve",
            Self::Connect => "std.net.connect",
            Self::Listen => "std.net.listen",
            Self::Accept => "std.net.accept",
            Self::Read => "std.net.read",
            Self::Write => "std.net.write",
            Self::Close => "std.net.close",
            Self::HttpGet => "std.http.get",
            Self::Receive => "std.http.receive",
            Self::Respond => "std.http.respond",
        }
    }
}
