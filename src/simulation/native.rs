//! Native scenarios use the ordered entry interpreter with a fresh virtual
//! world per trial. Trial coordinates are independent: changing one axis
//! does not reseed another or consume application choices.

use super::*;
use crate::modules::Project;
use serde_json::Value;
use std::path::Path;

mod fault_coverage;
mod interrupt;
mod parse;
pub mod vocabulary;
pub use fault_coverage::{
    FaultCoverage, FaultHit, FaultObservation, FaultProposal, FaultSuggestions, FaultWitness,
    RecoveryEvidence, ReplacementCoverage, ReplacementObservation,
};

pub use interrupt::InterruptionReport;

const DEFAULT_BUDGETS: Budgets = Budgets {
    fuel: 100_000,
    events: 1_024,
    horizon: 60_000_000_000,
};
const MAX_TRIALS: usize = 256;

#[derive(Debug, Clone, Copy)]
pub enum Axis<T> {
    First(NonZeroUsize),
    Exact(T),
}

impl<T> Default for Axis<T> {
    fn default() -> Self {
        Self::First(NonZeroUsize::MIN)
    }
}

/// Whether to disturb the runs of a scenario, one event at a time.
#[derive(Debug, Default, Clone, Copy)]
pub enum Interrupt {
    #[default]
    Never,
    /// Try every interruption, up to `limit` runs per case. With `pairs`,
    /// interrupt each run that cancelled a task once more.
    Each { limit: NonZeroUsize, pairs: bool },
    /// One interruption, and one at a later event.
    Exact(Interruption, Option<Interruption>),
}

#[derive(Debug, Default, Clone, Copy)]
pub struct Exploration {
    pub seeds: Axis<u64>,
    pub faults: Axis<u64>,
    pub schedules: Axis<usize>,
    pub interrupt: Interrupt,
}

#[derive(Serialize)]
pub struct Report {
    pub schema: u32,
    pub source_id: String,
    pub cases: Vec<CaseReport>,
}

#[derive(Serialize)]
pub struct CaseReport {
    pub name: String,
    pub line: usize,
    pub models: BTreeSet<ProviderVersion>,
    pub budgets: Budgets,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub atomic_rename: Option<AtomicRename>,
    pub trials: Vec<Trial>,
    pub fault_coverage: Vec<FaultCoverage>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub replacement_coverage: Vec<ReplacementCoverage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fault_suggestions: Option<FaultSuggestions>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub interruptions: Option<InterruptionReport>,
}

#[derive(Serialize)]
pub struct Trial {
    pub seed: u64,
    pub fault_mask: u64,
    pub schedule: usize,
    pub schedule_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub interruption: Option<Interruption>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub second_interruption: Option<Interruption>,
    /// Tasks cancelled in an interrupted run.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub cancelled: Vec<CancelledTask>,
    pub fuel: usize,
    pub events: usize,
    pub tick: u64,
    pub transitions: Vec<Transition>,
    pub armed_faults: Vec<FaultObservation>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub armed_replacements: Vec<ReplacementObservation>,
    #[serde(flatten)]
    pub outcome: Verdict,
}

#[derive(PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Verdict {
    Passed,
    Failed { failure: ExecutionFailure },
    Inconclusive { limit: Limit },
    Crashed { injection: CrashInjection },
}

struct Case {
    name: String,
    line: usize,
    config: Config,
    grants: EffectGrants,
    faults: Vec<ScriptedFault>,
    replacements: Vec<ScriptedReplacement>,
    schedules: Vec<Schedule>,
    assertions: Vec<Assertion>,
    properties: Vec<Property>,
    invariants: Vec<StateAssertion>,
}

struct ScriptedFault {
    rule: FaultRule,
    optional_bit: Option<u32>,
}

struct ScriptedReplacement {
    rule: ReplacementFault,
    optional_bit: Option<u32>,
}

struct Schedule {
    name: String,
    actions: Vec<Action>,
}

