//! Per-run state for the typed scalar interpreter and virtual-time harness.
//! Identical configuration, inputs and harness calls give identical modeled
//! state and choices. No application effect is forwarded to the host.

pub mod files_v2;
pub mod native;
pub mod network;

use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::{OsStr, OsString},
    num::{NonZeroU32, NonZeroUsize},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

mod files;
pub mod minimize;

pub use files::WriteHandle;
use files::{FileSystem, io_error};
use files_v2::{AtomicRename, Crash, CrashInjection, CrashPoint, FilesV2, ReplaceError, WriteStep};

use crate::{
    ExecutionFailure, FailureClass,
    abi::providers::WallImport,
    modules::{
        Capability, ClockDomain, DEFAULT_READ_LIMIT, Duration, EffectBindings, EffectGrants,
        EffectProvider, Instant, IoError, Linked, OrderedPlan, ProviderContract, ProviderError,
        ProviderRecovery, ProviderRequirements, ProviderSignature, ReadOutput, ReadRequest,
        ScopedFile, Timestamp, bounded_read,
    },
    observe::effects::{Attempts, Clock, EffectTrace, Kind},
    random::{Distribution, Key, RandomError, SimulationStreams, VirtualSeedProvider},
    replay::{Channel, Observation, Request},
};

pub mod scheduler;
use scheduler::{Choice, ChoiceLog, SpawnPath};

pub(crate) struct ApplicationResult {
    pub(crate) output: String,
    pub(crate) result: Option<Result<(), ReturnedError>>,
}

pub(crate) struct ReturnedError {
    pub(crate) display: String,
    pub(crate) io: Option<IoError>,
}
/// Compile using only the supported interpreter; never select a native backend.
pub fn compile(linked: &Linked) -> Result<OrderedPlan<'_>, ExecutionFailure> {
    linked.simulation_plan()
}

/// Versioned models for the application's virtual effects.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub enum ProviderVersion {
    #[serde(rename = "text-files/1")]
    TextFilesV1,
    #[serde(rename = "stdout/1")]
    StdoutV1,
    #[serde(rename = "random-system/1")]
    RandomSystemV1,
    #[serde(rename = "virtual-wall/1")]
    VirtualWallV1,
    #[serde(rename = "arguments/1")]
    ArgumentsV1,
    #[serde(rename = "environment/1")]
    EnvironmentV1,
    #[serde(rename = "stderr/1")]
    StderrV1,
    /// Independent read cursors over the byte snapshot at open.
    #[serde(rename = "read-files/1")]
    ReadFilesV1,
    #[serde(rename = "virtual-monotonic/1")]
    VirtualMonotonicV1,
    #[serde(rename = "files/1")]
    FilesV1,
    #[serde(rename = "process/1")]
    ProcessV1,
    #[serde(rename = "files/2")]
    FilesV2,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Budgets {
    /// One unit per evaluated scalar instruction, including pure instructions.
    pub fuel: usize,
    /// One unit per dispatched effect, timer insertion, timer delivery,
    /// wall correction, requested choice, network copy queued or admitted,
    /// network link/loss request or process lifecycle boundary.
    pub events: usize,
    /// Furthest permitted monotonic tick in nanoseconds, inclusive.
    pub horizon: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Limit {
    Fuel { permitted: usize },
    Events { permitted: usize },
    Horizon { next: u64, permitted: u64 },
}

#[derive(Debug, PartialEq, Eq)]
pub enum Stop {
    Inconclusive(Limit),
    Failed(ExecutionFailure),
    /// An injected crash stopped the entry; the world is ready to recover.
    Crashed(CrashInjection),
}

pub type Outcome<T> = Result<T, Stop>;

impl From<ExecutionFailure> for Stop {
    fn from(failure: ExecutionFailure) -> Self {
        Self::Failed(failure)
    }
}

#[derive(Clone)]
pub struct Config {
    pub providers: BTreeSet<ProviderVersion>,
    /// Reviewed import declaration; a simulation never loads its library.
    pub wall_import: Option<WallImport>,
    pub seed: u64,
    /// Initial wall time in signed nanoseconds from the harness's epoch.
    pub epoch: i64,
    pub args: Vec<String>,
    pub environment: BTreeMap<String, String>,
    pub files: BTreeMap<String, String>,
    /// Initial arbitrary bytes; take precedence over text for duplicate keys.
    pub file_bytes: BTreeMap<String, Vec<u8>>,
    /// `files/2` does not advertise atomic rename by default.
    pub atomic_rename: AtomicRename,
    /// Process input belongs to the harness; restart never rewinds it.
    pub stdin: Vec<u8>,
    pub budgets: Budgets,
}

impl Config {
    /// Start with no modeled application capabilities or external inputs.
    pub fn new(seed: u64, budgets: Budgets) -> Self {
        Self {
            providers: BTreeSet::new(),
            wall_import: None,
            seed,
            epoch: 0,
            args: Vec::new(),
            environment: BTreeMap::new(),
            files: BTreeMap::new(),
            file_bytes: BTreeMap::new(),
            atomic_rename: AtomicRename::Unsupported,
            stdin: Vec::new(),
            budgets,
        }
    }
}

/// The ordering is part of the timer model: tick, source, then local ordinal.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub struct Timer {
    pub tick: u64,
    pub source: u64,
    pub ordinal: u64,
    #[serde(default)]
    pub task: TaskId,
}

