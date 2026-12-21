use super::{
    Channel, Eligibility, Identity, Inputs, MAX_EVENTS, Mode, Observation, Recorder, Recording,
    Request, Verified,
};
use crate::{
    ExecutionFailure, FailureClass,
    modules::{Capability, EffectGrants, IoError, OrderedPlan, Project},
    simulation::{
        self, Budgets, Config, FaultRule, Operation, ProviderVersion, ReplacementFault, Stop,
        TaskId, World,
        files_v2::{AtomicRename, CrashInjection, WriteStep},
    },
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsStr,
    num::NonZeroUsize,
};

mod f17;
pub(super) mod minimize;

const TEXT_FILES: &str = "text-files/1";
const STDOUT: &str = "stdout/1";
const RANDOM_SYSTEM: &str = "random-system/1";
const FILES: &str = "files/1";
const PERSISTENT_FILES: &str = "files/2";
const PROCESS: &str = "process/1";
const RETURN: &str = "entry.return";
const CRASH: &str = "entry.crash";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scenario {
    pub models: BTreeSet<String>,
    pub inputs: Inputs,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Policy {
    operator: EffectGrants,
    package: EffectGrants,
    delegated: EffectGrants,
}

impl Policy {
    fn grants(&self) -> [&EffectGrants; 3] {
        [&self.operator, &self.package, &self.delegated]
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Initial {
    seed: u64,
    epoch: i64,
    args: Vec<String>,
    environment: BTreeMap<String, String>,
    files: BTreeMap<String, String>,
    #[serde(default)]
    file_bytes: BTreeMap<String, Vec<u8>>,
    atomic_rename: Option<AtomicRename>,
    #[serde(default)]
    stdin: Vec<u8>,
    budgets: Limits,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Limits {
    fuel: usize,
    events: usize,
    horizon: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Fault {
    operation: FaultOperation,
    occurrence: NonZeroUsize,
    error: FaultError,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Choices {
    Faults(Vec<Fault>),
    Incident(f17::Fixture),
    Replacement(ReplacementChoices),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReplacementChoices {
    replacement_faults: Vec<ReplacementChoice>,
    #[serde(default)]
    faults: Vec<Fault>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReplacementChoice {
    task: u64,
    destination: String,
    occurrence: NonZeroUsize,
    #[serde(default)]
    writes: Vec<WriteStep>,
    crash: Option<CrashInjection>,
    #[serde(default)]
    fail_directory_sync: bool,
}

impl From<&ReplacementChoice> for ReplacementFault {
    fn from(choice: &ReplacementChoice) -> Self {
        Self {
            task: TaskId(choice.task),
            destination: choice.destination.clone().into(),
            occurrence: choice.occurrence,
            writes: choice.writes.clone(),
            crash: choice.crash,
            fail_directory_sync: choice.fail_directory_sync,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum FaultOperation {
    ReadText(String),
    WriteText(String),
    WriteHandle(String),
    Rename { source: String, destination: String },
    Stdout,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum FaultError {
    NotFound,
    Unavailable,
    DiskFull,
}

impl From<&Fault> for FaultRule {
    fn from(fault: &Fault) -> Self {
        let operation = match &fault.operation {
            FaultOperation::ReadText(path) => Operation::ReadText(path.clone()),
            FaultOperation::WriteText(path) => Operation::WriteText(path.clone()),
            FaultOperation::WriteHandle(path) => Operation::WriteHandle(path.clone()),
            FaultOperation::Rename {
                source,
                destination,
            } => Operation::Rename {
                source: source.clone(),
                destination: destination.clone(),
            },
            FaultOperation::Stdout => Operation::Stdout,
        };
        let error = match fault.error {
            FaultError::NotFound => IoError::NotFound,
            FaultError::Unavailable => IoError::Unavailable,
            FaultError::DiskFull => IoError::DiskFull,
        };
        Self {
            task: TaskId::ROOT,
            operation,
            occurrence: fault.occurrence,
            error,
        }
    }
}

fn supported_models() -> BTreeSet<String> {
    [
        TEXT_FILES,
        STDOUT,
        RANDOM_SYSTEM,
        FILES,
        PERSISTENT_FILES,
        PROCESS,
    ]
    .map(String::from)
    .into()
}

fn model_for(
    capability: Capability,
    models: &BTreeSet<String>,
) -> Result<&'static str, Eligibility> {
    match capability {
        Capability::ReplaceFileAtomic => Ok(PERSISTENT_FILES),
        Capability::ReadText | Capability::WriteText | Capability::Rename
            if models.contains(PERSISTENT_FILES) =>
        {
            Ok(PERSISTENT_FILES)
        }
        Capability::ReadText | Capability::WriteText | Capability::Rename => {
            Ok(if models.contains(FILES) {
                FILES
            } else {
                TEXT_FILES
            })
        }
        Capability::Stdout if models.contains(PROCESS) => Ok(PROCESS),
        Capability::Stdout => Ok(STDOUT),
        Capability::Stdin | Capability::Stderr => Ok(PROCESS),
        Capability::RandomSystem => Ok(RANDOM_SYSTEM),
        Capability::CryptoEntropy => Err(Eligibility::SecretDependent),
        _ => Err(Eligibility::Incompatible),
    }
}

fn prepare<T>(
    source: &str,
    inputs: &Inputs,
    models: &BTreeSet<String>,
    run: impl FnOnce(World, &OrderedPlan<'_>, &Policy, Option<&f17::Fixture>) -> T,
) -> Result<T, Eligibility> {
    let policy: Policy = decode_required(&inputs.policy, &["operator", "package", "delegated"])?;
    let initial: Initial = decode_required(
        &inputs.initial,
        &["seed", "epoch", "files", "args", "environment", "budgets"],
    )?;
    let choices: Choices = decode_required(&inputs.choices, &[])?;
    let persistent = models.contains(PERSISTENT_FILES);
    let atomic_rename = match (persistent, initial.atomic_rename) {
        (true, Some(policy)) => policy,
        (true, None) => return Err(Eligibility::Withheld),
        (false, None) => AtomicRename::Unsupported,
        (false, Some(_)) => return Err(Eligibility::Incompatible),
    };
    if persistent && (models.contains(FILES) || models.contains(TEXT_FILES)) {
        return Err(Eligibility::Incompatible);
    }
    if initial.budgets.fuel > 100_000 || initial.budgets.events > MAX_EVENTS {
        return Err(Eligibility::Invalid);
    }
    let project = Project::from_restricted_source(source.to_owned())
        .map_err(|_| Eligibility::Incompatible)?;
    let linked = project
        .link_entry(Some(&inputs.entry), false)
        .map_err(|_| Eligibility::Incompatible)?;
    let plan = simulation::compile(&linked).map_err(|_| Eligibility::Incompatible)?;
    if plan.scalar_plan().has_secret_data() {
        return Err(Eligibility::SecretDependent);
    }
    if plan.scalar_plan().has_task_scheduling() {
        return Err(Eligibility::Incompatible);
    }
    for capability in plan.scalar_plan().replay_capabilities() {
        if !models.contains(model_for(capability, models)?) {
            return Err(Eligibility::Incompatible);
        }
        if persistent
            && matches!(
                capability,
                Capability::ReplaceFileAtomic | Capability::Rename
            )
            && atomic_rename == AtomicRename::Unsupported
        {
            return Err(Eligibility::Incompatible);
        }
        if capability == Capability::Stdin && inputs.initial.get("stdin").is_none() {
            return Err(Eligibility::Withheld);
        }
    }
    let (faults, incident, replacements) = match &choices {
        Choices::Faults(faults) => (faults.as_slice(), None, &[][..]),
        Choices::Replacement(choices) if persistent => (
            choices.faults.as_slice(),
            None,
            choices.replacement_faults.as_slice(),
        ),
        Choices::Replacement(_) => return Err(Eligibility::Incompatible),
        Choices::Incident(incident) => {
            if persistent || !models.contains(FILES) || !models.contains(PROCESS) {
                return Err(Eligibility::Incompatible);
            }
            let path = OsStr::new(&incident.path);
            if !policy
                .grants()
                .iter()
                .all(|grant| grant.allows_read(path) && grant.allows_write(path))
            {
                return Err(Eligibility::Denied);
            }
            let previous = initial
                .files
                .get(&incident.path)
                .ok_or(Eligibility::Withheld)?;
            if initial.file_bytes.contains_key(&incident.path)
                || initial.budgets.events < incident.expected_events()
                || !incident.has_required_inputs(previous)
            {
                return Err(Eligibility::Invalid);
            }
            (incident.faults.as_slice(), Some(incident), &[][..])
        }
    };
    let mut config = Config::new(
        initial.seed,
        Budgets {
            fuel: initial.budgets.fuel,
            events: initial.budgets.events,
            horizon: initial.budgets.horizon,
        },
    );
    config.epoch = initial.epoch;
    config.args = initial.args;
    config.environment = initial.environment;
    config.files = initial.files;
    config.file_bytes = initial.file_bytes;
    config.atomic_rename = atomic_rename;
    config.stdin = initial.stdin;
    for model in models {
        let version = match model.as_str() {
            TEXT_FILES => ProviderVersion::TextFilesV1,
            STDOUT => ProviderVersion::StdoutV1,
            RANDOM_SYSTEM => ProviderVersion::RandomSystemV1,
            FILES => ProviderVersion::FilesV1,
            PERSISTENT_FILES => ProviderVersion::FilesV2,
            PROCESS => ProviderVersion::ProcessV1,
            _ => return Err(Eligibility::Incompatible),
        };
        config.providers.insert(version);
    }
    let mut world = World::new(config);
    world
        .arm_faults(faults.iter().map(FaultRule::from))
        .map_err(|_| Eligibility::Invalid)?;
    if !replacements.is_empty() {
        world
            .arm_replacement_faults(replacements.iter().map(ReplacementFault::from))
            .map_err(|_| Eligibility::Invalid)?;
    }
    Ok(run(world, &plan, &policy, incident))
}

fn decode_required<T: serde::de::DeserializeOwned>(
    value: &Value,
    fields: &[&str],
) -> Result<T, Eligibility> {
    if value.is_null() || value.is_object() && fields.iter().any(|field| value.get(field).is_none())
    {
        return Err(Eligibility::Withheld);
    }
    T::deserialize(value).map_err(|_| Eligibility::Invalid)
}

fn run(
    mut world: World,
    plan: &OrderedPlan<'_>,
    policy: &Policy,
    raw: &str,
    channel: &mut dyn Channel,
) {
    let result = world.run_with_channel(plan, raw, false, policy.grants(), Some(channel));
    let request = Request {
        site: if matches!(result, Err(Stop::Crashed(_))) {
            CRASH
        } else {
            RETURN
        }
        .into(),
        task: world.task().0,
        tick: world.now(),
        attempt: 0,
        arguments: Value::Null,
    };
    if channel.active() && channel.before(&request).is_ok() {
        let outcome = match result {
            Ok((value, _)) => json!({"ok": value}),
            Err(Stop::Inconclusive(limit)) => json!({"inconclusive": format!("{limit:?}")}),
            Err(Stop::Failed(error)) => json!({"failed": error}),
            Err(Stop::Crashed(injection)) => json!({"crashed": injection}),
        };
        let _ = channel.after(Observation {
            request,
            outcome,
            state: world.replay_state(),
        });
    }
}

/// Record a self-contained, explicitly authorized public/synthetic fixture.
pub fn record(scenario: Scenario) -> Result<Recording, Eligibility> {
    let Scenario { models, inputs } = scenario;
    prepare(
        &inputs.source,
        &inputs,
        &models,
        |world, plan, policy, incident| {
            let mut recorder = Recorder::new(Identity::current(), models.clone(), inputs.clone());
            if let Some(incident) = incident {
                f17::run(incident, world, plan, policy, &inputs.input, &mut recorder)
                    .map_err(|_| Eligibility::Invalid)?;
            } else {
                run(world, plan, policy, &inputs.input, &mut recorder);
            }
            Ok(recorder.finish())
        },
    )?
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Difference {
    Request,
    VirtualTime,
    Outcome,
    ModelState,
    UnexpectedEvent,
    MissingEvent,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Divergence {
    pub event: usize,
    pub difference: Difference,
    pub expected_site: Option<String>,
    pub observed_site: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct Report {
    pub schema: u32,
    pub mode: Mode,
    pub eligibility: Eligibility,
    pub matched: usize,
    pub total: Option<usize>,
    pub first_divergence: Option<Divergence>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failure: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_destructive_event: Option<usize>,
}

impl Report {
    pub fn refused(mode: Mode, eligibility: Eligibility) -> Self {
        Self {
            schema: super::SCHEMA,
            mode,
            eligibility,
            matched: 0,
            total: None,
            first_divergence: None,
            failure: None,
            first_destructive_event: None,
        }
    }
}

fn admit(recording: &Recording, mode: Mode) -> Result<Verified<'_>, Eligibility> {
    let verified = recording.verify(&Identity::current(), &supported_models(), mode)?;
    let choices: Choices = decode_required(&verified.inputs.choices, &[])?;
    let complete = if let Choices::Incident(fixture) = choices {
        let observations = verified.observations();
        observations.len() == fixture.expected_events()
            && observations
                .last()
                .is_some_and(|last| last.request.site == f17::CHECK)
    } else {
        verified.observations().last().is_some_and(|last| {
            last.request.site == RETURN
                || (verified.models.contains(PERSISTENT_FILES) && last.request.site == CRASH)
        })
    };
    if !complete {
        return Err(Eligibility::Truncated);
    }
    Ok(verified)
}

pub fn check(recording: &Recording) -> Result<usize, Eligibility> {
    let verified = admit(recording, Mode::Strict)?;
    prepare(
        &verified.inputs.source,
        verified.inputs,
        verified.models,
        |_, _, _, _| verified.observations().len(),
    )
}

/// In an experiment an approved replacement source can be supplied. The
/// exact artifact's policies and virtual inputs still apply.
pub fn reexecute(recording: &Recording, replacement: Option<&str>, mode: Mode) -> Report {
    if replacement.is_some() && mode == Mode::Strict {
        return Report::refused(mode, Eligibility::Incompatible);
    }
    let verified = match admit(recording, mode) {
        Ok(verified) => verified,
        Err(eligibility) => return Report::refused(mode, eligibility),
    };
    let inputs = verified.inputs;
    if replacement.is_some()
        && let Err(eligibility) = prepare(&inputs.source, inputs, verified.models, |_, _, _, _| ())
    {
        return Report::refused(mode, eligibility);
    }
    let mut expected = verified.observations();
    let total = expected.len();
    let mut comparator = Comparator {
        next: expected.next(),
        rest: &mut expected,
        matched: 0,
        divergence: None,
    };
    let failure = match prepare(
        replacement.unwrap_or(&inputs.source),
        inputs,
        verified.models,
        |world, plan, policy, incident| {
            if let Some(incident) = incident {
                f17::run(
                    incident,
                    world,
                    plan,
                    policy,
                    &inputs.input,
                    &mut comparator,
                )
                .unwrap_or(false)
            } else {
                run(world, plan, policy, &inputs.input, &mut comparator);
                false
            }
        },
    ) {
        Ok(failure) => failure,
        Err(eligibility) => return Report::refused(mode, eligibility),
    };
    if comparator.divergence.is_none() && comparator.next.is_some() {
        let _ = comparator.stop(Difference::MissingEvent, None);
    }
    Report {
        schema: super::SCHEMA,
        mode,
        eligibility: Eligibility::Complete,
        matched: comparator.matched,
        total: Some(total),
        first_divergence: comparator.divergence,
        failure: failure.then_some(f17::OBLIGATION),
        first_destructive_event: if failure {
            verified
                .observations()
                .position(|event| event.request.site == f17::OPEN)
                .map(|index| index + 1)
        } else {
            None
        },
    }
}

struct Comparator<'a, 'run> {
    next: Option<&'a Observation>,
    rest: &'run mut dyn Iterator<Item = &'a Observation>,
    matched: usize,
    divergence: Option<Divergence>,
}

impl Comparator<'_, '_> {
    fn stop(
        &mut self,
        difference: Difference,
        observed: Option<&Request>,
    ) -> Result<(), ExecutionFailure> {
        if self.divergence.is_none() {
            self.divergence = Some(Divergence {
                event: self.matched + 1,
                difference,
                expected_site: self.next.map(|event| event.request.site.clone()),
                observed_site: observed.map(|event| event.site.clone()),
            });
        }
        Err(ExecutionFailure::new(
            FailureClass::HostAbort,
            "replay",
            "simulation diverged",
        ))
    }
}

impl Channel for Comparator<'_, '_> {
    fn checks_transcript(&self) -> bool {
        true
    }

    fn before(&mut self, request: &Request) -> Result<(), ExecutionFailure> {
        let Some(expected) = self.next.map(|event| &event.request) else {
            return self.stop(Difference::UnexpectedEvent, Some(request));
        };
        if self.divergence.is_some()
            || expected.site != request.site
            || expected.task != request.task
            || expected.attempt != request.attempt
            || expected.arguments != request.arguments
        {
            return self.stop(Difference::Request, Some(request));
        }
        if expected.tick != request.tick {
            return self.stop(Difference::VirtualTime, Some(request));
        }
        Ok(())
    }

    fn after(&mut self, observation: Observation) -> Result<(), ExecutionFailure> {
        let expected = self.next.expect("matched request");
        if expected.outcome != observation.outcome {
            return self.stop(Difference::Outcome, Some(&observation.request));
        }
        if expected.state != observation.state {
            return self.stop(Difference::ModelState, Some(&observation.request));
        }
        self.matched += 1;
        self.next = self.rest.next();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXTURE: &str = include_str!("../../tests/fixtures/replay/text-files.json");
    const F17: &str = include_str!("../../tests/fixtures/replay/f17.json");

    fn fixture() -> Scenario {
        serde_json::from_str(FIXTURE).unwrap()
    }

    #[test]
    fn exact_replay_refuses_unsupported_or_underspecified_models() {
        let files_v2 = || {
            serde_json::from_str::<Scenario>(include_str!(
                "../../tests/fixtures/replay/files-v2.json"
            ))
            .unwrap()
        };
        let mut scenario = files_v2();
        scenario
            .inputs
            .initial
            .as_object_mut()
            .unwrap()
            .remove("atomic_rename");
        assert_eq!(record(scenario).err(), Some(Eligibility::Withheld));
        let mut scenario = files_v2();
        scenario.inputs.initial["atomic_rename"] = json!("unsupported");
        assert_eq!(record(scenario).err(), Some(Eligibility::Incompatible));
        let mut scenario = fixture();
        scenario.models.insert(PERSISTENT_FILES.into());
        scenario.inputs.initial["atomic_rename"] = json!("persists_on_directory_sync");
        assert_eq!(record(scenario).err(), Some(Eligibility::Incompatible));

        let Scenario { mut models, inputs } = files_v2();
        models.insert("network/1".into());
        let recording = Recorder::new(Identity::current(), models, inputs).finish();
        assert_eq!(check(&recording), Err(Eligibility::Incompatible));
        let report = reexecute(&recording, None, Mode::Strict);
        assert_eq!(report.eligibility, Eligibility::Incompatible);
        assert_eq!(report.matched, 0);
    }

    #[test]
    fn f17_requires_approved_state_grants_and_reachable_models() {
        let mut scenario: Scenario = serde_json::from_str(F17).unwrap();
        scenario.inputs.initial["files"] = json!({});
        assert_eq!(record(scenario).err(), Some(Eligibility::Withheld));

        for ceiling in ["operator", "package", "delegated"] {
            let mut scenario: Scenario = serde_json::from_str(F17).unwrap();
            scenario.inputs.policy[ceiling]["writes"] = json!([]);
            assert_eq!(record(scenario).err(), Some(Eligibility::Denied));
        }

        let mut scenario: Scenario = serde_json::from_str(F17).unwrap();
        scenario.models.remove(PROCESS);
        assert_eq!(record(scenario).err(), Some(Eligibility::Incompatible));

        let recording = record(serde_json::from_str(F17).unwrap()).unwrap();
        let unsupported = concat!(
            "use std.time (wallNow)\n",
            "main(path) : String → String ←\n",
            "  _ ← wallNow()\n  path\n",
        );
        let report = reexecute(&recording, Some(unsupported), Mode::Experiment);
        assert_eq!(report.eligibility, Eligibility::Incompatible);
        assert_eq!(report.matched, 0);
        let source = concat!(
            "use std.crypto (EntropyError, entropyStatus, secureBytes)\n",
            "main(n) : Int → Result Unit EntropyError ← entropyStatus(secureBytes(n))\n",
        );
        let report = reexecute(&recording, Some(source), Mode::Experiment);
        assert_eq!(report.eligibility, Eligibility::SecretDependent);
        assert_eq!(report.matched, 0);
    }

    #[test]
    fn f17_refuses_lost_capture_and_stops_before_restarting_on_divergence() {
        let recording = record(serde_json::from_str(F17).unwrap()).unwrap();
        let mut sampled = serde_json::to_value(&recording).unwrap();
        sampled["capture"] = json!("sampled");
        sampled["records"] = json!([sampled["records"][2].clone()]);
        let sampled = Recording::decode(&serde_json::to_vec(&sampled).unwrap()).unwrap();
        assert_eq!(
            reexecute(&sampled, None, Mode::Strict).eligibility,
            Eligibility::Sampled
        );
        let mut truncated = serde_json::to_value(&recording).unwrap();
        truncated["records"].as_array_mut().unwrap().truncate(4);
        let truncated = Recording::decode(&serde_json::to_vec(&truncated).unwrap()).unwrap();
        assert_eq!(
            reexecute(&truncated, None, Mode::Strict).eligibility,
            Eligibility::Truncated
        );

        let verified = admit(&recording, Mode::Strict).unwrap();
        let mut recorder = Recorder::new(
            Identity::current(),
            verified.models.clone(),
            verified.inputs.clone(),
        );
        for (index, mut event) in verified.observations().cloned().enumerate() {
            if index == 2 {
                event.outcome = json!({"written": 9});
            }
            recorder.push(event);
        }
        let report = reexecute(&recorder.finish(), None, Mode::Strict);
        let divergence = report.first_divergence.unwrap();
        assert_eq!(report.matched, 2);
        assert_eq!(divergence.event, 3);
        assert_eq!(divergence.difference, Difference::Outcome);
        assert_eq!(report.failure, None);
    }

    #[test]
    fn each_comparison_stops_at_the_first_mismatch() {
        let recording = record(fixture()).unwrap();
        let verified = admit(&recording, Mode::Strict).unwrap();
        for difference in [
            Difference::VirtualTime,
            Difference::Outcome,
            Difference::ModelState,
        ] {
            let mut recorder = Recorder::new(
                Identity::current(),
                verified.models.clone(),
                verified.inputs.clone(),
            );
            for (index, mut event) in verified.observations().cloned().enumerate() {
                if index == 1 {
                    match difference {
                        Difference::VirtualTime => event.request.tick += 1,
                        Difference::Outcome => event.outcome = json!("other outcome"),
                        Difference::ModelState => event.state = json!("other model state"),
                        _ => unreachable!(),
                    }
                }
                recorder.push(event);
            }
            let report = reexecute(&recorder.finish(), None, Mode::Strict);
            let divergence = report.first_divergence.unwrap();
            assert_eq!(report.matched, 1);
            assert_eq!(divergence.event, 2);
            assert_eq!(divergence.difference, difference);
            assert_eq!(divergence.expected_site, divergence.observed_site);
        }
    }

    #[test]
    fn differing_write_is_not_applied() {
        let recording = record(fixture()).unwrap();
        let verified = admit(&recording, Mode::Strict).unwrap();
        let mut expected = verified.observations();
        let mut comparator = Comparator {
            next: expected.next(),
            rest: &mut expected,
            matched: 0,
            divergence: None,
        };
        let inputs = verified.inputs;
        let source = inputs.source.replace(
            "writeText(\"copy\", text)",
            "writeText(\"copy\", \"changed\")",
        );
        prepare(&source, inputs, verified.models, |mut world, plan, policy, _| {
            let result = world.run_with_channel(
                plan,
                &inputs.input,
                false,
                [&policy.operator, &policy.package, &policy.delegated],
                Some(&mut comparator),
            );
            assert!(matches!(result, Err(Stop::Failed(error)) if error.class == FailureClass::HostAbort));
            assert_eq!(world.file("copy"), None);
            assert_eq!(world.stdout(), "");
        })
        .unwrap();
        assert_eq!(comparator.matched, 1);
        assert_eq!(
            comparator.divergence.unwrap().difference,
            Difference::Request
        );
    }

    #[test]
    fn replay_distinguishes_missing_stdin_from_recorded_eof() {
        let mut scenario = fixture();
        scenario.models.insert(PROCESS.into());
        scenario.inputs.source =
            "use std.io as io\nmain(path) : String → Result Bytes IOError ← io.readBytes(4)\n"
                .into();
        for ceiling in ["operator", "package", "delegated"] {
            scenario.inputs.policy[ceiling]["stdin"] = json!(true);
        }
        scenario.inputs.initial["stdin"] = json!([]);
        let recording = record(Scenario {
            models: scenario.models.clone(),
            inputs: scenario.inputs.clone(),
        })
        .unwrap();
        assert!(check(&recording).is_ok());
        scenario
            .inputs
            .initial
            .as_object_mut()
            .unwrap()
            .remove("stdin");
        assert_eq!(record(scenario).err(), Some(Eligibility::Withheld));
    }

    #[test]
    fn required_input_and_reachable_models_are_checked_before_run() {
        let mut scenario = fixture();
        scenario
            .inputs
            .initial
            .as_object_mut()
            .unwrap()
            .remove("files");
        assert_eq!(record(scenario).err(), Some(Eligibility::Withheld));
        let mut scenario = fixture();
        scenario.models.remove(STDOUT);
        assert_eq!(record(scenario).err(), Some(Eligibility::Incompatible));
        let mut scenario = fixture();
        scenario.inputs.source = concat!(
            "use std.fs as fs\n",
            "main(path) : String → Result (Seq Bytes) IOError ← fs.streamFile(1, path) → takeUpTo(1)\n",
        )
        .into();
        let project = Project::from_restricted_source(scenario.inputs.source.clone()).unwrap();
        let linked = project.link_entry(Some("main"), false).unwrap();
        let plan = simulation::compile(&linked).unwrap();
        assert!(
            plan.scalar_plan()
                .replay_capabilities()
                .any(|cap| cap == Capability::ReadFile)
        );
        assert_eq!(record(scenario).err(), Some(Eligibility::Incompatible));
        let mut scenario = fixture();
        scenario.inputs.source = concat!(
            "use std.http (get)\n",
            "main(url) : String → Result (⟨status: Int ∥ body: Bytes⟩) IOError ← get(url, 1)\n",
        )
        .into();
        let project = Project::from_restricted_source(scenario.inputs.source.clone()).unwrap();
        let linked = project.link_entry(Some("main"), false).unwrap();
        let plan = simulation::compile(&linked).unwrap();
        assert_eq!(
            plan.scalar_plan().replay_capabilities().collect::<Vec<_>>(),
            [Capability::NetConnect, Capability::NetResolve]
        );
        assert_eq!(record(scenario).err(), Some(Eligibility::Incompatible));
        let mut scenario = fixture();
        scenario.inputs.source = concat!(
            "use std.crypto (EntropyError, entropyStatus, secureBytes)\n",
            "main(n) : Int → Result Unit EntropyError ← entropyStatus(secureBytes(n))\n",
        )
        .into();
        assert_eq!(record(scenario).err(), Some(Eligibility::SecretDependent));
    }

    #[test]
    fn modeled_denial_and_fault_are_observed_independently_of_application_failure() {
        let mut scenario = fixture();
        scenario.inputs.policy["operator"]["reads"] = json!([]);
        let denied = record(scenario).unwrap();
        let verified = admit(&denied, Mode::Strict).unwrap();
        let mut observations = verified.observations();
        assert_eq!(
            observations.next().unwrap().outcome,
            json!({"error": "denied"})
        );
        assert_eq!(observations.next().unwrap().request.site, RETURN);
        assert!(
            reexecute(&denied, None, Mode::Strict)
                .first_divergence
                .is_none()
        );

        let mut scenario = fixture();
        scenario.inputs.choices = json!([{
            "operation": {"write_text": "copy"},
            "occurrence": 1,
            "error": "unavailable"
        }]);
        let faulted = record(scenario).unwrap();
        let verified = admit(&faulted, Mode::Strict).unwrap();
        let mut observations = verified.observations().skip(1);
        assert_eq!(
            observations.next().unwrap().outcome,
            json!({"error": "unavailable"})
        );
        assert_eq!(observations.next().unwrap().request.site, RETURN);
        assert!(
            reexecute(&faulted, None, Mode::Strict)
                .first_divergence
                .is_none()
        );
    }
}