enum Action {
    Entry {
        line: usize,
        binding: String,
        args: Vec<Value>,
    },
    Timer {
        source: u64,
        delay: i64,
    },
    Advance,
    CorrectWall(i64),
    Restart,
    PowerLoss,
    SyncDirectory,
    OpenTruncate {
        binding: String,
        path: String,
    },
    WriteHandle {
        binding: String,
        handle: String,
        bytes: Vec<u8>,
    },
    PrefixWrite {
        binding: String,
        handle: String,
        bytes: Vec<u8>,
        limit: usize,
        buffered: bool,
    },
    FlushHandle {
        binding: String,
        handle: String,
    },
    SyncFile {
        binding: String,
        handle: String,
    },
    CloseHandle {
        binding: String,
        handle: String,
    },
    Acknowledge(String),
}

impl Action {
    fn binding(&self) -> Option<&str> {
        match self {
            Self::Entry { binding, .. }
            | Self::OpenTruncate { binding, .. }
            | Self::WriteHandle { binding, .. }
            | Self::PrefixWrite { binding, .. }
            | Self::FlushHandle { binding, .. }
            | Self::SyncFile { binding, .. }
            | Self::CloseHandle { binding, .. } => Some(binding),
            _ => None,
        }
    }
}

struct Assertion {
    line: usize,
    check: Check,
}

enum Check {
    State(StateCheck),
    Output {
        binding: String,
        expected: String,
    },
    Result {
        binding: String,
        expected: Result<(), Option<String>>,
    },
    Crashed(String),
}

/// `check function(arguments)`: a Tessera function that must return true.
struct Property {
    line: usize,
    function: String,
    arguments: Vec<Argument>,
}

enum Argument {
    /// The rendered result of a run binding, or None if the call failed.
    Output(String),
    File(String),
    Stdout,
    Stderr,
    Now,
}

/// The compiled application and the functions that its checks call.
struct Programs<'a> {
    main: OrderedPlan<'a>,
    checks: BTreeMap<&'a str, OrderedPlan<'a>>,
}

/// The coordinates of one trial.
#[derive(Clone, Copy)]
struct At {
    seed: u64,
    fault_mask: u64,
    schedule: usize,
    interruptions: [Option<Interruption>; 2],
}

#[derive(Clone)]
struct StateAssertion {
    line: usize,
    after: Option<Operation>,
    check: StateCheck,
}

#[derive(Clone)]
enum StateCheck {
    File {
        path: String,
        expected: Option<String>,
    },
    DurableFile {
        path: String,
        expected: Option<String>,
    },
    Stdout(String),
    Stderr(String),
    Now(u64),
    WallNow(i64),
    Task(u64),
    Acknowledgment {
        label: String,
        expected: String,
    },
}

impl StateCheck {
    fn passes(&self, world: &World) -> bool {
        match self {
            Self::File { path, expected } => world.file(path) == expected.as_deref(),
            Self::DurableFile { path, expected } => {
                world.durable_file_bytes(path) == expected.as_deref().map(str::as_bytes)
            }
            Self::Stdout(expected) => world.stdout() == expected,
            Self::Stderr(expected) => world.stderr() == expected,
            Self::Now(expected) => world.now() == *expected,
            Self::WallNow(expected) => world.wall_now() == i128::from(*expected),
            Self::Task(expected) => world.task().0 == *expected,
            Self::Acknowledgment { label, expected } => world
                .acknowledgments()
                .iter()
                .rev()
                .find(|ack| &ack.label == label)
                .is_some_and(|ack| match ack.result {
                    Ok(()) => expected == "Ok",
                    Err(error) => expected == &error.to_string(),
                }),
        }
    }
}

struct Coordinates {
    seeds: Vec<u64>,
    faults: Vec<u64>,
    schedules: Vec<usize>,
}