pub enum SleepRequest {
    For(Duration),
    Until(Instant),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChoiceStream {
    Scheduler,
    Faults,
    Application,
}

/// Run-local identity used by fault selectors and timers. The scheduler
/// compares spawn paths; the synchronous world distinguishes process epochs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct TaskId(pub u64);

impl TaskId {
    pub const ROOT: Self = Self(0);
}

/// A dispatched operation together with its exact modeled resource keys.
/// Payloads such as contents, printed text and seed values are not recorded.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(tag = "kind", content = "resource", rename_all = "snake_case")]
pub enum Operation {
    ReadText(String),
    // `crate::os` is for the browser build of the website, here and below.
    ReadNative(#[serde(serialize_with = "crate::os::json")] OsString),
    OpenFile(String),
    ReadFile,
    WriteText(String),
    Rename { source: String, destination: String },
    OpenTruncate(String),
    WriteHandle(String),
    BufferWrite(String),
    FlushHandle(String),
    SyncFile(String),
    SyncDirectory,
    CloseHandle(String),
    ReplaceFileAtomic(#[serde(serialize_with = "crate::os::json")] OsString),
    Stdout,
    Stderr,
    Stdin,
    Arguments,
    Environment(String),
    SystemSeed,
    MonotonicNow,
    WallNow,
    Acknowledge,
    Restart,
    PowerLoss,
    Check,
}

/// Override one admitted I/O request with an expected operation error.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct FaultRule {
    pub task: TaskId,
    pub operation: Operation,
    /// One-based among requests for this operation and task since arming.
    pub occurrence: NonZeroUsize,
    #[serde(serialize_with = "serialize_io_error")]
    pub error: IoError,
}

/// One admitted replacement may use short writes, fail directory sync, or
/// crash at a named checkpoint. Selectors count from one after arming.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ReplacementFault {
    pub task: TaskId,
    #[serde(serialize_with = "crate::os::json")]
    pub destination: OsString,
    pub occurrence: NonZeroUsize,
    pub writes: Vec<WriteStep>,
    pub crash: Option<CrashInjection>,
    pub fail_directory_sync: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", content = "error", rename_all = "snake_case")]
pub enum OperationOutcome {
    Ok,
    IoError(#[serde(serialize_with = "serialize_io_error")] IoError),
    RandomError(RandomError),
    Aborted(FailureClass),
    Crashed(CrashInjection),
}

fn serialize_io_error<S: serde::Serializer>(
    error: &IoError,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(error.code())
}

/// A completed operation boundary, retained even if an invariant then fails.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Transition {
    /// One-based event number. Non-effect events can leave gaps in the log.
    pub event: usize,
    pub tick: u64,
    pub task: TaskId,
    pub operation: Operation,
    pub outcome: OperationOutcome,
    /// Present only if a scripted fault fired at this occurrence.
    pub fault: Option<NonZeroUsize>,
}

/// A result delivered to the harness, which survives process restart.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Acknowledgment {
    pub label: String,
    pub task: TaskId,
    pub result: Result<(), IoError>,
}

#[derive(Default)]
struct FaultSchedule {
    seen: usize,
    rules: BTreeMap<NonZeroUsize, IoError>,
}

fn supports_fault(operation: &Operation, error: IoError) -> bool {
    matches!(
        (operation, error),
        (
            Operation::ReadText(_)
                | Operation::ReadNative(_)
                | Operation::OpenFile(_)
                | Operation::Rename { .. },
            IoError::NotFound
        ) | (Operation::Stdout | Operation::Stderr, IoError::BrokenPipe)
            | (
                Operation::OpenTruncate(_)
                    | Operation::WriteHandle(_)
                    | Operation::BufferWrite(_)
                    | Operation::WriteText(_),
                IoError::DiskFull,
            )
            | (
                Operation::ReadText(_)
                    | Operation::ReadNative(_)
                    | Operation::OpenFile(_)
                    | Operation::WriteText(_)
                    | Operation::Rename { .. }
                    | Operation::OpenTruncate(_)
                    | Operation::WriteHandle(_)
                    | Operation::BufferWrite(_)
                    | Operation::Stdin
                    | Operation::Stdout
                    | Operation::Stderr,
                IoError::Unavailable,
            )
    )
}

type InvariantCheck = Box<dyn Fn(&World, &Transition) -> Result<(), String> + Send + Sync>;

struct Invariant {
    name: String,
    check: InvariantCheck,
}

struct Violation {
    name: String,
    event: usize,
    detail: String,
}

impl Violation {
    fn failure(&self) -> ExecutionFailure {
        ExecutionFailure::new(
            FailureClass::Postcondition,
            "simulation.invariant",
            format!("{} at event {}: {}", self.name, self.event, self.detail),
        )
    }
}

/// Owns all state for one simulated run. The harness controls when timers
/// may advance; the interpreter currently executes a synchronous entry.
pub struct World {
    providers: BTreeSet<ProviderVersion>,
    wall_import: Option<WallImport>,
    files: FileSystem,
    stdout: String,
    stderr: String,
    stdin: std::io::Cursor<Vec<u8>>,
    seed_provider: VirtualSeedProvider,
    process_owner: Arc<()>,
    task: TaskId,
    acknowledgments: Vec<Acknowledgment>,
    args: Vec<String>,
    environment: BTreeMap<String, String>,
    tick: u64,
    wall_at_zero: i128,
    timers: BTreeMap<Timer, Option<u64>>,
    timer_ordinals: BTreeMap<u64, u64>,
    streams: SimulationStreams,
    budgets: Budgets,
    fuel: usize,
    events: usize,
    limit: Option<Limit>,
    faults: BTreeMap<(TaskId, Operation), FaultSchedule>,
    replacement_faults: BTreeMap<(TaskId, OsString), ReplacementSchedule>,
    interrupted: Option<CrashInjection>,
    transitions: Vec<Transition>,
    invariants: Vec<Invariant>,
    violation: Option<Violation>,
    trace: Option<EffectTrace>,
    task_choices: ChoiceLog,
    /// In the order in which they take place.
    interruptions: Vec<Interruption>,
    /// How many of them have taken place.
    interrupted_times: usize,
    /// The number of the first event in each charge, and the tick before it.
    charges: Vec<(usize, u64)>,
    /// Ticks that tasks waited for, in a deadline or a timer, and the first
    /// and last event at which passing that tick could matter.
    awaited: BTreeMap<u64, (usize, usize)>,
    cancelled: Vec<CancelledTask>,
    /// Whether the application is running, not the harness.
    in_entry: bool,
    /// Events that are effects of the application that can fail.
    fallible: Vec<usize>,
    task_ids: BTreeMap<SpawnPath, TaskId>,
    released_files: Arc<AtomicUsize>,
    monotonic_domain: ClockDomain,
    next_child_id: u64,
}

/// One disturbance of a run. Events count from one, as in `Transition`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Interruption {
    /// The host is slow: the clock moves to `until` just before `event`.
    Delay { event: usize, until: u64 },
    /// The effect that is `event` fails.
    Fail { event: usize },
}

impl Interruption {
    pub fn event(self) -> usize {
        match self {
            Self::Delay { event, .. } | Self::Fail { event } => event,
        }
    }
}

/// A task that ended without a result because it was cancelled.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CancelledTask {
    pub task: SpawnPath,
    /// The operation where it waited. `None` if it had not started.
    pub site: Option<crate::SourceSpan>,
}

/// The error that an interruption gives an effect, if it can fail.
fn interrupted_error(operation: &Operation) -> Option<IoError> {
    let fails = supports_fault(operation, IoError::Unavailable)
        || matches!(
            operation,
            Operation::ReadFile | Operation::ReplaceFileAtomic(_)
        );
    fails.then_some(IoError::Unavailable)
}

#[derive(Default)]
struct ReplacementSchedule {
    seen: usize,
    rules: BTreeMap<NonZeroUsize, ReplacementFault>,
}

impl World {
    pub fn new(config: Config) -> Self {
        Self::build(config, None)
    }

    /// Replay the task dispatch decisions of one language entry run.
    pub fn new_replay(config: Config, choices: Vec<Choice>) -> Self {
        Self {
            task_choices: ChoiceLog::replay(choices),
            ..Self::new(config)
        }
    }

    /// Follow recorded dispatch decisions, then always run the first runnable
    /// path. To try another schedule, cut a recording after some choice and
    /// change `chosen` in it. `task_choices` returns the whole run, which
    /// `new_replay` accepts.
    pub fn new_prefix(config: Config, choices: Vec<Choice>) -> Self {
        Self {
            task_choices: ChoiceLog::prefix(choices),
            ..Self::new(config)
        }
    }

    /// Disturb this run at a later event than any disturbance before. Until
    /// then it is the same as without.
    pub fn interrupt(&mut self, interruption: Interruption) {
        self.interruptions.push(interruption);
    }

    /// Whether the run has not reached all its interruptions.
    fn interruption_pending(&self) -> bool {
        self.interrupted_times < self.interruptions.len()
    }

    fn next_interruption(&self) -> Option<Interruption> {
        self.interruptions.get(self.interrupted_times).copied()
    }

    /// Tasks that were cancelled, in order.
    pub fn cancelled_tasks(&self) -> &[CancelledTask] {
        &self.cancelled
    }

    /// Every interruption that can change what this finished run did: a
    /// delay past each deadline and timer at each event while a task could
    /// still wait for it, and a failure of each effect that can fail.
    pub fn possible_interruptions(&self) -> Vec<Interruption> {
        let mut found: Vec<_> = self
            .charges
            .iter()
            .flat_map(|&(event, tick)| {
                self.awaited
                    .iter()
                    .filter(move |&(&awaited, &(first, last))| {
                        tick <= awaited && (first..=last).contains(&event)
                    })
                    .map(move |(&awaited, _)| Interruption::Delay {
                        event,
                        until: awaited.saturating_add(1),
                    })
            })
            .chain(
                self.fallible
                    .iter()
                    .map(|&event| Interruption::Fail { event }),
            )
            .collect();
        found.sort_by_key(|interruption| interruption.event());
        found
    }

    /// Attach an independently authorized recorder for this world's lifetime.
    pub fn new_observed(config: Config, trace: EffectTrace) -> Self {
        Self::build(config, Some(trace))
    }

    pub fn effect_trace(&self) -> Option<&EffectTrace> {
        self.trace.as_ref()
    }

    pub fn acknowledge_effect_trace(&mut self, count: usize) {
        if let Some(trace) = &mut self.trace {
            trace.acknowledge(count);
        }
    }

    pub fn effect_trace_sink_failed(&mut self) {
        if let Some(trace) = &mut self.trace {
            trace.sink_failed();
        }
    }

