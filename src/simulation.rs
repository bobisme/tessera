//! Per-run state for the typed scalar interpreter and virtual-time harness.
//! Identical configuration, inputs and harness calls give identical modeled
//! state and choices. No application effect is forwarded to the host.

use std::{
    collections::{BTreeMap, BTreeSet},
    num::NonZeroU32,
};

use crate::{
    ExecutionFailure, FailureClass,
    modules::{
        Capability, EffectBindings, EffectGrants, EffectProvider, Linked, OrderedPlan,
        ProviderError, VirtualProvider,
    },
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

/// Owns all state for one simulated run. The harness controls when timers
/// may advance; the interpreter currently executes a synchronous entry.
pub struct World {
    providers: BTreeSet<ProviderVersion>,
    virtual_provider: VirtualProvider,
    args: Vec<String>,
    environment: BTreeMap<String, String>,
    tick: u64,
    wall_at_zero: i128,
    timers: BTreeSet<Timer>,
    timer_ordinals: BTreeMap<u64, u64>,
    streams: SimulationStreams,
    budgets: Budgets,
    fuel: usize,
    events: usize,
    limit: Option<Limit>,
}

impl World {
    pub fn new(config: Config) -> Self {
        let streams = SimulationStreams::new(&Key::new(config.seed));
        let mut virtual_provider = config
            .files
            .into_iter()
            .fold(VirtualProvider::default(), |provider, (path, text)| {
                provider.with_file(path, text)
            });
        if config.providers.contains(&ProviderVersion::RandomSystemV1) {
            virtual_provider = virtual_provider.with_seed_provider(streams.seed_provider());
        }
        Self {
            providers: config.providers,
            virtual_provider,
            args: config.args,
            environment: config.environment,
            tick: 0,
            wall_at_zero: i128::from(config.epoch),
            timers: BTreeSet::new(),
            timer_ordinals: BTreeMap::new(),
            streams,
            budgets: config.budgets,
            fuel: 0,
            events: 0,
            limit: None,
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
        self.check_limit()?;
        let mut provider = WorldProvider(self);
        let mut bindings = EffectBindings::new(&mut provider, operator, package, delegated);
        let result = plan.run_entry(raw, inspect, &mut bindings);
        // The typed limit came from this world, not from an application's
        // independent ResourceLimit failure or its returned I/O error.
        self.check_limit()?;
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
        self.check_limit()?;
        let mut provider = WorldProvider(self);
        let result = EffectBindings::new(&mut provider, operator, package, delegated).system_seed();
        self.check_limit()?;
        result.map_err(Stop::Failed)
    }

    pub fn providers(&self) -> &BTreeSet<ProviderVersion> {
        &self.providers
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
        self.check_limit()?;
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
        self.timers.insert(timer);
        Ok(timer)
    }

    /// When no work is runnable, jump to the next pending tick and admit
    /// its entire timer batch in stable order. Budget rejection is atomic.
    pub fn advance_to_next_timer(&mut self) -> Outcome<Vec<Timer>> {
        self.check_limit()?;
        let Some(first) = self.timers.first() else {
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
            .iter()
            .copied()
            .take_while(|t| t.tick == tick)
            .collect();
        self.charge_events(batch.len())?;
        self.tick = tick;
        for timer in &batch {
            self.timers.remove(timer);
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

    fn check_limit(&self) -> Outcome<()> {
        self.limit
            .map_or(Ok(()), |limit| Err(Stop::Inconclusive(limit)))
    }

    fn exhaust(&mut self, limit: Limit) -> Stop {
        self.limit = Some(limit);
        Stop::Inconclusive(limit)
    }

    fn charge_events(&mut self, count: usize) -> Outcome<()> {
        self.check_limit()?;
        if count > self.budgets.events - self.events {
            return Err(self.exhaust(Limit::Events {
                permitted: self.budgets.events,
            }));
        }
        self.events += count;
        Ok(())
    }

    fn charge_fuel(&mut self) -> Outcome<()> {
        self.check_limit()?;
        if self.fuel == self.budgets.fuel {
            return Err(self.exhaust(Limit::Fuel {
                permitted: self.budgets.fuel,
            }));
        }
        self.fuel += 1;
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
struct WorldProvider<'a>(&'a mut World);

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
            Capability::Stdout => ProviderVersion::StdoutV1,
            Capability::RandomSystem => ProviderVersion::RandomSystemV1,
        };
        self.0.providers.contains(&version)
    }

    fn before_step(&mut self) -> Result<(), ExecutionFailure> {
        self.0.charge_fuel().map_err(interpreter_stop)
    }

    fn requires_source_steps(&self) -> bool {
        true
    }

    fn system_seed(&mut self) -> Result<Result<u64, RandomError>, ExecutionFailure> {
        self.0.charge_events(1).map_err(interpreter_stop)?;
        self.0.virtual_provider.system_seed()
    }

    fn read_text(&mut self, path: &str) -> Result<String, ProviderError> {
        self.0.charge_events(1).map_err(interpreter_stop)?;
        self.0.virtual_provider.read_text(path)
    }

    fn write_text(&mut self, path: &str, text: &str) -> Result<(), ProviderError> {
        self.0.charge_events(1).map_err(interpreter_stop)?;
        self.0.virtual_provider.write_text(path, text)
    }

    fn print(&mut self, text: &str) -> Result<(), ProviderError> {
        self.0.charge_events(1).map_err(interpreter_stop)?;
        self.0.virtual_provider.print(text)
    }

    fn rename(&mut self, source: &str, destination: &str) -> Result<(), ProviderError> {
        self.0.charge_events(1).map_err(interpreter_stop)?;
        self.0.virtual_provider.rename(source, destination)
    }
}