impl Exploration {
    fn coordinates(self, case: &Case) -> Result<Coordinates, String> {
        let invalid = |detail| format!("simulation {:?}: {detail}", case.name);
        let seeds = match self.seeds {
            Axis::Exact(seed) => vec![seed],
            Axis::First(count) if count.get() <= MAX_TRIALS => (0..count.get())
                .map(|offset| {
                    case.config
                        .seed
                        .checked_add(offset as u64)
                        .ok_or_else(|| invalid("seed range overflows u64"))
                })
                .collect::<Result<Vec<_>, _>>()?,
            Axis::First(_) => return Err(invalid("exploration exceeds 256 trials per case")),
        };
        let masks = 1u64
            << case
                .faults
                .iter()
                .map(|fault| fault.optional_bit)
                .chain(case.replacements.iter().map(|rule| rule.optional_bit))
                .flatten()
                .count();
        let faults = match self.faults {
            Axis::Exact(mask) if mask < masks => vec![mask],
            Axis::Exact(_) => {
                return Err(invalid("fault mask refers to an undeclared optional fault"));
            }
            Axis::First(count) => {
                (0..(count.get().min(MAX_TRIALS + 1) as u64).min(masks)).collect()
            }
        };
        let schedules = match self.schedules {
            Axis::Exact(schedule) if schedule < case.schedules.len() => vec![schedule],
            Axis::Exact(_) => return Err(invalid("schedule index is out of range")),
            Axis::First(count) => (0..count.get().min(case.schedules.len())).collect(),
        };
        if schedules.len() > MAX_TRIALS / seeds.len() / faults.len() {
            return Err(invalid("exploration exceeds 256 trials per case"));
        }
        Ok(Coordinates {
            seeds,
            faults,
            schedules,
        })
    }
}

/// Discover scenarios in the selected entry source without running the app.
pub fn list(path: &Path) -> Result<Vec<String>, String> {
    Ok(load(path)?.1.into_iter().map(|case| case.name).collect())
}

/// The errors in the scenarios of a file that `check` can see without running
/// one: their directives, and if the file is the entry of `program`, the calls
/// of its functions.
pub fn check(file: &Path, source: &str, program: Option<&Project>) -> Vec<String> {
    let (cases, mut errors) = parse::all(file, source);
    let program = program.filter(|project| project.workspace.entry == file);
    let (Some(project), Some(first)) = (program, cases.first()) else {
        return errors;
    };
    let mut at = |line: usize, error: &dyn std::fmt::Display| {
        let error = error.to_string();
        let error = match crate::modules::errors::place(&error) {
            Some(_) => error,
            None => format!("{}:{line}: {error}", file.display()),
        };
        if !errors.contains(&error) {
            errors.push(error);
        }
    };
    let accepts = |plan: &OrderedPlan<'_>, args: &[Value]| {
        let accepted = plan.scalar_plan().accepts_json(args);
        accepted.map_err(|failure| failure.message.clone())
    };
    let linked = project.link_entry(None, false);
    match linked.as_ref().map(compile) {
        Err(error) => at(first.line, error),
        Ok(Err(failure)) => at(first.line, &failure),
        Ok(Ok(main)) => {
            let runs = cases.iter().flat_map(|case| &case.schedules);
            for action in runs.flat_map(|schedule| &schedule.actions) {
                if let Action::Entry { line, args, .. } = action
                    && let Err(error) = accepts(&main, args)
                {
                    at(*line, &format!("main: {error}"));
                }
            }
        }
    }
    let mut checks = BTreeMap::new();
    for property in cases.iter().flat_map(|case| &case.properties) {
        let name = &property.function;
        if project.entry_definition(Some(name)).is_none() {
            let missing = format!("check {name}: no function '{name}' in this file");
            at(property.line, &missing);
            continue;
        }
        let linked = checks
            .entry(name)
            .or_insert_with(|| project.link_entry(Some(name), false));
        let plan = match linked.as_ref().map(compile) {
            Err(error) => {
                at(property.line, &format!("check {name}: {error}"));
                continue;
            }
            Ok(Err(failure)) => {
                at(property.line, &failure);
                continue;
            }
            Ok(Ok(plan)) => plan,
        };
        let some = serde_json::json!({ "some": "" });
        let given = property.arguments.iter().map(|argument| match argument {
            Argument::Output(_) | Argument::File(_) => some.clone(),
            Argument::Stdout | Argument::Stderr => "".into(),
            Argument::Now => 0.into(),
        });
        if let Err(error) = accepts(&plan, &given.collect::<Vec<_>>()) {
            at(property.line, &format!("check {name}: {error}"));
        } else if !plan.scalar_plan().returns_bool() {
            at(property.line, &format!("check {name} must return Bool"));
        }
    }
    errors
}