    fn build(mut config: Config, trace: Option<EffectTrace>) -> Self {
        let streams = SimulationStreams::new(&Key::new(config.seed));
        let seed_provider = streams.seed_provider();
        let initial = config
            .files
            .into_iter()
            .map(|(path, text)| (path, text.into_bytes()))
            .chain(config.file_bytes);
        let files = FileSystem::new(
            config.providers.contains(&ProviderVersion::FilesV2),
            config.atomic_rename,
            initial,
        );
        if config
            .wall_import
            .as_ref()
            .is_some_and(WallImport::has_virtual_wall)
        {
            config.providers.insert(ProviderVersion::VirtualWallV1);
        } else {
            config.providers.remove(&ProviderVersion::VirtualWallV1);
        }
        Self {
            providers: config.providers,
            wall_import: config.wall_import,
            files,
            stdout: String::new(),
            stderr: String::new(),
            stdin: std::io::Cursor::new(config.stdin),
            seed_provider,
            process_owner: Arc::new(()),
            task: TaskId::ROOT,
            acknowledgments: Vec::new(),
            args: config.args,
            environment: config.environment,
            tick: 0,
            wall_at_zero: i128::from(config.epoch),
            timers: BTreeMap::new(),
            timer_ordinals: BTreeMap::new(),
            streams,
            budgets: config.budgets,
            fuel: 0,
            events: 0,
            limit: None,
            faults: BTreeMap::new(),
            replacement_faults: BTreeMap::new(),
            interrupted: None,
            transitions: Vec::new(),
            invariants: Vec::new(),
            violation: None,
            trace,
            task_choices: ChoiceLog::default(),
            interruptions: Vec::new(),
            interrupted_times: 0,
            charges: Vec::new(),
            awaited: BTreeMap::new(),
            cancelled: Vec::new(),
            in_entry: false,
            fallible: Vec::new(),
            task_ids: BTreeMap::from([(SpawnPath::default(), TaskId::ROOT)]),
            released_files: Arc::default(),
            monotonic_domain: ClockDomain::default(),
            next_child_id: u64::MAX,
        }
    }

    /// Replace the active script and start occurrence counts at zero. Call
    /// after setup; prior requests cannot satisfy the new script. A rejected
    /// script leaves the active script and its counters intact.
    pub fn arm_faults(&mut self, rules: impl IntoIterator<Item = FaultRule>) -> Outcome<()> {
        self.check_running()?;
        let invalid = |message| {
            ExecutionFailure::new(FailureClass::Precondition, "simulation.fault", message)
        };
        let mut faults = BTreeMap::<_, FaultSchedule>::new();
        for rule in rules {
            if !supports_fault(&rule.operation, rule.error) {
                return Err(invalid("unsupported fault for the modeled operation").into());
            }
            let schedule = faults.entry((rule.task, rule.operation)).or_default();
            if schedule.rules.insert(rule.occurrence, rule.error).is_some() {
                return Err(invalid("duplicate fault selector").into());
            }
        }
        self.faults = faults;
        Ok(())
    }

    /// Replace the replacement fault script and reset its occurrence counts.
    /// Denied operations and skipped calls never consume configured faults.
    pub fn arm_replacement_faults(
        &mut self,
        rules: impl IntoIterator<Item = ReplacementFault>,
    ) -> Outcome<()> {
        self.require_model(ProviderVersion::FilesV2, "simulation.replacementFault")?;
        let invalid = |message| {
            ExecutionFailure::new(
                FailureClass::Precondition,
                "simulation.replacementFault",
                message,
            )
        };
        if !self.files.atomic() {
            return Err(invalid("the filesystem does not support atomic replacement").into());
        }
        let mut faults = BTreeMap::<_, ReplacementSchedule>::new();
        for rule in rules {
            if !files_v2::replacement_name(&rule.destination) {
                return Err(invalid("invalid replacement destination").into());
            }
            if rule
                .crash
                .is_some_and(|crash| crash.point == CrashPoint::AfterWrite(0))
            {
                return Err(invalid("write attempt numbers start at one").into());
            }
            let schedule = faults
                .entry((rule.task, rule.destination.clone()))
                .or_default();
            if schedule.rules.insert(rule.occurrence, rule).is_some() {
                return Err(invalid("duplicate replacement selector").into());
            }
        }
        self.replacement_faults = faults;
        Ok(())
    }

    /// Check committed state after each dispatched effect, including modeled
    /// errors, in registration order. Checks should depend only on modeled
    /// data. The first violation halts the world without rolling back effects.
    pub fn register_invariant(
        &mut self,
        name: impl Into<String>,
        check: impl Fn(&World, &Transition) -> Result<(), String> + Send + Sync + 'static,
    ) {
        self.invariants.push(Invariant {
            name: name.into(),
            check: Box::new(check),
        });
    }

    /// Dispatched effects in commit order, including modeled errors.
    pub fn transitions(&self) -> &[Transition] {
        &self.transitions
    }

    /// Recorded scalar task dispatches, excluding synchronous scope owners.
    pub fn task_choices(&self) -> &[Choice] {
        self.task_choices.records()
    }

    /// Run-local effect identity assigned when a path is first dispatched.
    pub fn task_id(&self, path: &SpawnPath) -> Option<TaskId> {
        self.task_ids.get(path).copied()
    }

    /// Number of virtual file handles explicitly released by the interpreter.
    pub fn released_files(&self) -> usize {
        self.released_files.load(Ordering::Relaxed)
    }

    /// Open a writer under the intersection of the three file-write grants.
    /// Successful open creates or truncates the file; only `files/1`
    /// makes the change durable immediately.
    pub fn open_truncate(
        &mut self,
        path: &str,
        grants: [&EffectGrants; 3],
    ) -> Outcome<Result<WriteHandle, IoError>> {
        if self.providers.contains(&ProviderVersion::FilesV2) {
            self.check_running()?;
        } else {
            self.require_model(ProviderVersion::FilesV1, "fs.openTruncate")?;
        }
        if !grants
            .into_iter()
            .all(|grant| grant.allows_write(path.as_ref()))
        {
            return Ok(Err(IoError::Denied));
        }
        self.dispatch_virtual(Operation::OpenTruncate(path.into()), |world| {
            world.files.check_name(path.as_ref())?;
            // The successful open's event number never repeats in this world.
            let ordinal = world.events;
            world.files.open_truncate(path, ordinal);
            Ok(WriteHandle {
                owner: Arc::clone(&world.process_owner),
                task: world.task,
                ordinal,
            })
        })
    }

    /// A failed write leaves both durable contents and the writer offset alone.
    pub fn write_handle(
        &mut self,
        handle: &WriteHandle,
        bytes: &[u8],
    ) -> Outcome<Result<(), IoError>> {
        self.check_running()?;
        let Some(path) = self.writer_path(handle) else {
            return Ok(Err(IoError::Closed));
        };
        self.dispatch_virtual(Operation::WriteHandle(path.into()), |world| {
            Ok(world.files.write(handle.ordinal, bytes)?)
        })
    }

    pub fn close_handle(&mut self, handle: &WriteHandle) -> Outcome<Result<(), IoError>> {
        self.check_running()?;
        let Some(path) = self.writer_path(handle) else {
            return Ok(Err(IoError::Closed));
        };
        self.dispatch_virtual(Operation::CloseHandle(path.into()), |world| {
            world.files.close(handle.ordinal);
            Ok(())
        })
    }

    /// Accept up to `limit` bytes into visible data under `files/2`.
    pub fn write_prefix(
        &mut self,
        handle: &WriteHandle,
        bytes: &[u8],
        limit: usize,
    ) -> Outcome<Result<usize, IoError>> {
        self.dispatch_persistent_writer(handle, "fs.write", Operation::WriteHandle, |fs, handle| {
            fs.write(handle, bytes, limit)
        })
    }

    /// Accept up to `limit` bytes into the writer's process-local buffer.
    pub fn buffer_write(
        &mut self,
        handle: &WriteHandle,
        bytes: &[u8],
        limit: usize,
    ) -> Outcome<Result<usize, IoError>> {
        self.dispatch_persistent_writer(
            handle,
            "fs.bufferWrite",
            Operation::BufferWrite,
            |fs, handle| fs.buffer_write(handle, bytes, limit),
        )
    }

    pub fn flush_handle(&mut self, handle: &WriteHandle) -> Outcome<Result<(), IoError>> {
        self.dispatch_persistent_writer(handle, "fs.flush", Operation::FlushHandle, FilesV2::flush)
    }

    pub fn sync_file(&mut self, handle: &WriteHandle) -> Outcome<Result<(), IoError>> {
        self.dispatch_persistent_writer(
            handle,
            "fs.syncFile",
            Operation::SyncFile,
            FilesV2::sync_file,
        )
    }

