//! Per-run state for the typed scalar interpreter and virtual-time harness.
//! Identical configuration, inputs and harness calls give identical modeled
//! state and choices. No application effect is forwarded to the host.

use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsString,
    num::{NonZeroU32, NonZeroUsize},
};

use crate::{
    ExecutionFailure, FailureClass,
    abi::providers::WallImport,
    modules::{
        Capability, EffectBindings, EffectGrants, EffectProvider, IoError, Linked, OrderedPlan,
        ProviderError, Timestamp, VirtualProvider,
    },
    observe::effects::{Attempts, Clock, EffectTrace, Kind},
    random::{Distribution, Key, RandomError, SimulationStreams},
};

/// Compile using only the supported interpreter; never select a native backend.
pub fn compile(linked: &Linked) -> Result<OrderedPlan<'_>, ExecutionFailure> {
    linked.simulation_plan()
}

/// Versioned models for the application's effect dispatch. The text file
/// model uses exact keys and immediate replacement, with no handles.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ProviderVersion {
    TextFilesV1,
    StdoutV1,
    RandomSystemV1,
    VirtualWallV1,
    ArgumentsV1,
    EnvironmentV1,
    StderrV1,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Budgets {
    /// One unit per evaluated scalar instruction, including pure instructions.
    pub fuel: usize,
    /// One unit per dispatched effect, timer insertion, timer delivery,
    /// wall correction or requested choice.
    pub events: usize,
    /// Furthest permitted monotonic tick in nanoseconds, inclusive.
    pub horizon: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChoiceStream {
    Scheduler,
    Faults,
    Application,
}

/// Stable identity used by a fault selector. Today only the root task runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct TaskId(pub u64);

impl TaskId {
    pub const ROOT: Self = Self(0);
}

/// A dispatched operation together with its exact modeled resource keys.
/// Payloads such as contents, printed text and seed values are not recorded.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Operation {
    ReadText(String),
    WriteText(String),
    Rename { source: String, destination: String },
    Stdout,
    Stderr,
    Arguments,
    Environment(String),
    SystemSeed,
    WallNow,
}

/// Override one admitted I/O request with an expected operation error.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FaultRule {
    pub task: TaskId,
    pub operation: Operation,
    /// One-based among requests for this operation and task since arming.
    pub occurrence: NonZeroUsize,
    pub error: IoError,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OperationOutcome {
    Ok,
    IoError(IoError),
    RandomError(RandomError),
    Aborted(FailureClass),
}

/// A completed operation boundary, retained even if an invariant then fails.
#[derive(Clone, Debug, PartialEq, Eq)]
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