pub fn has_cases(source: &str) -> bool {
    crate::modules::simulation_regions(source).next().is_some()
}

/// Parse all scenarios and compile the selected application once before
/// running any trial. No file outside the virtual world is used at runtime.
pub fn run(path: &Path, only: Option<&str>, exploration: Exploration) -> Result<Report, String> {
    run_cases(path, only, exploration, false, true)
}

/// Run a review fixture's explicitly selected module with virtual providers.
/// Like `run`, this compiles only a typed scalar `main`. The fixture need not
/// be the package's deployment entry.
pub fn run_review_module(path: &Path, exploration: Exploration) -> Result<Report, String> {
    run_cases(path, None, exploration, false, false)
}

/// Execute the baseline and bounded, review-only trials in fresh virtual worlds.
pub fn run_with_fault_suggestions(
    path: &Path,
    only: Option<&str>,
    exploration: Exploration,
) -> Result<Report, String> {
    run_cases(path, only, exploration, true, true)
}

fn run_cases(
    path: &Path,
    only: Option<&str>,
    exploration: Exploration,
    suggest_faults: bool,
    package_entry: bool,
) -> Result<Report, String> {
    let (project, mut cases) = load(path)?;
    if let Some(name) = only {
        cases.retain(|case| case.name == name);
    }
    if cases.is_empty() {
        return Err("no matching native simulation case".into());
    }
    let coordinates = cases
        .iter()
        .map(|case| exploration.coordinates(case))
        .collect::<Result<Vec<_>, _>>()?;
    if let (Interrupt::Exact(..), true) = (exploration.interrupt, cases.len() > 1) {
        return Err("--delay and --fail repeat one scenario; select it with --only".into());
    }
    if !matches!(exploration.interrupt, Interrupt::Never)
        && cases.iter().all(|case| case.properties.is_empty())
    {
        return Err(
            "interrupted runs need a 'check function(...)' line in expect, because \
             other assertions describe only the undisturbed run"
                .into(),
        );
    }
    let linked = project.link_entry(None, package_entry)?;
    let names: BTreeSet<_> = cases
        .iter()
        .flat_map(|case| &case.properties)
        .map(|property| property.function.clone())
        .collect();
    let checks = names
        .iter()
        .map(|name| Ok((name.as_str(), project.link_entry(Some(name), false)?)))
        .collect::<Result<Vec<_>, String>>()?;
    let compile = |linked| compile(linked).map_err(|failure| failure.to_string());
    let programs = Programs {
        main: compile(&linked)?,
        checks: checks
            .iter()
            .map(|(name, linked)| Ok((*name, compile(linked)?)))
            .collect::<Result<_, String>>()?,
    };
    let cases = cases
        .into_iter()
        .zip(coordinates)
        .map(|(case, coordinates)| {
            case.explore(
                &programs,
                coordinates,
                suggest_faults,
                exploration.interrupt,
            )
        })
        .collect();
    Ok(Report {
        schema: 1,
        source_id: project.source_snapshot().to_hex().to_string(),
        cases,
    })
}

pub(crate) enum RestrictedCaseError {
    Invalid,
    SecretDependent,
}