    fn dispatch_persistent_writer<T>(
        &mut self,
        handle: &WriteHandle,
        name: &str,
        operation: impl FnOnce(String) -> Operation,
        apply: impl FnOnce(&mut FilesV2, &files_v2::WriteHandle) -> Result<T, files_v2::FileError>,
    ) -> Outcome<Result<T, IoError>> {
        self.require_model(ProviderVersion::FilesV2, name)?;
        let Some(path) = self.writer_path(handle) else {
            return Ok(Err(IoError::Closed));
        };
        self.dispatch_virtual(operation(path.into()), |world| {
            Ok(world.files.on_writer(handle.ordinal, apply)?)
        })
    }

    /// Harness operation that persists the virtual directory, not file data.
    pub fn sync_directory(&mut self) -> Outcome<Result<(), IoError>> {
        self.require_model(ProviderVersion::FilesV2, "fs.syncDirectory")?;
        self.dispatch_virtual(Operation::SyncDirectory, |world| {
            world.files.persistent().sync_directory();
            Ok(())
        })
    }

    fn writer_path(&self, handle: &WriteHandle) -> Option<&str> {
        if handle.task != self.task || !Arc::ptr_eq(&handle.owner, &self.process_owner) {
            return None;
        }
        self.files.writer_path(handle.ordinal)
    }

    pub fn task(&self) -> TaskId {
        self.task
    }

    /// Restart at the entry boundary. The next `run` evaluates the entry
    /// from scratch under the new task identity.
    pub fn restart(&mut self) -> Outcome<TaskId> {
        self.require_model(ProviderVersion::ProcessV1, "process.restart")?;
        self.recover(Crash::Restart)
    }

    /// Lose buffered and visible state that did not persist and advance the
    /// process epoch. Harness state, including acknowledgments, survives.
    pub fn power_loss(&mut self) -> Outcome<TaskId> {
        self.require_model(ProviderVersion::FilesV2, "process.powerLoss")?;
        self.recover(Crash::PowerLoss)
    }

    fn recover(&mut self, crash: Crash) -> Outcome<TaskId> {
        let (operation, name) = match crash {
            Crash::Restart => (Operation::Restart, "process.restart"),
            Crash::PowerLoss => (Operation::PowerLoss, "process.powerLoss"),
        };
        let task = TaskId(self.task.0.checked_add(1).ok_or_else(|| {
            ExecutionFailure::new(FailureClass::ResourceLimit, name, "task epoch overflow")
        })?);
        self.charge_events(1)?;
        self.files.crash(crash);
        self.timers.clear();
        self.timer_ordinals.clear();
        self.task = task;
        self.task_ids.clear();
        self.task_ids.insert(SpawnPath::default(), task);
        self.push_operation(task, operation, OperationOutcome::Ok, None);
        Ok(task)
    }

    /// Record an application result delivered to the external harness.
    pub fn acknowledge(
        &mut self,
        label: impl Into<String>,
        result: Result<(), IoError>,
    ) -> Outcome<()> {
        self.require_model(ProviderVersion::ProcessV1, "process.acknowledge")?;
        self.charge_events(1)?;
        self.acknowledgments.push(Acknowledgment {
            label: label.into(),
            task: self.task,
            result,
        });
        self.push_operation(
            self.task,
            Operation::Acknowledge,
            result.map_or_else(OperationOutcome::IoError, |_| OperationOutcome::Ok),
            None,
        );
        Ok(())
    }

    pub fn acknowledgments(&self) -> &[Acknowledgment] {
        &self.acknowledgments
    }

    /// Evaluate a harness postcondition at a specified boundary, after any
    /// intervening restarts or recovery reads.
    pub fn expect(
        &mut self,
        name: impl Into<String>,
        check: impl FnOnce(&World) -> Result<(), String>,
    ) -> Outcome<()> {
        self.charge_events(1)?;
        let result = check(self);
        self.push_operation(
            self.task,
            Operation::Check,
            if result.is_ok() {
                OperationOutcome::Ok
            } else {
                OperationOutcome::Aborted(FailureClass::Postcondition)
            },
            None,
        );
        result.map_err(|detail| self.fail_invariant(name.into(), detail).into())
    }

    fn require_model(&self, version: ProviderVersion, operation: &str) -> Outcome<()> {
        self.check_running()?;
        if self.providers.contains(&version) {
            return Ok(());
        }
        Err(ExecutionFailure::new(
            FailureClass::MissingProvider,
            operation,
            format!("no {version:?} model configured"),
        )
        .into())
    }

    fn dispatch_virtual<T>(
        &mut self,
        operation: Operation,
        apply: impl FnOnce(&mut World) -> Result<T, ProviderError>,
    ) -> Outcome<Result<T, IoError>> {
        let task = self.task;
        let result = WorldProvider(self, task, None).dispatch_io(operation, None, apply);
        self.check_running()?;
        match result {
            Ok(value) => Ok(Ok(value)),
            Err(ProviderError::Modeled(error)) => Ok(Err(error)),
            Err(ProviderError::Abort(failure)) => Err(Stop::Failed(failure)),
        }
    }

    pub fn run(
        &mut self,
        plan: &OrderedPlan<'_>,
        raw: &str,
        inspect: bool,
        operator: &EffectGrants,
        package: &EffectGrants,
        delegated: &EffectGrants,
    ) -> Outcome<(String, Vec<String>)> {
        self.run_with_requirements(
            plan,
            raw,
            inspect,
            [operator, package, delegated],
            ProviderRequirements::default(),
        )
    }

    /// Run against the selected virtual models under explicit provider requirements.
    pub fn run_with_requirements(
        &mut self,
        plan: &OrderedPlan<'_>,
        raw: &str,
        inspect: bool,
        grants: [&EffectGrants; 3],
        requirements: ProviderRequirements,
    ) -> Outcome<(String, Vec<String>)> {
        self.with_entry(grants, None, requirements, |bindings| {
            plan.run_entry(raw, inspect, bindings)
        })
    }

    pub(crate) fn run_with_channel(
        &mut self,
        plan: &OrderedPlan<'_>,
        raw: &str,
        inspect: bool,
        grants: [&EffectGrants; 3],
        channel: Option<&mut dyn Channel>,
    ) -> Outcome<(String, Vec<String>)> {
        if channel.is_some() && plan.scalar_plan().has_task_scheduling() {
            return Err(ExecutionFailure::unsupported_target(
                "std.task",
                "exact scalar replay",
                "task scopes require scheduler replay",
            )
            .into());
        }
        let requirements = ProviderRequirements {
            recovery: channel.as_deref().map(|channel| {
                if channel.checks_transcript() {
                    ProviderRecovery::CheckedReplay
                } else {
                    ProviderRecovery::ModelReplay
                }
            }),
            ..ProviderRequirements::default()
        };
        self.with_entry(grants, channel, requirements, |bindings| {
            plan.run_entry(raw, inspect, bindings)
        })
    }

