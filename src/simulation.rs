//! Per-run state for the typed scalar interpreter and virtual-time harness.
//! Identical configuration, inputs and harness calls give identical modeled
//! state and choices. No application effect is forwarded to the host.

use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsString,
    num::{NonZeroU32, NonZeroUsize},
    sync::Arc,
};

mod files;
pub mod minimize;

use files::Files;
pub use files::WriteHandle;

use crate::{
    ExecutionFailure, FailureClass,
    abi::providers::WallImport,
    modules::{
        Capability, DEFAULT_READ_LIMIT, EffectBindings, EffectGrants, EffectProvider, IoError,
        Linked, OrderedPlan, ProviderError, ReadOutput, ReadRequest, Timestamp, bounded_read,
    },
    observe::effects::{Attempts, Clock, EffectTrace, Kind},
    random::{Distribution, Key, RandomError, SimulationStreams, VirtualSeedProvider},
    replay::{Channel, Observation, Request},
};

pub mod native;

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
    #[serde(rename = "files/1")]
    FilesV1,
    #[serde(rename = "process/1")]
    ProcessV1,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Budgets {
    /// One unit per evaluated scalar instruction, including pure instructions.
    pub fuel: usize,
    /// One unit per dispatched effect, timer insertion, timer delivery,
    /// wall correction, requested choice or process lifecycle boundary.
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
            stdin: Vec::new(),
            budgets,
        }
    }
}

/// The ordering is part of the timer model: tick, source, then local ordinal.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Timer {
    pub tick: u64,
    pub source: u64,
    pub ordinal: u64,
    pub task: TaskId,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChoiceStream {
    Scheduler,
    Faults,
    Application,
}

/// Stable identity used by a fault selector. Today only the root task runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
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
    WriteText(String),
    Rename { source: String, destination: String },
    OpenTruncate(String),
    WriteHandle(String),
    CloseHandle(String),
    Stdout,
    Stderr,
    Stdin,
    Arguments,
    Environment(String),
    SystemSeed,
    WallNow,
    Acknowledge,
    Restart,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", content = "error", rename_all = "snake_case")]
