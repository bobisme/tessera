//! Source-linked inspection of ordinary `std.machine` steps.
mod liveness;
mod reachability;
mod safety;
mod temporal;

use super::{Definition, Linked, Project, link::source_span, semantic_diff::SnapshotId};
use crate::{
    SourceSpan,
    composite::scalars::{Plan, machine as extract},
};
pub use liveness::{Conclusion as LivenessConclusion, LivenessCheck, LivenessQuery};
pub use reachability::{Query, Reachability};
pub use safety::{InvariantCheck, InvariantQuery, MonitorCheck, MonitorQuery};
use serde::Serialize;
use std::path::Path;
pub use temporal::{TemporalAssumptions, TemporalCheck, TemporalQuery};

#[derive(Clone, Copy, Debug)]
pub struct Options<'a> {
    pub step: &'a str,
    pub initial: &'a str,
    pub terminal: &'a str,
    /// Optional nominal event field of a record argument, e.g. a timed event.
    pub event_field: Option<&'a str>,
}

impl Default for Options<'_> {
    fn default() -> Self {
        Self {
            step: "step",
            initial: "initial",
            terminal: "terminal",
            event_field: None,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct Case {
    pub name: String,
    pub payload_arity: usize,
    pub site: SourceSpan,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Terminal {
    Yes,
    No,
    Unknown,
}

#[derive(Debug, Serialize)]
pub struct State {
    #[serde(flatten)]
    pub case: Case,
    pub terminal: Terminal,
    /// Reachable in the over-approximating constructor graph.
    pub possibly_reachable: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Outcome {
    Accept {
        /// None permits any state tag.
        destination: Option<String>,
        destination_site: Option<SourceSpan>,
    },
    Ignore,
    Reject,
    /// May accept (to any state), ignore or reject.
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Alternative {
    #[serde(flatten)]
    pub outcome: Outcome,
    pub site: SourceSpan,
    /// Outer to inner, including arms in expanded calls.
    pub arms: Vec<SourceSpan>,
    /// Conditions or pattern tests for which either branch may apply.
    pub uncertain: Vec<SourceSpan>,
}

#[derive(Debug, Serialize)]
pub struct Cell {
    pub state: String,
    pub event: String,
    pub alternatives: Vec<Alternative>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Diagnostic {
    pub code: &'static str,
    pub message: String,
    pub site: SourceSpan,
    pub related: Vec<SourceSpan>,
}

#[derive(Debug, Serialize)]
pub struct Report {
    pub schema: &'static str,
    pub scope: &'static str,
    pub subject: Subject,
    pub query: serde_json::Value,
    pub context_id: String,
    pub step: SourceSpan,
    pub initial: SourceSpan,
    pub terminal: SourceSpan,
    pub event_field: Option<String>,
    /// Possible starting tags, including all tags if the initializer is opaque
    /// to the analysis. A listed tag is not a concrete starting value.
    pub initial_states: Vec<String>,
    pub states: Vec<State>,
    pub events: Vec<Case>,
    pub cells: Vec<Cell>,
    pub diagnostics: Vec<Diagnostic>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reachability: Option<Reachability>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub invariant: Option<InvariantCheck>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub monitor: Option<MonitorCheck>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub temporal: Option<TemporalCheck>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub liveness: Option<LivenessCheck>,
}

#[derive(Debug, Serialize)]
pub struct Subject {
    pub snapshot: SnapshotId,
    tessera_version: &'static str,
    target: &'static str,
    step: String,
    initial: String,
    terminal: String,
    event_field: Option<String>,
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Request<'a> {
    Inspect,
    Reachability(Query<'a>),
    Invariant(InvariantQuery<'a>),
    Monitor(MonitorQuery<'a>),
    Temporal(TemporalQuery<'a>),
    Liveness(LivenessQuery<'a>),
}

impl Report {
    /// Possible tags after a decision. Rejection and ignore retain state;
    /// an unknown destination expands to every state tag.
    pub fn possible_destinations<'a>(
        &'a self,
        cell: &'a Cell,
        outcome: &'a Outcome,
    ) -> impl Iterator<Item = &'a str> {
        destinations(&self.states, cell, outcome)
    }
}

fn destinations<'a>(
    states: &'a [State],
    cell: &'a Cell,
    outcome: &'a Outcome,
) -> impl Iterator<Item = &'a str> {
    let known = match outcome {
        Outcome::Accept { destination, .. } => destination.as_deref(),
        Outcome::Ignore | Outcome::Reject => Some(cell.state.as_str()),
        Outcome::Unknown => None,
    };
    known.into_iter().chain(
        states
            .iter()
            .filter_map(move |state| known.is_none().then_some(state.case.name.as_str())),
    )
}

/// Link and type-check the selected local definitions without running them.
/// This command shares the ordinary compiler's errors for missing and
/// completely shadowed match arms.
pub fn inspect(path: impl AsRef<Path>, options: Options<'_>) -> Result<Report, String> {
    inspect_impl(path.as_ref(), options, Request::Inspect)
}

pub fn inspect_reachability(
    path: impl AsRef<Path>,
    options: Options<'_>,
    query: Query<'_>,
) -> Result<Report, String> {
    inspect_impl(path.as_ref(), options, Request::Reachability(query))
}

pub fn check_invariant(
    path: impl AsRef<Path>,
    options: Options<'_>,
    query: InvariantQuery<'_>,
) -> Result<Report, String> {
    inspect_impl(path.as_ref(), options, Request::Invariant(query))
}

pub fn monitor_history(
    path: impl AsRef<Path>,
    options: Options<'_>,
    query: MonitorQuery<'_>,
) -> Result<Report, String> {
    inspect_impl(path.as_ref(), options, Request::Monitor(query))
}

pub fn check_temporal(
    path: impl AsRef<Path>,
    options: Options<'_>,
    query: TemporalQuery<'_>,
) -> Result<Report, String> {
    inspect_impl(path.as_ref(), options, Request::Temporal(query))
}

pub fn check_liveness(
    path: impl AsRef<Path>,
    options: Options<'_>,
    query: LivenessQuery<'_>,
) -> Result<Report, String> {
    liveness::validate_query(query)?;
    inspect_impl(path.as_ref(), options, Request::Liveness(query))
}

fn checked<'a>(
    file: &Path,
    (def, linked): &'a (&Definition, Linked),
    validate: impl FnOnce(&Plan) -> Result<(), &'static str>,
) -> Result<(super::OrderedPlan<'a>, SourceSpan), String> {
    let plan = linked.scalar_plan()?;
    plan.check_disclosure(true).map_err(|e| e.to_string())?;
    validate(plan.scalar_plan())
        .map_err(|why| format!("{}: {why}", super::resolve::location(file, &def.name)))?;
    Ok((plan, source_span(file, &def.name)))
}

fn inspect_impl(path: &Path, options: Options<'_>, request: Request<'_>) -> Result<Report, String> {
    let project = Project::load(path)?;
    let file = &project.workspace.entry;
    let load = |name: &str| -> Result<(&Definition, Linked), String> {
        let def = project
            .entry_definition(Some(name))
            .ok_or_else(|| format!("{}: no local machine definition '{name}'", file.display()))?;
        if def.is_type_declaration() {
            return Err(format!(
                "{}: machine definition '{name}' must be a function",
                super::resolve::location(file, &def.name)
            ));
        }
        let effects = &project.files[file].effects[name];
        if !effects.inferred.is_empty()
            || !effects.latent_stream_effects.is_empty()
            || effects.unresolved_callback
            || !effects.callback_variables.is_empty()
        {
            return Err(format!(
                "{}: machine definition '{name}' must be pure\n{effects}",
                super::resolve::location(file, &def.name)
            ));
        }
        let linked = project.link_definition(file, def)?;
        Ok((def, linked))
    };
    let (step, step_link) = load(options.step)?;
    let (initial, init_link) = load(options.initial)?;
    let (terminal, term_link) = load(options.terminal)?;
    let step_site = source_span(file, &step.name);
    let initial_site = source_span(file, &initial.name);
    let terminal_site = source_span(file, &terminal.name);
    let step_plan = step_link.scalar_plan()?;
    let init_plan = init_link.scalar_plan()?;
    let term_plan = term_link.scalar_plan()?;
    for plan in [&step_plan, &init_plan, &term_plan] {
        plan.check_disclosure(true)
            .map_err(|failure| failure.to_string())?;
    }
    let model = extract::Model::new(step_plan.scalar_plan(), &step_link, options.event_field)
        .map_err(|why| format!("{}: {why}", super::resolve::location(file, &step.name)))?;
    model
        .validate_initial(init_plan.scalar_plan())
        .map_err(|why| format!("{}: {why}", super::resolve::location(file, &initial.name)))?;
    model
        .validate_terminal(term_plan.scalar_plan())
        .map_err(|why| format!("{}: {why}", super::resolve::location(file, &terminal.name)))?;
    let cases = |nominal: &crate::composite::scalars::Nominal| {
        project.files[&nominal.module]
            .module
            .definitions
            .iter()
            .find(|def| def.name.text == nominal.name)
            .and_then(|def| def.variant.as_ref())
            .ok_or("machine constructor declarations unavailable")
            .map(|variant| {
                variant
                    .cases
                    .iter()
                    .map(|case| Case {
                        name: case.name.text.clone(),
                        payload_arity: case.payload.len(),
                        site: source_span(&nominal.module, &case.name),
                    })
                    .collect::<Vec<_>>()
            })
    };
    let mut diagnostics = vec![];
    let initial_cases = model.initial(
        init_plan.scalar_plan(),
        &init_link,
        &initial_site,
        &mut diagnostics,
    );
    let mut states = cases(model.state())?
        .into_iter()
        .map(|case| State {
            terminal: model.terminal(
                term_plan.scalar_plan(),
                &term_link,
                &terminal_site,
                &case.name,
                &mut diagnostics,
            ),
            case,
            possibly_reachable: false,
        })
        .collect::<Vec<_>>();
    let events = cases(model.event())?;
    let initial_states = states
        .iter()
        .filter(|state| {
            initial_cases
                .as_ref()
                .is_none_or(|names| names.contains(&state.case.name))
        })
        .map(|state| state.case.name.clone())
        .collect::<Vec<_>>();
    let mut cells = Vec::with_capacity(states.len() * events.len());
    for state in &states {
        for event in &events {
            cells.push(Cell {
                state: state.case.name.clone(),
                event: event.name.clone(),
                alternatives: model.alternatives(
                    &state.case.name,
                    &event.name,
                    &step_site,
                    &mut diagnostics,
                ),
            });
        }
    }
    let mut reached = initial_states
        .iter()
        .map(String::as_str)
        .collect::<std::collections::BTreeSet<_>>();
    let mut queue = reached.iter().copied().collect::<Vec<_>>();
    while let Some(from) = queue.pop() {
        for cell in cells.iter().filter(|cell| cell.state == from) {
            for alternative in &cell.alternatives {
                for to in destinations(&states, cell, &alternative.outcome) {
                    if reached.insert(to) {
                        queue.push(to);
                    }
                }
            }
        }
    }
    let reachable = states
        .iter()
        .map(|state| reached.contains(state.case.name.as_str()))
        .collect::<Vec<_>>();
    for (state, reachable) in states.iter_mut().zip(reachable) {
        state.possibly_reachable = reachable;
        let at = |code, message, related| Diagnostic {
            code,
            message,
            site: state.case.site.clone(),
            related,
        };
        if !reachable {
            diagnostics.push(at(
                "unreachable_state",
                format!(
                    "'{}' has no path from any possible initial case",
                    state.case.name
                ),
                vec![initial_site.clone()],
            ));
        }
        if state.terminal == Terminal::No
            && !cells
                .iter()
                .filter(|cell| cell.state == state.case.name)
                .flat_map(|cell| &cell.alternatives)
                .any(|alternative| {
                    matches!(
                        alternative.outcome,
                        Outcome::Accept { .. } | Outcome::Unknown
                    )
                })
        {
            diagnostics.push(at(
                "nonterminal_dead_end",
                format!(
                    "'{}' is nonterminal and has no possibly accepted event",
                    state.case.name
                ),
                vec![step_site.clone(), terminal_site.clone()],
            ));
        }
    }
    let subject = Subject {
        snapshot: SnapshotId::of(&project)?,
        tessera_version: env!("CARGO_PKG_VERSION"),
        target: "cpu_interpreter",
        step: options.step.into(),
        initial: options.initial.into(),
        terminal: options.terminal.into(),
        event_field: options.event_field.map(str::to_owned),
    };
    let query = serde_json::to_value(&request).map_err(|error| error.to_string())?;
    let context = serde_json::to_vec(&(&subject, &query)).map_err(|error| error.to_string())?;
    let context_id = blake3::Hasher::new()
        .update(b"tessera.machine.evidence-context.v1\0")
        .update(&context)
        .finalize()
        .to_hex()
        .to_string();
    let mut report = Report {
        schema: "tessera.machine.v1",
        scope: "constructor_overapproximation",
        subject,
        query,
        context_id,
        step: step_site,
        initial: initial_site,
        terminal: terminal_site,
        event_field: options.event_field.map(str::to_owned),
        initial_states,
        states,
        events,
        cells,
        diagnostics,
        reachability: None,
        invariant: None,
        monitor: None,
        temporal: None,
        liveness: None,
    };
    match request {
        Request::Inspect => {}
        Request::Reachability(query) => {
            let selected = query.events.map(&load).transpose()?;
            let events = selected
                .as_ref()
                .map(|entry| checked(file, entry, |plan| model.validate_events(plan)))
                .transpose()?;
            report.reachability = Some(reachability::search(
                query, &report, &model, &step_plan, &init_plan, events,
            )?);
        }
        Request::Invariant(query) => {
            let predicate = load(query.invariant)?;
            let predicate = checked(file, &predicate, |plan| {
                model.validate_state_predicate(plan)
            })?;
            let selected = query.events.map(&load).transpose()?;
            let events = selected
                .as_ref()
                .map(|entry| checked(file, entry, |plan| model.validate_events(plan)))
                .transpose()?;
            report.invariant = Some(safety::check(
                query, &report, &model, &step_plan, &init_plan, predicate, events,
            )?);
        }
        Request::Liveness(query) => {
            let definitions = query
                .fairness
                .iter()
                .map(|name| load(name))
                .collect::<Result<Vec<_>, _>>()?;
            let fairness = definitions
                .iter()
                .map(|entry| checked(file, entry, |plan| model.validate_fairness(plan)))
                .collect::<Result<Vec<_>, _>>()?;
            let selected = query.events.map(&load).transpose()?;
            let events = selected
                .as_ref()
                .map(|entry| checked(file, entry, |plan| model.validate_events(plan)))
                .transpose()?;
            report.liveness = Some(liveness::check(
                query,
                &report,
                &model,
                &step_plan,
                (&init_plan, &term_plan),
                fairness,
                events,
            )?);
        }
        Request::Monitor(query) => {
            let predicate = load(query.monitor)?;
            let predicate = checked(file, &predicate, |plan| model.validate_monitor(plan))?;
            let history = load(query.history)?;
            let history = checked(file, &history, |plan| model.validate_events(plan))?;
            report.monitor = Some(safety::monitor(
                query, &report, &model, &step_plan, &init_plan, predicate, history,
            )?);
        }
        Request::Temporal(query) => {
            let trigger = load(query.trigger)?;
            let trigger = checked(file, &trigger, |plan| model.validate_state_predicate(plan))?;
            let goal = load(query.goal)?;
            let goal = checked(file, &goal, |plan| model.validate_state_predicate(plan))?;
            let selected = query.events.map(&load).transpose()?;
            let events = selected
                .as_ref()
                .map(|entry| checked(file, entry, |plan| model.validate_events(plan)))
                .transpose()?;
            report.temporal = Some(temporal::check(
                query,
                &report,
                &model,
                &step_plan,
                &init_plan,
                [trigger, goal],
                events,
            )?);
        }
    }
    Ok(report)
}