    fn with_entry<T>(
        &mut self,
        [operator, package, delegated]: [&EffectGrants; 3],
        channel: Option<&mut dyn Channel>,
        requirements: ProviderRequirements,
        run: impl FnOnce(&mut EffectBindings<'_>) -> Result<T, ExecutionFailure>,
    ) -> Outcome<T> {
        self.check_running()?;
        let mut trace = self.trace.take();
        let tick = self.tick;
        let task = self.task;
        self.in_entry = true;
        let mut provider = WorldProvider(self, task, channel);
        let mut bindings = EffectBindings::new(&mut provider, operator, package, delegated)
            .with_requirements(requirements);
        if let Some(trace) = &mut trace {
            bindings = bindings.with_trace(trace).at_virtual_tick(tick);
        }
        let result = run(&mut bindings);
        let channel = provider.2.take();
        self.in_entry = false;
        self.trace = trace;
        let interrupted = self.interrupted.take();
        // A world limit is distinct from an application ResourceLimit failure.
        self.check_running()?;
        if let Some(injection) = interrupted {
            if let Some(channel) = channel.filter(|channel| channel.active()) {
                let request = Request {
                    site: match injection.crash {
                        Crash::Restart => "process.restart",
                        Crash::PowerLoss => "process.power_loss",
                    }
                    .into(),
                    task: self.task.0,
                    tick: self.now(),
                    attempt: 0,
                    arguments: serde_json::json!(injection.point),
                };
                channel.before(&request)?;
                let recovered = self.recover(injection.crash);
                channel.after(Observation {
                    request,
                    outcome: match &recovered {
                        Ok(task) => serde_json::json!({"ok": task}),
                        Err(stop) => serde_json::json!({"stopped": format!("{stop:?}")}),
                    },
                    state: self.replay_state(),
                })?;
                recovered?;
            } else {
                self.recover(injection.crash)?;
            }
            return Err(Stop::Crashed(injection));
        }
        let reached_quiescence = match &result {
            Ok(_) => true,
            Err(failure) => {
                !self.task_choices.records().is_empty()
                    && failure.operation.as_deref() != Some("simulation.scheduler")
            }
        };
        if reached_quiescence {
            self.task_choices.finish()?;
        }
        result.map_err(Stop::Failed)
    }

    /// Request an ordinary numerical key through the same grant intersection
    /// used by other embedders. Only the selected virtual seed model can serve it.
    pub fn system_seed(
        &mut self,
        operator: &EffectGrants,
        package: &EffectGrants,
        delegated: &EffectGrants,
    ) -> Outcome<Result<Key, RandomError>> {
        self.check_running()?;
        let mut trace = self.trace.take();
        let tick = self.tick;
        let task = self.task;
        let mut provider = WorldProvider(self, task, None);
        let mut bindings = EffectBindings::new(&mut provider, operator, package, delegated);
        if let Some(trace) = &mut trace {
            bindings = bindings.with_trace(trace).at_virtual_tick(tick);
        }
        let result = bindings.system_seed();
        self.trace = trace;
        self.check_running()?;
        result.map_err(Stop::Failed)
    }

    pub fn providers(&self) -> &BTreeSet<ProviderVersion> {
        &self.providers
    }

    /// Bind the caller's replay context to the admitted wall provider and model.
    pub fn wall_replay_key(&self, context: blake3::Hash) -> Option<blake3::Hash> {
        self.wall_import.as_ref()?.replay_key(context)
    }

    pub fn args(&self) -> &[String] {
        &self.args
    }

    pub fn env(&self, name: &str) -> Option<&str> {
        self.environment.get(name).map(String::as_str)
    }

    pub fn file(&self, path: &str) -> Option<&str> {
        std::str::from_utf8(self.file_bytes(path)?).ok()
    }

    pub fn file_bytes(&self, path: &str) -> Option<&[u8]> {
        self.files.bytes(path.as_ref())
    }

    /// Inspect durable content at the durable directory mapping.
    pub fn durable_file_bytes(&self, path: impl AsRef<OsStr>) -> Option<&[u8]> {
        self.files.durable_bytes(path.as_ref())
    }

    pub fn stdout(&self) -> &str {
        &self.stdout
    }

    pub fn stderr(&self) -> &str {
        &self.stderr
    }

    /// Append a diagnostic line to the independently granted virtual stderr.
    pub fn print_stderr(
        &mut self,
        text: &str,
        grants: [&EffectGrants; 3],
    ) -> Outcome<Result<(), IoError>> {
        self.require_model(ProviderVersion::ProcessV1, "io.stderr")?;
        if !grants.into_iter().all(EffectGrants::allows_stderr) {
            return Ok(Err(IoError::Denied));
        }
        self.dispatch_virtual(Operation::Stderr, |world| {
            world.stderr.push_str(text);
            world.stderr.push('\n');
            Ok(())
        })
    }

    pub fn now(&self) -> u64 {
        self.tick
    }

    pub fn wall_now(&self) -> i128 {
        self.wall_at_zero + i128::from(self.tick)
    }

    pub(crate) fn replay_state(&self) -> serde_json::Value {
        serde_json::json!({
            "files": self.files.replay_state(),
            "streams": crate::replay::state_key(&(&self.stdout, &self.stderr, self.stdin.position())),
            "seed_cursor": self.seed_provider.cursor(),
            "task": self.task.0,
            "acknowledgments": self.acknowledgments.iter().map(|ack| (
                &ack.label, ack.task.0, ack.result.err().map(IoError::code)
            )).collect::<Vec<_>>(),
            "wall": self.wall_now(),
            "events": self.events,
            "fuel": self.fuel,
        })
    }

    /// Set wall time at the current tick, without moving monotonic time.
    pub fn correct_wall(&mut self, timestamp: i64) -> Outcome<()> {
        self.charge_events(1)?;
        self.wall_at_zero = i128::from(timestamp) - i128::from(self.tick);
        Ok(())
    }

    /// Deadlines are monotonic ticks relative to this world.
    pub fn expired(&self, deadline: u64) -> bool {
        self.tick >= deadline
    }

    pub fn schedule_timer(&mut self, source: u64, delay_ns: i64) -> Outcome<Timer> {
        self.check_running()?;
        let timer = self.prepare_timer(self.task, source, delay_ns)?;
        self.enqueue_timer(timer)?;
        Ok(timer)
    }

    fn prepare_timer(&self, task: TaskId, source: u64, delay_ns: i64) -> Outcome<Timer> {
        let invalid = |message| ExecutionFailure::new(FailureClass::Precondition, "timer", message);
        let delay = u64::try_from(delay_ns).map_err(|_| invalid("negative timer delay"))?;
        let tick = self
            .tick
            .checked_add(delay)
            .ok_or_else(|| invalid("timer deadline overflow"))?;
        let ordinal = self.timer_ordinals.get(&source).copied().unwrap_or(0);
        ordinal
            .checked_add(1)
            .ok_or_else(|| invalid("timer ordinal overflow"))?;
        Ok(Timer {
            tick,
            source,
            ordinal,
            task,
        })
    }

    fn enqueue_timer(&mut self, timer: Timer) -> Outcome<()> {
        self.charge_events(1)?;
        self.timer_ordinals.insert(timer.source, timer.ordinal + 1);
        let enqueue = self.trace.as_mut().and_then(|trace| {
            trace.record(Clock::VirtualNanoseconds(self.tick), Kind::TimerEnqueued)
        });
        self.timers.insert(timer, enqueue);
        self.await_tick(timer.tick, self.events + 1, 0);
        Ok(())
    }

    fn await_tick(&mut self, tick: u64, first: usize, last: usize) {
        let events = self.awaited.entry(tick).or_insert((first, last));
        *events = (events.0.min(first), events.1.max(last));
    }

    /// When no work is runnable, jump to the next pending tick and admit
    /// its entire timer batch in stable order. Budget rejection is atomic.
    pub fn advance_to_next_timer(&mut self) -> Outcome<Vec<Timer>> {
        self.check_running()?;
        let Some(tick) = self.next_timer_tick() else {
            return Ok(Vec::new());
        };
        self.admit_at(tick, 0)
    }

    fn next_timer_tick(&self) -> Option<u64> {
        self.timers.first_key_value().map(|(timer, _)| timer.tick)
    }

    fn timers_at(&self, tick: u64) -> impl Iterator<Item = Timer> + '_ {
        self.timers
            .keys()
            .copied()
            .take_while(move |timer| timer.tick == tick)
    }

    fn admit_at(&mut self, tick: u64, extra: usize) -> Outcome<Vec<Timer>> {
        if tick > self.budgets.horizon {
            return Err(self.exhaust(Limit::Horizon {
                next: tick,
                permitted: self.budgets.horizon,
            }));
        }
        let batch: Vec<_> = self.timers_at(tick).collect();
        if !batch.is_empty() {
            self.await_tick(tick, usize::MAX, self.events);
        }
        self.charge_events(batch.len().saturating_add(extra))?;
        // Time that an interruption added does not pass again.
        self.tick = self.tick.max(tick);
        for timer in &batch {
            if let Some(Some(enqueue)) = self.timers.remove(timer)
                && let Some(trace) = &mut self.trace
            {
                trace.record(
                    Clock::VirtualNanoseconds(tick),
                    Kind::TimerDelivered { enqueue },
                );
            }
        }
        Ok(batch)
    }

    /// The index is explicit, so choices in one stream do not move another.
    pub fn choose(
        &mut self,
        stream: ChoiceStream,
        index: u64,
        alternatives: NonZeroU32,
    ) -> Outcome<u32> {
        self.charge_events(1)?;
        let key = match stream {
            ChoiceStream::Scheduler => &self.streams.scheduler,
            ChoiceStream::Faults => &self.streams.faults,
            ChoiceStream::Application => &self.streams.application,
        };
        choose(key, index, alternatives)
    }

