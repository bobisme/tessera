use super::{Case, Report, extract::Model};
use crate::{
    ExecutionFailure, SourceSpan,
    composite::scalars::{Nominal, Scalar},
    modules::OrderedPlan,
};
use serde::Serialize;

const MAX_DEPTH: usize = 256;
const MAX_STEPS: usize = 10_000;
const MAX_EVENTS: usize = 1024;

#[derive(Clone, Copy, Debug)]
pub struct Query<'a> {
    pub from: Option<&'a str>,
    pub to: &'a str,
    pub events: Option<&'a str>,
    pub max_depth: usize,
    pub max_steps: usize,
}

#[derive(Debug, Serialize)]
pub struct Reachability {
    source: String,
    source_site: SourceSpan,
    target: String,
    target_site: SourceSpan,
    event_alphabet: Vec<String>,
    event_alphabet_site: Option<SourceSpan>,
    exhaustive_alphabet: bool,
    max_depth: usize,
    max_steps: usize,
    attempted_steps: usize,
    #[serde(flatten)]
    evidence: Evidence,
}

#[derive(Debug, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
enum Evidence {
    Reachable {
        witness: Vec<WitnessStep>,
    },
    Unreachable,
    BoundedUnknown {
        reason: &'static str,
        #[serde(skip_serializing_if = "Option::is_none")]
        failure: Option<ExecutionFailure>,
    },
}

#[derive(Debug, Serialize)]
struct WitnessStep {
    from: String,
    event: String,
    to: String,
    commands: Vec<String>,
    event_site: SourceSpan,
    step_site: SourceSpan,
    arms: Vec<SourceSpan>,
}

struct Visit {
    state: Scalar,
    depth: usize,
    parent: Option<(usize, usize)>, // predecessor and event index
}