/// Verify a standalone proposal in memory, using embedded imports and the
/// same parser and fresh-world trial driver as `tessera sim`.
pub(crate) fn run_restricted(source: &str, only: &str) -> Result<Trial, RestrictedCaseError> {
    use RestrictedCaseError::{Invalid, SecretDependent};

    let project = Project::from_restricted_source(source.to_owned()).map_err(|_| Invalid)?;
    let case = parse::cases(&project.workspace.entry, source)
        .map_err(|_| Invalid)?
        .into_iter()
        .find(|case| case.name == only && case.properties.is_empty())
        .ok_or(Invalid)?;
    let linked = project.link_entry(None, true).map_err(|_| Invalid)?;
    let plan = compile(&linked).map_err(|_| Invalid)?;
    if plan.scalar_plan().has_secret_data() {
        return Err(SecretDependent);
    }
    let programs = Programs {
        main: plan,
        checks: BTreeMap::new(),
    };
    let at = At {
        seed: case.config.seed,
        fault_mask: 0,
        schedule: 0,
        interruptions: [None; 2],
    };
    Ok(case.run_trial(&programs, at, None).0)
}

fn load(path: &Path) -> Result<(Project, Vec<Case>), String> {
    let project = Project::load_with_sources(path, None, true)?;
    let file = &project.workspace.entry;
    let source = project
        .loaded_sources
        .as_ref()
        .and_then(|sources| sources.get(file))
        .ok_or_else(|| format!("{}: no simulation source", file.display()))?;
    let cases = parse::cases(file, source)?;
    Ok((project, cases))
}

impl Case {
    fn explore(
        self,
        programs: &Programs<'_>,
        coordinates: Coordinates,
        suggest_faults: bool,
        interrupt: Interrupt,
    ) -> CaseReport {
        let exact = match interrupt {
            Interrupt::Exact(first, second) => [Some(first), second],
            _ => [None; 2],
        };
        let mut sweep = match interrupt {
            Interrupt::Each { limit, pairs } => Some(InterruptionReport::new(
                limit.get(),
                pairs,
                !self.properties.is_empty(),
            )),
            _ => None,
        };
        let mut trials = Vec::new();
        for seed in coordinates.seeds {
            for &fault_mask in &coordinates.faults {
                for &schedule in &coordinates.schedules {
                    let at = At {
                        seed,
                        fault_mask,
                        schedule,
                        interruptions: exact,
                    };
                    let (trial, found) = self.run_trial(programs, at, None);
                    if let Some(sweep) = &mut sweep
                        && trial.outcome == Verdict::Passed
                    {
                        sweep.explore(&self, programs, at, &found);
                    }
                    trials.push(trial);
                }
            }
        }
        let fault_coverage = fault_coverage::summarize(&self.faults, &trials);
        let replacement_coverage =
            fault_coverage::summarize_replacements(&self.replacements, &trials);
        let fault_suggestions =
            suggest_faults.then(|| fault_coverage::suggest(&self, programs, &trials));
        let atomic_rename = self
            .config
            .providers
            .contains(&ProviderVersion::FilesV2)
            .then_some(self.config.atomic_rename);
        CaseReport {
            name: self.name,
            line: self.line,
            models: self.config.providers,
            budgets: self.config.budgets,
            atomic_rename,
            trials,
            fault_coverage,
            replacement_coverage,
            fault_suggestions,
            interruptions: sweep,
        }
    }