    /// Sample diagnostic metadata without moving application streams or
    /// spending any application fuel or events.
    pub fn diagnostic_choice(&self, index: u64, alternatives: NonZeroU32) -> Outcome<u32> {
        choose(&self.streams.diagnostics, index, alternatives)
    }

    fn check_running(&self) -> Outcome<()> {
        if let Some(violation) = &self.violation {
            return Err(violation.failure().into());
        }
        self.limit
            .map_or(Ok(()), |limit| Err(Stop::Inconclusive(limit)))
    }

    fn exhaust(&mut self, limit: Limit) -> Stop {
        self.limit = Some(limit);
        Stop::Inconclusive(limit)
    }

    fn charge_events(&mut self, count: usize) -> Outcome<()> {
        self.check_running()?;
        if count > self.budgets.events - self.events {
            return Err(self.exhaust(Limit::Events {
                permitted: self.budgets.events,
            }));
        }
        if count == 0 {
            return Ok(());
        }
        let first = self.events + 1;
        self.charges.push((first, self.tick));
        self.events += count;
        while let Some(Interruption::Delay { event, until }) = self.next_interruption()
            && (first..=self.events).contains(&event)
        {
            if until > self.budgets.horizon {
                return Err(self.exhaust(Limit::Horizon {
                    next: until,
                    permitted: self.budgets.horizon,
                }));
            }
            self.tick = self.tick.max(until);
            self.interrupted_times += 1;
        }
        Ok(())
    }

    fn charge_fuel(&mut self) -> Outcome<()> {
        self.check_running()?;
        if self.fuel == self.budgets.fuel {
            return Err(self.exhaust(Limit::Fuel {
                permitted: self.budgets.fuel,
            }));
        }
        self.fuel += 1;
        Ok(())
    }

    fn push_operation(
        &mut self,
        task: TaskId,
        operation: Operation,
        outcome: OperationOutcome,
        fault: Option<NonZeroUsize>,
    ) {
        self.transitions.push(Transition {
            event: self.events,
            tick: self.tick,
            task,
            operation,
            outcome,
            fault,
        });
    }

    fn fail_invariant(&mut self, name: String, detail: String) -> ExecutionFailure {
        let violation = Violation {
            name,
            event: self.events,
            detail,
        };
        let failure = violation.failure();
        self.violation = Some(violation);
        failure
    }

    fn record_operation(
        &mut self,
        task: TaskId,
        operation: Operation,
        outcome: OperationOutcome,
        fault: Option<NonZeroUsize>,
    ) -> Result<(), ExecutionFailure> {
        self.push_operation(task, operation, outcome, fault);
        let transition = self.transitions.last().expect("just recorded an operation");
        for invariant in &self.invariants {
            if let Err(detail) = (invariant.check)(self, transition) {
                return Err(self.fail_invariant(invariant.name.clone(), detail));
            }
        }
        Ok(())
    }
}

fn choose(key: &Key, index: u64, alternatives: NonZeroU32) -> Outcome<u32> {
    let distribution = Distribution::UniformI64 {
        lower: 0,
        upper: i64::from(alternatives.get()),
    };
    let draw = key
        .prepare(distribution)
        .expect("positive number of alternatives");
    draw.at(index).map(|value| value as u32).map_err(|error| {
        ExecutionFailure::new(FailureClass::ResourceLimit, "choice", error.to_string()).into()
    })
}

/// Dispatch is closed over the world's models. There is no fallback provider.
struct WorldProvider<'a, 'replay>(&'a mut World, TaskId, Option<&'replay mut dyn Channel>);

struct SimulatedFile {
    inner: Box<dyn ScopedFile>,
    released: Arc<AtomicUsize>,
}

impl ScopedFile for SimulatedFile {
    fn read_up_to(&mut self, limit: u64) -> Result<Vec<u8>, ProviderError> {
        self.inner.read_up_to(limit)
    }

    fn join_pending(&mut self) -> Result<(), ProviderError> {
        self.inner.join_pending()
    }

    fn release(self: Box<Self>) -> Result<(), ProviderError> {
        self.released.fetch_add(1, Ordering::Relaxed);
        self.inner.release()
    }
}

impl WorldProvider<'_, '_> {
    fn tick_i64(&self) -> Result<i64, ExecutionFailure> {
        i64::try_from(self.0.now()).map_err(|_| {
            ExecutionFailure::new(
                FailureClass::Arithmetic,
                "monotonicNow",
                "virtual tick is outside signed nanoseconds",
            )
        })
    }

    fn wait_virtual(&mut self, request: SleepRequest) -> Result<(), ProviderError> {
        let timer = self.schedule_task_timer(request)?;
        while self.0.timers.contains_key(&timer) {
            if let Err(stop) = self.0.advance_to_next_timer() {
                self.cancel_task_timer(timer);
                return Err(interpreter_stop(stop).into());
            }
        }
        Ok(())
    }

    fn dispatch_io<T>(
        &mut self,
        operation: Operation,
        attempts: Option<&mut Attempts<'_>>,
        apply: impl FnOnce(&mut World) -> Result<T, ProviderError>,
    ) -> Result<T, ProviderError> {
        self.dispatch_with_replacement_fault(operation, attempts, |world, _| apply(world))
    }

    fn dispatch_with_replacement_fault<T>(
        &mut self,
        operation: Operation,
        attempts: Option<&mut Attempts<'_>>,
        apply: impl FnOnce(&mut World, Option<ReplacementFault>) -> Result<T, ProviderError>,
    ) -> Result<T, ProviderError> {
        let Self(world, task, _) = self;
        world.charge_events(1).map_err(interpreter_stop)?;
        let key = (*task, operation);
        let fault = world.faults.get_mut(&key).and_then(|schedule| {
            schedule.seen += 1;
            let occurrence = NonZeroUsize::new(schedule.seen).expect("admitted occurrence");
            schedule
                .rules
                .remove(&occurrence)
                .map(|error| (occurrence, error))
        });
        let replacement = match &key.1 {
            Operation::ReplaceFileAtomic(path) => world
                .replacement_faults
                .get_mut(&(*task, path.clone()))
                .and_then(|schedule| {
                    schedule.seen += 1;
                    schedule
                        .rules
                        .remove(&NonZeroUsize::new(schedule.seen).expect("admitted occurrence"))
                }),
            _ => None,
        };
        let interrupted = match world.next_interruption() {
            Some(Interruption::Fail { event }) if event == world.events && world.in_entry => {
                interrupted_error(&key.1)
            }
            _ => None,
        };
        if interrupted.is_some() {
            world.interrupted_times += 1;
        }
        let fault_ordinal = fault
            .map(|(occurrence, _)| occurrence)
            .or_else(|| replacement.as_ref().map(|rule| rule.occurrence));
        let attempt = || match fault.map(|(_, error)| error).or(interrupted) {
            Some(error) => Err(error.into()),
            None => apply(world, replacement),
        };
        let result = match attempts {
            Some(attempts) => attempts.io(
                attempt,
                !matches!(
                    key.1,
                    Operation::ReadText(_)
                        | Operation::ReadNative(_)
                        | Operation::OpenFile(_)
                        | Operation::ReadFile
                        | Operation::Stdin
                        | Operation::Arguments
                        | Operation::Environment(_)
                ),
            ),
            None => attempt(),
        };
        if result.is_ok() && world.in_entry && interrupted_error(&key.1).is_some() {
            world.fallible.push(world.events);
        }
        let outcome = match (&result, world.interrupted) {
            (Err(ProviderError::Abort(_)), Some(injection)) => OperationOutcome::Crashed(injection),
            (Ok(_), _) => OperationOutcome::Ok,
            (Err(ProviderError::Modeled(error)), _) => OperationOutcome::IoError(*error),
            (Err(ProviderError::Abort(error)), _) => OperationOutcome::Aborted(error.class),
        };
        world.record_operation(key.0, key.1, outcome, fault_ordinal)?;
        result
    }

