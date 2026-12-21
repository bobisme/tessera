//! Bounded, read-only checks of proposed repairs against a public reference entry.
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    ops::Range,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    ExecutionFailure, FailureClass, Graph,
    composite::Program,
    modules::{self, Linked, Project, Workspace},
};

const MAX_FIXTURES: usize = 32;
const MAX_ELEMENTS: usize = 128;
const SHRINK_ATTEMPTS: usize = 128;

mod generate;
pub use generate::{GenerationReport, generate};

#[derive(Clone, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Input {
    IntVector { values: Vec<i64> },
    RealVector { values: Vec<f64> },
    EventHistory { events: Vec<Value> },
}

impl Input {
    fn len(&self) -> usize {
        match self {
            Self::IntVector { values } => values.len(),
            Self::RealVector { values } => values.len(),
            Self::EventHistory { events } => events.len(),
        }
    }

    fn delete(&self, range: Range<usize>) -> Self {
        let mut candidate = self.clone();
        match &mut candidate {
            Self::IntVector { values } => drop(values.drain(range)),
            Self::RealVector { values } => drop(values.drain(range)),
            Self::EventHistory { events } => drop(events.drain(range)),
        }
        candidate
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Fixture {
    name: String,
    input: Input,
}

enum Interpreter {
    Graph(Box<Graph>),
    Composite(Box<Program>),
}

struct Entry {
    snapshot: String,
    linked: Linked,
    interpreter: Interpreter,
}

impl Entry {
    fn load(path: &Path) -> Result<Self, String> {
        Self::load_with_sources(path, false).map(|(entry, _)| entry)
    }

    fn compile(snapshot: String, linked: Linked) -> Result<Self, String> {
        if linked.ordered_plan()?.is_some() {
            return Err(
                "repair checks require pure entries; provider operations are unsupported".into(),
            );
        }
        let source = &linked.source;
        let interpreter = if linked.requires_linked_scalars()
            || !crate::report_header(source) && Program::uses_extensions(source)
        {
            let program = linked
                .composite_program_with_failure()
                .map_err(|error| linked.execution_failure(error).to_string())?;
            if program
                .scalar_plan()
                .is_some_and(|plan| plan.has_secret_data())
            {
                return Err("repair checks cannot disclose Secret data".into());
            }
            Interpreter::Composite(Box::new(program))
        } else {
            Interpreter::Graph(Box::new(
                crate::parse(source).map_err(|error| linked.diagnostic(error))?,
            ))
        };
        Ok(Self {
            snapshot,
            linked,
            interpreter,
        })
    }

    fn load_with_sources(path: &Path, keep_sources: bool) -> Result<(Self, Sources), String> {
        let workspace = Workspace::discover(path)?;
        let mut overlays = BTreeMap::new();
        if workspace.packages[&workspace.root].version.is_none() {
            let entry = &workspace.entry;
            overlays.insert(
                entry.clone(),
                fs::read_to_string(entry)
                    .map_err(|error| format!("{}: {error}", entry.display()))?,
            );
        }
        Sources::new(workspace, overlays).compile(keep_sources)
    }

    fn execute(&self, input: &Input) -> Result<String, ExecutionFailure> {
        let result = match (&self.interpreter, input) {
            (Interpreter::Graph(graph), Input::IntVector { values }) => graph
                .run_with_failure(values.clone(), false, ToString::to_string)
                .map(|output| output.to_string()),
            (Interpreter::Composite(program), Input::IntVector { values })
                if !program.scalar_inputs() && !program.real_inputs() =>
            {
                program.run_with_failure(values, false)
            }
            (Interpreter::Composite(program), Input::RealVector { values })
                if program.real_inputs() =>
            {
                if program.f32_inputs() {
                    let values: Vec<_> = values.iter().map(|&value| value as f32).collect();
                    program.run_f32_with_failure(&values, "", false)
                } else {
                    program.run_real_with_failure(values, "", false)
                }
            }
            (Interpreter::Composite(program), Input::EventHistory { events })
                if program.scalar_inputs() =>
            {
                // Supply a single sequence argument using the usual launcher JSON.
                let raw = serde_json::to_string(&[events]).expect("JSON values serialize");
                let run = if self.linked.is_main() {
                    program.run_scalar_entry(&raw)
                } else {
                    program.run_scalars(&raw, false)
                };
                run.map(|(output, _warnings)| output)
            }
            _ => Err(ExecutionFailure::new(
                FailureClass::Precondition,
                "input",
                "fixture input kind does not match the repair entry",
            )),
        };
        result.map_err(|error| self.linked.execution_failure(error))
    }
}

struct Sources {
    workspace: Workspace,
    overlays: BTreeMap<PathBuf, String>,
    editable: BTreeSet<PathBuf>,
}

impl Sources {
    fn new(workspace: Workspace, overlays: BTreeMap<PathBuf, String>) -> Self {
        Self {
            workspace,
            overlays,
            editable: BTreeSet::new(),
        }
    }

    fn compile(mut self, keep_sources: bool) -> Result<(Entry, Self), String> {
        let entry = &self.workspace.entry;
        if self.workspace.packages[&self.workspace.root]
            .version
            .is_none()
            && let Some(text) = self.overlays.get(entry)
        {
            let source = modules::production_source(text);
            if !modules::has_main(&source) && !modules::has_interface(&source) {
                let id = modules::standalone_source_id(modules::EDITION, text);
                let source = crate::source::strip(&source)
                    .map_err(|error| format!("{}: {error}", entry.display()))?;
                let compiled = Entry::compile(id.to_string(), Linked::standalone(entry, source))?;
                if keep_sources {
                    self.editable.insert(entry.clone());
                }
                return Ok((compiled, self));
            }
        }
        let mut project =
            Project::resolve_entry(self.workspace.clone(), self.overlays, keep_sources)?;
        let compiled = Entry::compile(project.source_snapshot().to_string(), project.link()?)?;
        if keep_sources {
            self.editable = project
                .files
                .iter()
                .filter(|(_, resolved)| resolved.package_root == self.workspace.root)
                .map(|(path, _)| path.clone())
                .collect();
        }
        self.overlays = project.loaded_sources.take().unwrap_or_default();
        Ok((compiled, self))
    }
}

/// Without a declaration, there is no stable cause to retain. Preserve the
/// call chain location as well as the operation's own origin when available.
fn same_cause(original: &ExecutionFailure, other: &ExecutionFailure) -> bool {
    original.class == other.class
        && original.operation == other.operation
        && original.declaration == other.declaration
        && original.call == other.call
        && original.related == other.related
}

fn shrinkable(failure: &ExecutionFailure) -> bool {
    matches!(
        failure.class,
        FailureClass::Arithmetic
            | FailureClass::Bounds
            | FailureClass::PredicateEvaluation
            | FailureClass::Precondition
            | FailureClass::Postcondition
            | FailureClass::ReturnedError
    ) && failure.operation.as_deref() != Some("input")
        && failure
            .declaration
            .as_ref()
            .is_some_and(|span| span.file.is_some())
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Verdict {
    Passed,
    Failed,
    Inconclusive,
}

#[derive(Clone, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
enum Observation {
    Returned { output: String },
    Failed { failure: Box<ExecutionFailure> },
}

impl From<Result<String, ExecutionFailure>> for Observation {
    fn from(value: Result<String, ExecutionFailure>) -> Self {
        match value {
            Ok(output) => Self::Returned { output },
            Err(failure) => Self::Failed {
                failure: Box::new(failure),
            },
        }
    }
}

#[derive(Serialize)]
struct Trial {
    input: Input,
    baseline: Observation,
    candidate: Observation,
    reference: Observation,
    verdict: Verdict,
}

#[derive(Serialize)]
struct Witness {
    input: Input,
    baseline: Observation,
    reference: Observation,
}

impl Witness {
    fn cause(&self) -> Option<&ExecutionFailure> {
        match (&self.baseline, &self.reference) {
            (Observation::Failed { failure }, Observation::Returned { .. })
                if shrinkable(failure) =>
            {
                Some(failure)
            }
            _ => None,
        }
    }

    fn run(input: Input, baseline: &Entry, reference: &Entry) -> Self {
        Self {
            baseline: baseline.execute(&input).into(),
            reference: reference.execute(&input).into(),
            input,
        }
    }

    fn check(&self, candidate: &Entry) -> Trial {
        let candidate = candidate.execute(&self.input);
        let verdict = match &self.reference {
            Observation::Failed { .. } => Verdict::Inconclusive,
            Observation::Returned { output } if candidate.as_ref().ok() != Some(output) => {
                Verdict::Failed
            }
            _ if matches!(&self.baseline, Observation::Failed { failure } if !shrinkable(failure)) => {
                Verdict::Inconclusive
            }
            _ => Verdict::Passed,
        };
        Trial {
            input: self.input.clone(),
            baseline: self.baseline.clone(),
            candidate: candidate.into(),
            reference: self.reference.clone(),
            verdict,
        }
    }
}

#[derive(Serialize)]
struct CheckedFixture {
    name: String,
    original: Trial,
    #[serde(skip_serializing_if = "Option::is_none")]
    minimized: Option<Trial>,
    shrink_attempts: usize,
    shrink_budget_exhausted: bool,
}

#[derive(Serialize)]
struct FixtureEvidence {
    name: String,
    original: Witness,
    #[serde(skip_serializing_if = "Option::is_none")]
    minimized: Option<Witness>,
    shrink_attempts: usize,
    shrink_budget_exhausted: bool,
}

impl FixtureEvidence {
    fn check(&self, candidate: &Entry) -> CheckedFixture {
        CheckedFixture {
            name: self.name.clone(),
            original: self.original.check(candidate),
            minimized: self.minimized.as_ref().map(|trial| trial.check(candidate)),
            shrink_attempts: self.shrink_attempts,
            shrink_budget_exhausted: self.shrink_budget_exhausted,
        }
    }
}

/// Try contiguous deletions from coarse to fine. Restart from the new input
/// after a successful reduction; a different first failure is never accepted.
fn minimize(
    original: &Input,
    failure: &ExecutionFailure,
    baseline: &Entry,
    reference: &Entry,
) -> (Option<Witness>, usize, bool) {
    let mut witness = None;
    let mut input = original.clone();
    let mut attempts = 0;
    let mut exhausted = false;
    'reduce: loop {
        let mut width = input.len();
        while width > 0 {
            for start in (0..=input.len() - width).step_by(width) {
                if attempts == SHRINK_ATTEMPTS {
                    exhausted = true;
                    break 'reduce;
                }
                attempts += 1;
                let shorter = input.delete(start..start + width);
                if let Err(observed) = baseline.execute(&shorter)
                    && same_cause(failure, &observed)
                    && let Ok(expected) = reference.execute(&shorter)
                {
                    input = shorter;
                    witness = Some((observed, expected));
                    continue 'reduce;
                }
            }
            width /= 2;
        }
        break;
    }
    let minimized = witness.map(|(failure, expected)| Witness {
        input,
        baseline: Err(failure).into(),
        reference: Ok(expected).into(),
    });
    (minimized, attempts, exhausted)
}

#[derive(Serialize)]
pub struct Report {
    schema_version: u32,
    baseline_snapshot: String,
    candidate_snapshot: String,
    reference_snapshot: String,
    verdict: Verdict,
    checked_failure_fixtures: usize,
    shrink_attempt_limit: usize,
    fixtures: Vec<CheckedFixture>,
}

impl Report {
    pub fn passed(&self) -> bool {
        self.verdict == Verdict::Passed
    }
}

/// Call only with authorization to treat all three source closures and fixture
/// inputs as public. No host providers, candidate writes, or approvals.
pub fn check(
    baseline: &Path,
    candidate: &Path,
    reference: &Path,
    fixtures: &[u8],
) -> Result<Report, String> {
    let fixtures = read_fixtures(fixtures)?;
    let baseline = Entry::load(baseline).map_err(|error| format!("baseline: {error}"))?;
    let candidate = Entry::load(candidate).map_err(|error| format!("candidate: {error}"))?;
    let reference = Entry::load(reference).map_err(|error| format!("reference: {error}"))?;
    Ok(check_evidence(
        &baseline,
        &candidate,
        &reference,
        &collect_evidence(fixtures, &baseline, &reference),
    ))
}

fn read_fixtures(fixtures: &[u8]) -> Result<Vec<Fixture>, String> {
    if fixtures.len() > super::MAX_CASE_BYTES {
        return Err("repair fixtures exceed the case byte limit".into());
    }
    let fixtures: Vec<Fixture> =
        serde_json::from_slice(fixtures).map_err(|_| "invalid public repair fixture schema")?;
    if fixtures.is_empty()
        || fixtures.len() > MAX_FIXTURES
        || fixtures
            .iter()
            .any(|fixture| fixture.name.trim().is_empty() || fixture.input.len() > MAX_ELEMENTS)
    {
        return Err("repair requires 1–32 named fixtures with at most 128 elements each".into());
    }

    Ok(fixtures)
}

fn collect_evidence(
    fixtures: Vec<Fixture>,
    baseline: &Entry,
    reference: &Entry,
) -> Vec<FixtureEvidence> {
    fixtures
        .into_iter()
        .map(|Fixture { name, input }| {
            let original = Witness::run(input, baseline, reference);
            let (minimized, shrink_attempts, shrink_budget_exhausted) = match original.cause() {
                Some(failure) => minimize(&original.input, failure, baseline, reference),
                None => (None, 0, false),
            };
            FixtureEvidence {
                name,
                original,
                minimized,
                shrink_attempts,
                shrink_budget_exhausted,
            }
        })
        .collect()
}

fn check_evidence(
    baseline: &Entry,
    candidate: &Entry,
    reference: &Entry,
    evidence: &[FixtureEvidence],
) -> Report {
    let checked_failure_fixtures = evidence
        .iter()
        .filter(|fixture| fixture.original.cause().is_some())
        .count();
    let fixtures: Vec<_> = evidence
        .iter()
        .map(|fixture| fixture.check(candidate))
        .collect();
    let trials = fixtures
        .iter()
        .flat_map(|fixture| std::iter::once(&fixture.original).chain(fixture.minimized.as_ref()));
    let verdict = trials.fold(
        if checked_failure_fixtures > 0 {
            Verdict::Passed
        } else {
            Verdict::Inconclusive
        },
        |verdict, trial| match (verdict, trial.verdict) {
            (Verdict::Failed, _) | (_, Verdict::Failed) => Verdict::Failed,
            (Verdict::Inconclusive, _) | (_, Verdict::Inconclusive) => Verdict::Inconclusive,
            _ => Verdict::Passed,
        },
    );
    Report {
        schema_version: 1,
        baseline_snapshot: baseline.snapshot.clone(),
        candidate_snapshot: candidate.snapshot.clone(),
        reference_snapshot: reference.snapshot.clone(),
        verdict,
        checked_failure_fixtures,
        shrink_attempt_limit: SHRINK_ATTEMPTS,
        fixtures,
    }
}