    fn run_trial(
        &self,
        programs: &Programs<'_>,
        at: At,
        added: Option<&FaultRule>,
    ) -> (Trial, Vec<Interruption>) {
        let At {
            seed,
            fault_mask,
            schedule,
            interruptions,
        } = at;
        let mut config = self.config.clone();
        config.seed = seed;
        let mut world = World::new(config);
        for interruption in interruptions.into_iter().flatten() {
            world.interrupt(interruption);
        }
        let rules = self
            .faults
            .iter()
            .filter(|fault| {
                fault
                    .optional_bit
                    .is_none_or(|bit| fault_mask & (1 << bit) != 0)
            })
            .map(|fault| &fault.rule)
            .chain(added);
        let replacements = self
            .replacements
            .iter()
            .filter(|rule| {
                rule.optional_bit
                    .is_none_or(|bit| fault_mask & (1 << bit) != 0)
            })
            .map(|rule| &rule.rule);
        let armed = world.arm_faults(rules.clone().cloned()).and_then(|()| {
            if self.replacements.is_empty() {
                return Ok(());
            }
            world.arm_replacement_faults(replacements.clone().cloned())
        });
        let (outcome, armed_faults, armed_replacements) = match armed {
            Ok(()) => {
                let result = self.exercise(programs, &mut world, &self.schedules[schedule]);
                (
                    result,
                    fault_coverage::observe(rules, &world.transitions),
                    fault_coverage::observe_replacements(replacements, &world.transitions),
                )
            }
            Err(stop) => (Err(stop), Vec::new(), Vec::new()),
        };
        let found = world.possible_interruptions();
        for task in &mut world.cancelled {
            task.site = task
                .site
                .take()
                .map(|site| programs.main.written_site(site));
        }
        let trial = Trial {
            seed,
            fault_mask,
            schedule,
            schedule_name: self.schedules[schedule].name.clone(),
            interruption: interruptions[0],
            second_interruption: interruptions[1],
            cancelled: match interruptions[0] {
                Some(_) => std::mem::take(&mut world.cancelled),
                None => Vec::new(),
            },
            fuel: world.fuel,
            events: world.events,
            tick: world.now(),
            transitions: world.transitions,
            armed_faults,
            armed_replacements,
            outcome: match outcome {
                Ok(()) => Verdict::Passed,
                Err(Stop::Failed(failure)) => Verdict::Failed { failure },
                Err(Stop::Inconclusive(limit)) => Verdict::Inconclusive { limit },
                Err(Stop::Crashed(injection)) => Verdict::Crashed { injection },
            },
        };
        (trial, found)
    }