    fn replace_file(
        &mut self,
        path: &OsStr,
        bytes: &[u8],
        attempts: Option<&mut Attempts<'_>>,
    ) -> Result<(), ProviderError> {
        self.dispatch_with_replacement_fault(
            Operation::ReplaceFileAtomic(path.into()),
            attempts,
            |world, fault| {
                let writes = fault
                    .as_ref()
                    .map_or(&[][..], |fault| fault.writes.as_slice());
                let crash = fault.as_ref().and_then(|fault| fault.crash);
                let fail_sync = fault
                    .as_ref()
                    .is_some_and(|fault| fault.fail_directory_sync);
                match world
                    .files
                    .persistent()
                    .run_replacement(path, bytes, writes, crash, fail_sync)
                {
                    Ok(()) => Ok(()),
                    Err(ReplaceError::BeforeRename { source, .. }) => Err(io_error(source).into()),
                    Err(ReplaceError::CommitDurabilityUnknown) => {
                        Err(IoError::CommitDurabilityUnknown.into())
                    }
                    Err(ReplaceError::Crashed(injection)) => {
                        world.interrupted = Some(injection);
                        Err(crash_abort(injection).into())
                    }
                }
            },
        )
    }
}

fn crash_abort(injection: CrashInjection) -> ExecutionFailure {
    ExecutionFailure::new(
        FailureClass::HostAbort,
        "fs.replace_atomic",
        format!("simulated {:?} at {:?}", injection.crash, injection.point),
    )
}

fn interpreter_stop(stop: Stop) -> ExecutionFailure {
    match stop {
        Stop::Inconclusive(limit) => ExecutionFailure::new(
            FailureClass::ResourceLimit,
            "simulation",
            format!("simulation budget exhausted: {limit:?}"),
        ),
        Stop::Failed(failure) => failure,
        Stop::Crashed(injection) => crash_abort(injection),
    }
}

impl EffectProvider for WorldProvider<'_, '_> {
    fn provider_contract(&self, signature: ProviderSignature) -> Option<ProviderContract> {
        if !signature.supported_by(self) {
            return None;
        }
        let recovery = match self.2.as_deref() {
            Some(channel)
                if channel.active()
                    && channel.checks_transcript()
                    && matches!(
                        signature.capability(),
                        Capability::ReadText
                            | Capability::WriteText
                            | Capability::Rename
                            | Capability::ReplaceFileAtomic
                            | Capability::Stdin
                            | Capability::Stdout
                            | Capability::Stderr
                            | Capability::RandomSystem
                    ) =>
            {
                ProviderRecovery::CheckedReplay
            }
            _ => ProviderRecovery::ModelReplay,
        };
        Some(ProviderContract::new(signature, recovery))
    }

    fn supports(&self, capability: Capability) -> bool {
        let version = match capability {
            Capability::Rename if self.0.providers.contains(&ProviderVersion::FilesV2) => {
                return self.0.files.atomic();
            }
            Capability::ReadText | Capability::WriteText | Capability::Rename => {
                return self.0.providers.contains(&ProviderVersion::TextFilesV1)
                    || self.0.providers.contains(&ProviderVersion::FilesV1)
                    || self.0.providers.contains(&ProviderVersion::FilesV2);
            }
            // Simulation never delegates secure entropy to the host.
            Capability::CryptoEntropy => return false,
            Capability::Arguments => ProviderVersion::ArgumentsV1,
            Capability::Environment => ProviderVersion::EnvironmentV1,
            Capability::Stderr => {
                return self.0.providers.contains(&ProviderVersion::StderrV1)
                    || self.0.providers.contains(&ProviderVersion::ProcessV1);
            }
            Capability::Stdout => {
                return self.0.providers.contains(&ProviderVersion::StdoutV1)
                    || self.0.providers.contains(&ProviderVersion::ProcessV1);
            }
            Capability::RandomSystem => ProviderVersion::RandomSystemV1,
            Capability::WallClock => ProviderVersion::VirtualWallV1,
            Capability::ReadFile => ProviderVersion::ReadFilesV1,
            Capability::Stdin => ProviderVersion::ProcessV1,
            Capability::ReplaceFileAtomic => return self.0.files.atomic(),
            Capability::NetResolve
            | Capability::NetConnect
            | Capability::NetListen
            | Capability::NetStream
            | Capability::TenantRestore => return false,
            Capability::MonotonicClock | Capability::Timer => ProviderVersion::VirtualMonotonicV1,
        };
        self.0.providers.contains(&version)
    }

    fn before_step(&mut self) -> Result<(), ExecutionFailure> {
        self.0.charge_fuel().map_err(interpreter_stop)
    }

    fn requires_source_steps(&self) -> bool {
        true
    }

    fn schedules_tasks(&self) -> bool {
        true
    }

    fn choose_task(&mut self, runnable: Vec<SpawnPath>) -> Result<usize, ExecutionFailure> {
        let mut log = std::mem::take(&mut self.0.task_choices);
        let result = log.select(self.0, runnable);
        self.0.task_choices = log;
        result.map_err(interpreter_stop)
    }

    fn set_task_path(&mut self, path: &SpawnPath) {
        self.1 = *self.0.task_ids.entry(path.clone()).or_insert_with(|| {
            let id = TaskId(self.0.next_child_id);
            self.0.next_child_id -= 1;
            id
        });
    }

    fn monotonic_now(&mut self) -> Result<Instant, ProviderError> {
        self.0.charge_events(1).map_err(interpreter_stop)?;
        let tick = self.tick_i64();
        let outcome = tick.as_ref().map_or_else(
            |failure| OperationOutcome::Aborted(failure.class),
            |_| OperationOutcome::Ok,
        );
        self.0
            .record_operation(self.1, Operation::MonotonicNow, outcome, None)?;
        Ok(self.0.monotonic_domain.instant(tick?))
    }

    fn sleep(&mut self, duration: Duration) -> Result<(), ProviderError> {
        self.wait_virtual(SleepRequest::For(duration))
    }

    fn sleep_until(&mut self, deadline: &Instant) -> Result<(), ProviderError> {
        self.wait_virtual(SleepRequest::Until(deadline.clone()))
    }

    fn schedule_task_timer(&mut self, request: SleepRequest) -> Result<Timer, ProviderError> {
        let delay = match request {
            SleepRequest::For(duration) => {
                self.0
                    .monotonic_domain
                    .instant(self.tick_i64()?)
                    .checked_add(duration)?;
                duration.as_nanos()
            }
            SleepRequest::Until(deadline) => {
                let deadline = self.0.monotonic_domain.ticks(&deadline)?;
                deadline.saturating_sub(self.tick_i64()?).max(0)
            }
        };
        let timer = self
            .0
            .prepare_timer(self.1, self.1.0, delay)
            .map_err(interpreter_stop)?;
        self.0.enqueue_timer(timer).map_err(interpreter_stop)?;
        Ok(timer)
    }

    fn admit_task_timers(
        &mut self,
        advance: bool,
        deadline: Option<&Instant>,
    ) -> Result<Vec<Timer>, ExecutionFailure> {
        let ceiling = deadline
            .map(|deadline| self.0.monotonic_domain.ticks(deadline))
            .transpose()?;
        // After a delay, timers of several ticks can be due.
        let mut admitted = Vec::new();
        while let Some(tick) = self.0.next_timer_tick() {
            let advance = advance && admitted.is_empty();
            if (!advance && tick > self.0.now())
                || ceiling.is_some_and(|ceiling| {
                    u64::try_from(ceiling).map_or(true, |limit| tick > limit)
                })
            {
                break;
            }
            admitted.extend(self.0.admit_at(tick, 0).map_err(interpreter_stop)?);
        }
        Ok(admitted)
    }

    fn halted(&self) -> bool {
        self.0.interrupted.is_some() || self.0.check_running().is_err()
    }

    fn observe_deadline(&mut self, deadline: &Instant) {
        let tick = self.0.monotonic_domain.ticks(deadline);
        if let Some(tick) = tick.ok().and_then(|tick| u64::try_from(tick).ok()) {
            // The program may have chosen the deadline long before using it.
            self.0.await_tick(tick, 0, self.0.events);
        }
    }

    fn observe_cancelled(&mut self, path: &SpawnPath, site: Option<&crate::SourceSpan>) {
        self.0.cancelled.push(CancelledTask {
            task: path.clone(),
            site: site.cloned(),
        });
    }