pub(super) fn search(
    query: Query<'_>,
    report: &Report,
    model: &Model<'_>,
    step: &OrderedPlan<'_>,
    initial: &OrderedPlan<'_>,
    events: Option<(OrderedPlan<'_>, SourceSpan)>,
) -> Result<Reachability, String> {
    if query.max_depth > MAX_DEPTH || query.max_steps > MAX_STEPS {
        return Err(format!(
            "machine search requires --max-depth ≤ {MAX_DEPTH} and --max-steps ≤ {MAX_STEPS}"
        ));
    }
    if model.state().opaque || model.event().opaque {
        return Err(
            "concrete machine inspection requires non-opaque state and event variants".into(),
        );
    }
    let state_case = |name: &str| {
        report
            .states
            .iter()
            .find(|state| state.case.name == name)
            .map(|state| &state.case)
            .ok_or_else(|| format!("unknown machine state constructor '{name}'"))
    };
    let target = state_case(query.to)?;
    let (source, source_site) = match query.from {
        Some(name) => {
            let case = state_case(name)?;
            if case.payload_arity != 0 {
                return Err(format!(
                    "--from '{name}' needs a nullary state constructor; use --initial with a concrete State value"
                ));
            }
            (nullary(model.state(), case), case.site.clone())
        }
        None => (
            initial
                .run_machine::<false>(&[], |_| {})
                .map_err(|e| e.to_string())?,
            report.initial.clone(),
        ),
    };
    let (alphabet, alphabet_site, exhaustive_alphabet) = match events {
        Some((plan, site)) => {
            let Scalar::Seq(items) = plan
                .run_machine::<false>(&[], |_| {})
                .map_err(|e| e.to_string())?
            else {
                unreachable!("checked event generator result");
            };
            (items, Some(site), false)
        }
        None if report.event_field.is_some() => {
            return Err(
                "--event-field reachability requires --events producing full event records".into(),
            );
        }
        None => {
            let items = report
                .events
                .iter()
                .filter(|case| case.payload_arity == 0)
                .map(|case| nullary(model.event(), case))
                .collect::<Vec<_>>();
            let complete = items.len() == report.events.len();
            (items.into(), None, complete)
        }
    };
    if alphabet.len() > MAX_EVENTS {
        return Err(format!(
            "machine event alphabet exceeds {MAX_EVENTS} values"
        ));
    }
    let event_cases = alphabet
        .iter()
        .map(|event| {
            let event = model.event_value(event);
            report
                .events
                .iter()
                .find(|case| case.name == tag(event))
                .unwrap()
        })
        .collect::<Vec<_>>();
    let mut visited = vec![Visit {
        state: source,
        depth: 0,
        parent: None,
    }];
    let mut attempted_steps = 0;
    let unknown = |reason| Evidence::BoundedUnknown {
        reason,
        failure: None,
    };
    let mut cursor = 0;
    let evidence = 'search: loop {
        if cursor == visited.len() {
            break if exhaustive_alphabet {
                Evidence::Unreachable
            } else {
                unknown("incomplete_event_alphabet")
            };
        }
        if tag(&visited[cursor].state) == query.to {
            let mut path = Vec::new();
            let mut end = cursor;
            while let Some((parent, event)) = visited[end].parent {
                path.push(event);
                end = parent;
            }
            let mut witness = Vec::with_capacity(path.len());
            let mut state = visited[0].state.clone();
            for event in path.into_iter().rev() {
                let input = &alphabet[event];
                let mut arms = vec![];
                let result = step
                    .run_machine::<true>(&[state.clone(), input.clone()], |site| arms.push(site))
                    .map_err(|e| format!("could not replay machine witness: {e}"))?;
                let (next, commands) = model
                    .change(&result)
                    .ok_or("machine witness replay did not accept its event")?;
                witness.push(WitnessStep {
                    from: state.to_string(),
                    event: input.to_string(),
                    to: next.to_string(),
                    commands: commands.iter().map(ToString::to_string).collect(),
                    event_site: event_cases[event].site.clone(),
                    step_site: report.step.clone(),
                    arms,
                });
                state = next.clone();
            }
            if tag(&state) != query.to {
                return Err("machine witness replay did not reach the target state".into());
            }
            break Evidence::Reachable { witness };
        }
        for (event, input) in alphabet.iter().enumerate() {
            if attempted_steps == query.max_steps {
                break 'search unknown("step_limit");
            }
            attempted_steps += 1;
            let current = &visited[cursor];
            let result =
                match step.run_machine::<false>(&[current.state.clone(), input.clone()], |_| {}) {
                    Ok(value) => value,
                    Err(failure) => {
                        break 'search Evidence::BoundedUnknown {
                            reason: "execution_failure",
                            failure: Some(failure),
                        };
                    }
                };
            let Some((next, _)) = model.change(&result) else {
                continue;
            };
            if has_structural_equality(next) && visited.iter().any(|visit| *next == visit.state) {
                continue;
            }
            if current.depth == query.max_depth {
                break 'search unknown("depth_limit");
            }
            visited.push(Visit {
                state: next.clone(),
                depth: current.depth + 1,
                parent: Some((cursor, event)),
            });
            // Every earlier frontier layer has already been expanded. Check
            // this target before spending more steps on this layer.
            if tag(next) == query.to {
                cursor = visited.len() - 1;
                continue 'search;
            }
        }
        cursor += 1;
    };
    Ok(Reachability {
        source: visited[0].state.to_string(),
        source_site,
        target: query.to.to_owned(),
        target_site: target.site.clone(),
        event_alphabet: alphabet.iter().map(ToString::to_string).collect(),
        event_alphabet_site: alphabet_site,
        exhaustive_alphabet,
        max_depth: query.max_depth,
        max_steps: query.max_steps,
        attempted_steps,
        evidence,
    })
}

fn nullary(nominal: &Nominal, case: &Case) -> Scalar {
    Scalar::Variant(nominal.clone(), case.name.as_str().into(), [].into())
}

fn tag(value: &Scalar) -> &str {
    let Scalar::Variant(_, tag, _) = value else {
        unreachable!("checked machine variant");
    };
    tag
}

// Rust equality is sufficient for these immutable structural values. Do not
// merge histories using display text, opaque handles, or floating equality
// (which would identify signed zeros).
fn has_structural_equality(value: &Scalar) -> bool {
    match value {
        Scalar::Int(_)
        | Scalar::Bool(_)
        | Scalar::Unit
        | Scalar::Rune(_)
        | Scalar::String(_)
        | Scalar::Bytes(_)
        | Scalar::Option(None) => true,
        Scalar::Variant(id, _, items) => !id.opaque && items.iter().all(has_structural_equality),
        Scalar::Tuple(items) | Scalar::Seq(items) => items.iter().all(has_structural_equality),
        Scalar::Record(fields) => fields
            .iter()
            .all(|(_, value)| has_structural_equality(value)),
        Scalar::Option(Some(value)) | Scalar::Result(Ok(value) | Err(value)) => {
            has_structural_equality(value)
        }
        _ => false,
    }
}