    fn exercise(
        &self,
        programs: &Programs<'_>,
        world: &mut World,
        schedule: &Schedule,
    ) -> Outcome<()> {
        for invariant in &self.invariants {
            let invariant = invariant.clone();
            world.register_invariant(
                format!("line {}", invariant.line),
                move |world, transition| {
                    if invariant
                        .after
                        .as_ref()
                        .is_none_or(|op| op == &transition.operation)
                        && !invariant.check.passes(world)
                    {
                        return Err("transition assertion was false".into());
                    }
                    Ok(())
                },
            );
        }
        // An injected failure can end a call, which its checks then see.
        let failing = world
            .interruptions
            .iter()
            .any(|interruption| matches!(interruption, Interruption::Fail { .. }));
        let mut results = BTreeMap::new();
        let mut handles = BTreeMap::new();
        for action in &schedule.actions {
            match action {
                Action::Entry { binding, args, .. } => {
                    let result = match world.with_entry(
                        [&self.grants; 3],
                        None,
                        Default::default(),
                        |bindings| programs.main.run_simulation(args, bindings),
                    ) {
                        Ok(result) => Ok(result),
                        Err(Stop::Crashed(injection)) if self.assertions.iter().any(|assertion| {
                            matches!(&assertion.check, Check::Crashed(expected) if expected == binding)
                        }) => Err(Some(injection)),
                        Err(Stop::Failed(failure))
                            if failing
                                && !world.interruption_pending()
                                && world.violation.is_none()
                                && is_injected(&failure, world) =>
                        {
                            Err(None)
                        }
                        Err(stop) => return Err(stop),
                    };
                    results.insert(binding.as_str(), result);
                }
                Action::Timer { source, delay } => {
                    world.schedule_timer(*source, *delay)?;
                }
                Action::Advance => {
                    world.advance_to_next_timer()?;
                }
                Action::CorrectWall(timestamp) => world.correct_wall(*timestamp)?,
                Action::Restart => {
                    world.restart()?;
                }
                Action::PowerLoss => {
                    world.power_loss()?;
                }
                Action::SyncDirectory => {
                    world
                        .sync_directory()?
                        .expect("virtual directory sync is infallible");
                }
                Action::OpenTruncate { binding, path } => {
                    let opened = world.open_truncate(path, [&self.grants; 3])?;
                    let result = opened.as_ref().map(|_| ()).map_err(|&error| error);
                    if let Ok(handle) = opened {
                        handles.insert(binding.as_str(), handle);
                    }
                    results.insert(binding.as_str(), Ok(io_result(result)));
                }
                Action::WriteHandle {
                    binding,
                    handle,
                    bytes,
                } => {
                    let handle = opened_handle(&handles, handle)?;
                    let result = world.write_handle(handle, bytes)?;
                    results.insert(binding.as_str(), Ok(io_result(result)));
                }
                Action::PrefixWrite {
                    binding,
                    handle,
                    bytes,
                    limit,
                    buffered,
                } => {
                    let handle = opened_handle(&handles, handle)?;
                    let result = if *buffered {
                        world.buffer_write(handle, bytes, *limit)?
                    } else {
                        world.write_prefix(handle, bytes, *limit)?
                    };
                    let output = result.as_ref().ok().map(|count| format!("Ok({count})"));
                    let mut entry = io_result(result.map(|_| ()));
                    if let Some(output) = output {
                        entry.output = output;
                    }
                    results.insert(binding.as_str(), Ok(entry));
                }
                Action::FlushHandle { binding, handle } => {
                    let handle = opened_handle(&handles, handle)?;
                    results.insert(binding.as_str(), Ok(io_result(world.flush_handle(handle)?)));
                }
                Action::SyncFile { binding, handle } => {
                    let handle = opened_handle(&handles, handle)?;
                    results.insert(binding.as_str(), Ok(io_result(world.sync_file(handle)?)));
                }
                Action::CloseHandle { binding, handle } => {
                    let handle = opened_handle(&handles, handle)?;
                    let result = world.close_handle(handle)?;
                    results.insert(binding.as_str(), Ok(io_result(result)));
                }
                Action::Acknowledge(binding)
                    if failing && matches!(results.get(binding.as_str()), Some(Err(None))) => {}
                Action::Acknowledge(binding) => {
                    let result = match results[binding.as_str()]
                        .as_ref()
                        .ok()
                        .and_then(|entry| entry.result.as_ref())
                    {
                        Some(Ok(())) => Ok(()),
                        Some(Err(ReturnedError {
                            io: Some(error), ..
                        })) => Err(*error),
                        _ => {
                            return Err(ExecutionFailure::new(
                                FailureClass::Precondition,
                                "simulation.acknowledge",
                                "acknowledge requires an I/O result",
                            )
                            .into());
                        }
                    };
                    world.acknowledge(binding, result)?;
                }
            }
        }
        let mut verdicts = Vec::new();
        for property in &self.properties {
            let passed = property.holds(programs, world, &results)?;
            verdicts.push((property.line, passed, Some(&property.function)));
        }
        if world.interruption_pending() {
            return Err(ExecutionFailure::new(
                FailureClass::Precondition,
                "simulation.interrupt",
                "the run did not reach the interruption",
            )
            .into());
        }
        // The other assertions describe the undisturbed run.
        let exact = match &world.interruptions[..] {
            [] => &self.assertions,
            _ => &[][..],
        };
        for assertion in exact {
            let passed = match &assertion.check {
                Check::State(check) => check.passes(world),
                Check::Output { binding, expected } => results[binding.as_str()]
                    .as_ref()
                    .is_ok_and(|entry| &entry.output == expected),
                Check::Result { binding, expected } => {
                    match (
                        results[binding.as_str()]
                            .as_ref()
                            .ok()
                            .and_then(|entry| entry.result.as_ref()),
                        expected,
                    ) {
                        (Some(Ok(())), Ok(())) | (Some(Err(_)), Err(None)) => true,
                        (Some(Err(actual)), Err(Some(expected))) => &actual.display == expected,
                        _ => false,
                    }
                }
                Check::Crashed(binding) => results[binding.as_str()].is_err(),
            };
            verdicts.push((assertion.line, passed, None));
        }
        for (line, passed, function) in verdicts {
            let detail = match function {
                Some(function) => format!("check {function} was false"),
                None => "scenario assertion was false".into(),
            };
            if world.providers().contains(&ProviderVersion::ProcessV1) {
                world.expect(format!("line {line}"), |_| {
                    passed.then_some(()).ok_or(detail)
                })?;
            } else if !passed {
                return Err(ExecutionFailure::new(
                    FailureClass::Postcondition,
                    "simulation.expect",
                    format!("line {line}: {detail}"),
                )
                .into());
            }
        }
        Ok(())
    }
}