    fn cancel_task_timer(&mut self, timer: Timer) {
        if self.0.timers.remove(&timer).is_some() {
            self.0.await_tick(timer.tick, usize::MAX, self.0.events);
        }
    }

    fn task_timer_deadline(&self, timer: Timer) -> Option<Instant> {
        let tick = i64::try_from(timer.tick).ok()?;
        Some(self.0.monotonic_domain.instant(tick))
    }

    fn task_clock(&mut self) -> Result<Instant, ProviderError> {
        Ok(self.0.monotonic_domain.instant(self.tick_i64()?))
    }

    fn task_timer_pending(&self, timer: Timer) -> bool {
        self.0.timers.contains_key(&timer)
    }

    fn virtual_tick(&self) -> Option<u64> {
        Some(self.0.now())
    }

    fn open_read(&mut self, path: &OsStr) -> Result<Box<dyn ScopedFile>, ProviderError> {
        let key = path.to_str().ok_or(IoError::NotFound)?;
        let inner = self.dispatch_io(Operation::OpenFile(key.into()), None, |world| {
            world.files.check_name(path)?;
            Ok(std::io::Cursor::new(
                world.files.bytes(path).ok_or(IoError::NotFound)?.to_vec(),
            ))
        })?;
        Ok(Box::new(SimulatedFile {
            inner: Box::new(inner),
            released: Arc::clone(&self.0.released_files),
        }))
    }

    fn read_file(
        &mut self,
        file: &mut dyn ScopedFile,
        limit: u64,
    ) -> Result<Vec<u8>, ProviderError> {
        self.dispatch_io(Operation::ReadFile, None, |_| file.read_up_to(limit))
    }

    fn replay_position(&self) -> Option<(u64, u64)> {
        self.2
            .as_deref()
            .filter(|channel| channel.active())
            .map(|_| (self.1.0, self.0.now()))
    }

    fn replay_before(&mut self, request: &Request) -> Result<(), ExecutionFailure> {
        self.2.as_mut().expect("replay channel").before(request)
    }

    fn replay_after(
        &mut self,
        request: Request,
        outcome: serde_json::Value,
    ) -> Result<(), ExecutionFailure> {
        self.2.as_mut().expect("replay channel").after(Observation {
            request,
            outcome,
            state: self.0.replay_state(),
        })
    }

    fn wall_now(&mut self) -> Result<Timestamp, ProviderError> {
        let Self(world, task, _) = self;
        world.charge_events(1).map_err(interpreter_stop)?;
        let timestamp = i64::try_from(world.wall_now())
            .map(Timestamp::from_unix_nanos)
            .map_err(|_| {
                ExecutionFailure::new(
                    FailureClass::Arithmetic,
                    "wallNow",
                    "virtual wall timestamp is outside signed nanoseconds",
                )
            });
        let outcome = match &timestamp {
            Ok(_) => OperationOutcome::Ok,
            Err(failure) => OperationOutcome::Aborted(failure.class),
        };
        world.record_operation(*task, Operation::WallNow, outcome, None)?;
        Ok(timestamp?)
    }

    // All calls into this private provider go through EffectBindings.
    // Keep the model attempt inside the budget and before invariant checks.
    fn system_seed_with_attempts(
        &mut self,
        attempts: Option<&mut Attempts<'_>>,
    ) -> Result<Result<u64, RandomError>, ExecutionFailure> {
        self.0.charge_events(1).map_err(interpreter_stop)?;
        let result = match attempts {
            Some(attempts) => attempts.seed(|| self.0.seed_provider.system_seed()),
            None => self.0.seed_provider.system_seed(),
        };
        let outcome = match &result {
            Ok(Ok(_)) => OperationOutcome::Ok,
            Ok(Err(error)) => OperationOutcome::RandomError(*error),
            Err(error) => OperationOutcome::Aborted(error.class),
        };
        self.0
            .record_operation(self.1, Operation::SystemSeed, outcome, None)?;
        result
    }

    fn read_text_with_attempts(
        &mut self,
        path: &str,
        attempts: Option<&mut Attempts<'_>>,
    ) -> Result<String, ProviderError> {
        let ReadOutput::Text(text) = self.read_bounded_with_attempts(
            path.as_ref(),
            ReadRequest::Text(DEFAULT_READ_LIMIT),
            attempts,
        )?
        else {
            unreachable!("text read")
        };
        Ok(text)
    }

    fn supports_bounded_read(&self) -> bool {
        self.supports(Capability::ReadText)
    }

    fn write_text_with_attempts(
        &mut self,
        path: &str,
        text: &str,
        attempts: Option<&mut Attempts<'_>>,
    ) -> Result<(), ProviderError> {
        self.dispatch_io(Operation::WriteText(path.into()), attempts, |world| {
            world.files.check_name(path.as_ref())?;
            Ok(world.files.write_text(path, text.as_bytes())?)
        })
    }

    fn replace_file_atomic_with_attempts(
        &mut self,
        path: &str,
        bytes: &[u8],
        attempts: Option<&mut Attempts<'_>>,
    ) -> Result<(), ProviderError> {
        self.replace_file(path.as_ref(), bytes, attempts)
    }

    fn replace_native_file_atomic(
        &mut self,
        path: &OsStr,
        bytes: &[u8],
    ) -> Result<(), ProviderError> {
        self.replace_file(path, bytes, None)
    }

    fn read_bounded_with_attempts(
        &mut self,
        path: &std::ffi::OsStr,
        request: ReadRequest,
        attempts: Option<&mut Attempts<'_>>,
    ) -> Result<ReadOutput, ProviderError> {
        let operation = match path.to_str() {
            Some(key) => Operation::ReadText(key.into()),
            None if self.0.providers.contains(&ProviderVersion::FilesV2) => {
                Operation::ReadNative(path.into())
            }
            None => return Err(IoError::InvalidText.into()),
        };
        self.dispatch_io(operation, attempts, |world| {
            world.files.check_name(path)?;
            let mut source = world.files.bytes(path).ok_or(IoError::NotFound)?;
            bounded_read::read(&mut source, request, |_| IoError::Unavailable)
        })
    }

    fn read_stdin_with_attempts(
        &mut self,
        request: ReadRequest,
        attempts: Option<&mut Attempts<'_>>,
    ) -> Result<ReadOutput, ProviderError> {
        self.dispatch_io(Operation::Stdin, attempts, |world| {
            bounded_read::read(&mut world.stdin, request, |_| IoError::Unavailable)
        })
    }

    fn print_with_attempts(
        &mut self,
        text: &str,
        attempts: Option<&mut Attempts<'_>>,
    ) -> Result<(), ProviderError> {
        self.dispatch_io(Operation::Stdout, attempts, |world| {
            world.stdout.push_str(text);
            world.stdout.push('\n');
            Ok(())
        })
    }

    fn print_error_with_attempts(
        &mut self,
        text: &str,
        attempts: Option<&mut Attempts<'_>>,
    ) -> Result<(), ProviderError> {
        self.dispatch_io(Operation::Stderr, attempts, |world| {
            world.stderr.push_str(text);
            world.stderr.push('\n');
            Ok(())
        })
    }

    fn args_with_attempts(
        &mut self,
        attempts: Option<&mut Attempts<'_>>,
    ) -> Result<Vec<OsString>, ProviderError> {
        self.dispatch_io(Operation::Arguments, attempts, |world| {
            Ok(world.args.iter().map(OsString::from).collect())
        })
    }

    fn env_with_attempts(
        &mut self,
        name: &str,
        attempts: Option<&mut Attempts<'_>>,
    ) -> Result<Option<OsString>, ProviderError> {
        self.dispatch_io(Operation::Environment(name.into()), attempts, |world| {
            Ok(world.environment.get(name).map(OsString::from))
        })
    }

    fn rename_with_attempts(
        &mut self,
        source: &str,
        destination: &str,
        attempts: Option<&mut Attempts<'_>>,
    ) -> Result<(), ProviderError> {
        self.dispatch_io(
            Operation::Rename {
                source: source.into(),
                destination: destination.into(),
            },
            attempts,
            |world| {
                world.files.check_name(source.as_ref())?;
                world.files.check_name(destination.as_ref())?;
                Ok(world.files.rename(source, destination)?)
            },
        )
    }
}