#[derive(Default)]
struct FaultSchedule {
    seen: usize,
    rules: BTreeMap<NonZeroUsize, IoError>,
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
    virtual_provider: VirtualProvider,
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
        let mut virtual_provider = config.files.into_iter().fold(
            VirtualProvider::default().with_args(config.args.iter().map(OsString::from).collect()),
            |provider, (path, text)| provider.with_file(path, text),
        );
        for (name, value) in &config.environment {
            virtual_provider = virtual_provider.with_env(name, value);
        }
        if config.providers.contains(&ProviderVersion::RandomSystemV1) {
            virtual_provider = virtual_provider.with_seed_provider(streams.seed_provider());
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
            virtual_provider,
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
            match (&rule.operation, rule.error) {
                (Operation::ReadText(_) | Operation::Rename { .. }, IoError::NotFound)
                | (Operation::Stdout | Operation::Stderr, IoError::BrokenPipe)
                | (
                    Operation::ReadText(_)
                    | Operation::WriteText(_)
                    | Operation::Rename { .. }
                    | Operation::Stdout
                    | Operation::Stderr,
                    IoError::Unavailable,
                ) => {}
                _ => return Err(invalid("unsupported fault for the modeled operation").into()),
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

    pub fn run(
        &mut self,
        plan: &OrderedPlan<'_>,
        raw: &str,
        inspect: bool,
        operator: &EffectGrants,
        package: &EffectGrants,
        delegated: &EffectGrants,
    ) -> Outcome<(String, Vec<String>)> {
        self.check_running()?;
        let mut trace = self.trace.take();
        let tick = self.tick;
        let mut provider = WorldProvider(self, TaskId::ROOT);
        let mut bindings = EffectBindings::new(&mut provider, operator, package, delegated);
        if let Some(trace) = &mut trace {
            bindings = bindings.with_trace(trace).at_virtual_tick(tick);
        }
        let result = plan.run_entry(raw, inspect, &mut bindings);
        self.trace = trace;
        // The typed limit came from this world, not from an application's
        // independent ResourceLimit failure or its returned I/O error.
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
        let mut provider = WorldProvider(self, TaskId::ROOT);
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
        self.virtual_provider.file(path)
    }

    pub fn stdout(&self) -> &str {
        self.virtual_provider.stdout()
    }

    pub fn stderr(&self) -> &str {
        self.virtual_provider.stderr()
    }

    pub fn now(&self) -> u64 {
        self.tick
    }

    pub fn wall_now(&self) -> i128 {
        self.wall_at_zero + i128::from(self.tick)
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

    fn record_operation(
        &mut self,
        task: TaskId,
        operation: Operation,
        outcome: OperationOutcome,
        fault: Option<NonZeroUsize>,
    ) -> Result<(), ExecutionFailure> {
        self.transitions.push(Transition {
            event: self.events,
            tick: self.tick,
            task,
            operation,
            outcome,
            fault,
        });
        let transition = self.transitions.last().expect("just recorded an operation");
        for invariant in &self.invariants {
            if let Err(detail) = (invariant.check)(self, transition) {
                let violation = Violation {
                    name: invariant.name.clone(),
                    event: transition.event,
                    detail,
                };
                let failure = violation.failure();
                self.violation = Some(violation);
                return Err(failure);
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
struct WorldProvider<'a>(&'a mut World, TaskId);

impl WorldProvider<'_> {
    fn dispatch_io<T>(
        &mut self,
        operation: Operation,
        attempts: Option<&mut Attempts<'_>>,
        apply: impl FnOnce(&mut VirtualProvider) -> Result<T, ProviderError>,
    ) -> Result<T, ProviderError> {
        let Self(world, task) = self;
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
            None => apply(&mut world.virtual_provider),
        };
        let result = match attempts {
            Some(attempts) => attempts.io(
                attempt,
                !matches!(
                    key.1,
                    Operation::ReadText(_) | Operation::Arguments | Operation::Environment(_)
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

impl EffectProvider for WorldProvider<'_> {
    fn supports(&self, capability: Capability) -> bool {
        let version = match capability {
            Capability::ReadText | Capability::WriteText | Capability::Rename => {
                ProviderVersion::TextFilesV1
            }
            // Simulation never delegates secure entropy to the host.
            Capability::CryptoEntropy => return false,
            Capability::Stdout => ProviderVersion::StdoutV1,
            Capability::Stderr => ProviderVersion::StderrV1,
            Capability::Arguments => ProviderVersion::ArgumentsV1,
            Capability::Environment => ProviderVersion::EnvironmentV1,
            Capability::RandomSystem => ProviderVersion::RandomSystemV1,
            Capability::WallClock => ProviderVersion::VirtualWallV1,
            Capability::ReadFile | Capability::MonotonicClock | Capability::Timer => return false,
        };
        self.0.providers.contains(&version)
    }

    fn before_step(&mut self) -> Result<(), ExecutionFailure> {
        self.0.charge_fuel().map_err(interpreter_stop)
    }

    fn requires_source_steps(&self) -> bool {
        true
    }

    fn wall_now(&mut self) -> Result<Timestamp, ProviderError> {
        let Self(world, task) = self;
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
            Some(attempts) => attempts.seed(|| self.0.virtual_provider.system_seed()),
            None => self.0.virtual_provider.system_seed(),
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
        self.dispatch_io(Operation::ReadText(path.into()), attempts, |provider| {
            provider.read_text(path)
        })
    }

    fn write_text_with_attempts(
        &mut self,
        path: &str,
        text: &str,
        attempts: Option<&mut Attempts<'_>>,
    ) -> Result<(), ProviderError> {
        self.dispatch_io(Operation::WriteText(path.into()), attempts, |provider| {
            provider.write_text(path, text)
        })
    }

    fn print_with_attempts(
        &mut self,
        text: &str,
        attempts: Option<&mut Attempts<'_>>,
    ) -> Result<(), ProviderError> {
        self.dispatch_io(Operation::Stdout, attempts, |provider| provider.print(text))
    }

    fn print_error_with_attempts(
        &mut self,
        text: &str,
        attempts: Option<&mut Attempts<'_>>,
    ) -> Result<(), ProviderError> {
        self.dispatch_io(Operation::Stderr, attempts, |provider| {
            provider.print_error(text)
        })
    }

    fn args_with_attempts(
        &mut self,
        attempts: Option<&mut Attempts<'_>>,
    ) -> Result<Vec<OsString>, ProviderError> {
        self.dispatch_io(Operation::Arguments, attempts, EffectProvider::args)
    }

    fn env_with_attempts(
        &mut self,
        name: &str,
        attempts: Option<&mut Attempts<'_>>,
    ) -> Result<Option<OsString>, ProviderError> {
        self.dispatch_io(Operation::Environment(name.into()), attempts, |provider| {
            provider.env(name)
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
            |provider| provider.rename(source, destination),
        )
    }
}