impl Property {
    fn holds(
        &self,
        programs: &Programs<'_>,
        world: &World,
        results: &BTreeMap<&str, Result<ApplicationResult, Option<CrashInjection>>>,
    ) -> Outcome<bool> {
        let arguments: Vec<_> = self
            .arguments
            .iter()
            .map(|argument| match argument {
                Argument::Output(binding) => match &results[binding.as_str()] {
                    Ok(entry) => serde_json::json!({ "some": entry.output }),
                    Err(_) => Value::Null,
                },
                Argument::File(path) => match world.file(path) {
                    Some(text) => serde_json::json!({ "some": text }),
                    None => Value::Null,
                },
                Argument::Stdout => serde_json::json!(world.stdout()),
                Argument::Stderr => serde_json::json!(world.stderr()),
                Argument::Now => serde_json::json!(world.now()),
            })
            .collect();
        let none = EffectGrants::default();
        let result = World::new(Config::new(0, DEFAULT_BUDGETS)).with_entry(
            [&none; 3],
            None,
            Default::default(),
            |bindings| programs.checks[self.function.as_str()].run_simulation(&arguments, bindings),
        );
        let detail = match result {
            Ok(entry) if entry.output == "⟨result: true⟩" => return Ok(true),
            Ok(entry) if entry.output == "⟨result: false⟩" => return Ok(false),
            Ok(_) => "must return Bool".to_owned(),
            Err(Stop::Failed(failure)) => format!("failed: {failure}"),
            Err(stop) => return Err(stop),
        };
        Err(ExecutionFailure::new(
            FailureClass::Precondition,
            "simulation.check",
            format!("line {}: check {} {detail}", self.line, self.function),
        )
        .into())
    }
}

/// Whether an injected effect failure ended a call. Any other failure after
/// it, such as one in an error handler, is a failure of the program.
fn is_injected(failure: &ExecutionFailure, world: &World) -> bool {
    // A fault of the scenario can give the same error later.
    let last =
        world.transitions().iter().rev().find(|transition| {
            transition.outcome == OperationOutcome::IoError(IoError::Unavailable)
        });
    let injected = |event| world.interruptions.iter().any(|i| i.event() == event);
    if !last.is_some_and(|transition| injected(transition.event)) {
        return false;
    }
    // Two injected failures can end two tasks, or a task and its cleanup.
    fn only_unavailable(failure: &ExecutionFailure) -> bool {
        let error = IoError::Unavailable.to_string();
        let secondary = "secondary task failure";
        failure.class == FailureClass::HostOperation
            && failure.message.contains(&error)
            && failure
                .message
                .lines()
                .all(|line| !line.contains(secondary) || line.contains(&error))
            && failure.cleanup().iter().all(only_unavailable)
    }
    let alone = failure.cleanup().is_empty() && !failure.message.contains("secondary task failure");
    only_unavailable(failure) && (alone || world.interruptions.len() > 1)
}

fn io_result(result: Result<(), IoError>) -> ApplicationResult {
    ApplicationResult {
        output: match result {
            Ok(()) => "Ok(())".into(),
            Err(error) => format!("Err({error})"),
        },
        result: Some(result.map_err(|error| ReturnedError {
            display: error.to_string(),
            io: Some(error),
        })),
    }
}

fn opened_handle<'a>(
    handles: &'a BTreeMap<&str, WriteHandle>,
    binding: &str,
) -> Outcome<&'a WriteHandle> {
    handles.get(binding).ok_or_else(|| {
        ExecutionFailure::new(
            FailureClass::Precondition,
            "simulation.handle",
            format!("scenario binding {binding} did not open a handle"),
        )
        .into()
    })
}