pub enum OperationOutcome {
    Ok,
    IoError(#[serde(serialize_with = "serialize_io_error")] IoError),
    RandomError(RandomError),
    Aborted(FailureClass),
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
            Operation::ReadText(_) | Operation::Rename { .. },
            IoError::NotFound
        ) | (Operation::Stdout | Operation::Stderr, IoError::BrokenPipe)
            | (
                Operation::OpenTruncate(_) | Operation::WriteHandle(_) | Operation::WriteText(_),
                IoError::DiskFull,
            )
            | (
                Operation::ReadText(_)
                    | Operation::WriteText(_)
                    | Operation::Rename { .. }
                    | Operation::OpenTruncate(_)
                    | Operation::WriteHandle(_)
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
    files: Files,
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
    transitions: Vec<Transition>,
    invariants: Vec<Invariant>,
    violation: Option<Violation>,
    trace: Option<EffectTrace>,
}

impl World {
    pub fn new(config: Config) -> Self {
        Self::build(config, None)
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
        let mut files = Files::default();
        for (path, text) in config.files {
            files.replace(&path, text.into_bytes());
        }
        for (path, bytes) in config.file_bytes {
            files.replace(&path, bytes);
        }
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
            transitions: Vec::new(),
            invariants: Vec::new(),
            violation: None,
            trace,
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

    /// Open a writer under the intersection of the three file-write grants.
    /// Successful open immediately creates or durably truncates the file.
    pub fn open_truncate(
        &mut self,
        path: &str,
        grants: [&EffectGrants; 3],
    ) -> Outcome<Result<WriteHandle, IoError>> {
        self.require_model(ProviderVersion::FilesV1, "fs.openTruncate")?;
        if !grants
            .into_iter()
            .all(|grant| grant.allows_write(path.as_ref()))
        {
            return Ok(Err(IoError::Denied));
        }
        self.dispatch_virtual(Operation::OpenTruncate(path.into()), |world| {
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

    fn writer_path(&self, handle: &WriteHandle) -> Option<&str> {
        if handle.task != self.task || !Arc::ptr_eq(&handle.owner, &self.process_owner) {
            return None;
        }
        Some(&self.files.writer(handle.ordinal)?.path)
    }

    pub fn task(&self) -> TaskId {
        self.task
    }

    /// Restart at the entry boundary. The next `run` evaluates the entry
    /// from scratch under the new task identity.
    pub fn restart(&mut self) -> Outcome<TaskId> {
        self.require_model(ProviderVersion::ProcessV1, "process.restart")?;
        let task = TaskId(self.task.0.checked_add(1).ok_or_else(|| {
            ExecutionFailure::new(
                FailureClass::ResourceLimit,
                "process.restart",
                "task epoch overflow",
            )
        })?);
        self.charge_events(1)?;
        self.files.close_all();
        self.timers.clear();
        self.timer_ordinals.clear();
        self.task = task;
        self.push_operation(task, Operation::Restart, OperationOutcome::Ok, None);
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
        self.run_with_channel(plan, raw, inspect, [operator, package, delegated], None)
    }

    pub(crate) fn run_with_channel(
        &mut self,
        plan: &OrderedPlan<'_>,
        raw: &str,
        inspect: bool,
        grants: [&EffectGrants; 3],
        channel: Option<&mut dyn Channel>,
    ) -> Outcome<(String, Vec<String>)> {
        self.with_entry(grants, channel, |bindings| {
            plan.run_entry(raw, inspect, bindings)
        })
    }

    fn with_entry<T>(
        &mut self,
        [operator, package, delegated]: [&EffectGrants; 3],
        channel: Option<&mut dyn Channel>,
        run: impl FnOnce(&mut EffectBindings<'_>) -> Result<T, ExecutionFailure>,
    ) -> Outcome<T> {
        self.check_running()?;
        let mut trace = self.trace.take();
        let tick = self.tick;
        let task = self.task;
        let mut provider = WorldProvider(self, task, channel);
        let mut bindings = EffectBindings::new(&mut provider, operator, package, delegated);
        if let Some(trace) = &mut trace {
            bindings = bindings.with_trace(trace).at_virtual_tick(tick);
        }
        let result = run(&mut bindings);
        self.trace = trace;
        // A world limit is distinct from an application ResourceLimit failure.
        self.check_running()?;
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
        self.files.bytes(path)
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
        let invalid = |message| ExecutionFailure::new(FailureClass::Precondition, "timer", message);
        let delay = u64::try_from(delay_ns).map_err(|_| invalid("negative timer delay"))?;
        let tick = self
            .tick
            .checked_add(delay)
            .ok_or_else(|| invalid("timer deadline overflow"))?;
        let ordinal = self.timer_ordinals.get(&source).copied().unwrap_or(0);
        let next = ordinal
            .checked_add(1)
            .ok_or_else(|| invalid("timer ordinal overflow"))?;
        self.charge_events(1)?;
        let timer = Timer {
            tick,
            source,
            ordinal,
            task: self.task,
        };
        self.timer_ordinals.insert(source, next);
        let enqueue = self.trace.as_mut().and_then(|trace| {
            trace.record(Clock::VirtualNanoseconds(self.tick), Kind::TimerEnqueued)
        });
        self.timers.insert(timer, enqueue);
        Ok(timer)
    }

    /// When no work is runnable, jump to the next pending tick and admit
    /// its entire timer batch in stable order. Budget rejection is atomic.
    pub fn advance_to_next_timer(&mut self) -> Outcome<Vec<Timer>> {
        self.check_running()?;
        let Some((first, _)) = self.timers.first_key_value() else {
            return Ok(Vec::new());
        };
        let tick = first.tick;
        if tick > self.budgets.horizon {
            return Err(self.exhaust(Limit::Horizon {
                next: tick,
                permitted: self.budgets.horizon,
            }));
        }
        let batch: Vec<_> = self
            .timers
            .keys()
            .copied()
            .take_while(|t| t.tick == tick)
            .collect();
        self.charge_events(batch.len())?;
        self.tick = tick;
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
        self.events += count;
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

impl WorldProvider<'_, '_> {
    fn dispatch_io<T>(
        &mut self,
        operation: Operation,
        attempts: Option<&mut Attempts<'_>>,
        apply: impl FnOnce(&mut World) -> Result<T, ProviderError>,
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
        let attempt = || match fault {
            Some((_, error)) => Err(error.into()),
            None => apply(world),
        };
        let result = match attempts {
            Some(attempts) => attempts.io(
                attempt,
                !matches!(
                    key.1,
                    Operation::ReadText(_)
                        | Operation::Stdin
                        | Operation::Arguments
                        | Operation::Environment(_)
                ),
            ),
            None => attempt(),
        };
        let outcome = match &result {
            Ok(_) => OperationOutcome::Ok,
            Err(ProviderError::Modeled(error)) => OperationOutcome::IoError(*error),
            Err(ProviderError::Abort(error)) => OperationOutcome::Aborted(error.class),
        };
        world.record_operation(
            key.0,
            key.1,
            outcome,
            fault.map(|(occurrence, _)| occurrence),
        )?;
        result
    }
}

fn interpreter_stop(stop: Stop) -> ExecutionFailure {
    match stop {
        Stop::Inconclusive(limit) => ExecutionFailure::new(
            FailureClass::ResourceLimit,
            "simulation",
            format!("simulation budget exhausted: {limit:?}"),
        ),
        Stop::Failed(failure) => failure,
    }
}

impl EffectProvider for WorldProvider<'_, '_> {
    fn supports(&self, capability: Capability) -> bool {
        let version = match capability {
            Capability::ReadText | Capability::WriteText | Capability::Rename => {
                return self.0.providers.contains(&ProviderVersion::TextFilesV1)
                    || self.0.providers.contains(&ProviderVersion::FilesV1);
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
            Capability::Stdin => ProviderVersion::ProcessV1,
            Capability::ReadFile
            | Capability::MonotonicClock
            | Capability::Timer
            | Capability::ReplaceFileAtomic => return false,
        };
        self.0.providers.contains(&version)
    }

    fn before_step(&mut self) -> Result<(), ExecutionFailure> {
        self.0.charge_fuel().map_err(interpreter_stop)
    }

    fn requires_source_steps(&self) -> bool {
        true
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
            world.files.replace(path, text.as_bytes().to_owned());
            Ok(())
        })
    }

    fn read_bounded_with_attempts(
        &mut self,
        path: &std::ffi::OsStr,
        request: ReadRequest,
        attempts: Option<&mut Attempts<'_>>,
    ) -> Result<ReadOutput, ProviderError> {
        let key = path.to_str().ok_or(IoError::InvalidText)?;
        self.dispatch_io(Operation::ReadText(key.into()), attempts, |world| {
            let mut source = world.files.bytes(key).ok_or(IoError::NotFound)?;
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
            |world| Ok(world.files.rename(source, destination)?),
        )
    }
}
