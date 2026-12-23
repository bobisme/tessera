use super::{Case, Report, extract::Model};
use crate::{
    ExecutionFailure, SourceSpan,
    composite::scalars::{Nominal, Scalar},
    modules::OrderedPlan,
};
use serde::Serialize;

const MAX_DEPTH: usize = 256;
pub(super) const MAX_STEPS: usize = 10_000;
pub(super) const MAX_EVENTS: usize = 1024;

#[derive(Clone, Copy, Debug, Serialize)]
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
        failure: Option<Box<ExecutionFailure>>,
    },
}

#[derive(Debug, Serialize)]
pub(super) struct WitnessStep {
    from: String,
    event: String,
    to: String,
    commands: Vec<String>,
    disposition: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    rejection: Option<String>,
    event_site: SourceSpan,
    step_site: SourceSpan,
    arms: Vec<SourceSpan>,
}

struct Visit {
    state: Scalar,
    depth: usize,
    parent: Option<(usize, usize)>, // predecessor and event index
}

pub(super) struct Alphabet {
    pub values: Vec<Scalar>,
    pub site: Option<SourceSpan>,
    pub complete: bool,
    pub failure: Option<ExecutionFailure>,
}

pub(super) struct Walk {
    pub attempted_steps: usize,
    pub result: Result<Vec<usize>, Stop>,
}

#[derive(Debug, Serialize)]
pub(super) struct Stop {
    pub reason: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failure: Option<Box<ExecutionFailure>>,
}

impl Stop {
    pub fn limit(reason: &'static str) -> Self {
        Self {
            reason,
            failure: None,
        }
    }

    pub fn execution(failure: ExecutionFailure) -> Self {
        Self {
            reason: "execution_failure",
            failure: Some(Box::new(failure)),
        }
    }
}

pub(super) fn search(
    query: Query<'_>,
    report: &Report,
    model: &Model<'_>,
    step: &OrderedPlan<'_>,
    initial: &OrderedPlan<'_>,
    events: Option<(OrderedPlan<'_>, SourceSpan)>,
) -> Result<Reachability, String> {
    validate_limits(query.max_depth, query.max_steps)?;
    validate_model(model)?;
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
    let alphabet = alphabet(report, model, events, false)?;
    if let Some(failure) = alphabet.failure {
        return Err(failure.to_string());
    }
    let search = walk(
        model,
        step,
        &source,
        &alphabet.values,
        query.max_depth,
        query.max_steps,
        |state| Ok(tag(state) == query.to),
    );
    let evidence = match search.result {
        Ok(path) => {
            let (witness, destination) = replay(
                report,
                model,
                step,
                &source,
                path.iter().map(|&i| &alphabet.values[i]),
            )?;
            if tag(&destination) != query.to {
                return Err("machine witness replay did not reach the target state".into());
            }
            Evidence::Reachable { witness }
        }
        Err(Stop {
            reason: "closed", ..
        }) if alphabet.complete => Evidence::Unreachable,
        Err(Stop {
            reason: "closed", ..
        }) => Evidence::BoundedUnknown {
            reason: "incomplete_event_alphabet",
            failure: None,
        },
        Err(Stop { reason, failure }) => Evidence::BoundedUnknown { reason, failure },
    };
    Ok(Reachability {
        source: source.to_string(),
        source_site,
        target: query.to.to_owned(),
        target_site: target.site.clone(),
        event_alphabet: alphabet.values.iter().map(ToString::to_string).collect(),
        event_alphabet_site: alphabet.site,
        exhaustive_alphabet: alphabet.complete,
        max_depth: query.max_depth,
        max_steps: query.max_steps,
        attempted_steps: search.attempted_steps,
        evidence,
    })
}

pub(super) fn validate_limits(max_depth: usize, max_steps: usize) -> Result<(), String> {
    if max_depth > MAX_DEPTH || max_steps > MAX_STEPS {
        return Err(format!(
            "machine search requires --max-depth ≤ {MAX_DEPTH} and --max-steps ≤ {MAX_STEPS}"
        ));
    }
    Ok(())
}

pub(super) fn validate_model(model: &Model<'_>) -> Result<(), String> {
    if model.state().opaque || model.event().opaque {
        return Err(
            "concrete machine inspection requires non-opaque state and event variants".into(),
        );
    }
    Ok(())
}

pub(super) fn alphabet(
    report: &Report,
    model: &Model<'_>,
    events: Option<(OrderedPlan<'_>, SourceSpan)>,
    finite_payloads: bool,
) -> Result<Alphabet, String> {
    let (values, site, complete) = match events {
        Some((plan, site)) => {
            let items = match plan.run_machine::<false>(&[], |_| {}) {
                Ok(Scalar::Seq(items)) => items,
                Ok(_) => unreachable!("checked event generator result"),
                Err(failure) => {
                    return Ok(Alphabet {
                        values: vec![],
                        site: Some(site),
                        complete: false,
                        failure: Some(failure),
                    });
                }
            };
            if items.len() > MAX_EVENTS {
                return Err(format!(
                    "machine event alphabet exceeds {MAX_EVENTS} values"
                ));
            }
            (items.to_vec(), Some(site), false)
        }
        None if report.event_field.is_some() => {
            return Err(
                "--event-field requires --events producing full event records for concrete search"
                    .into(),
            );
        }
        None => {
            if finite_payloads && let Some(values) = model.finite_events(MAX_EVENTS) {
                return Ok(Alphabet {
                    values,
                    site: None,
                    complete: true,
                    failure: None,
                });
            }
            let items = report
                .events
                .iter()
                .filter(|case| case.payload_arity == 0)
                .map(|case| nullary(model.event(), case))
                .collect::<Vec<_>>();
            let complete = items.len() == report.events.len();
            (items, None, complete)
        }
    };
    if values.len() > MAX_EVENTS {
        return Err(format!(
            "machine event alphabet exceeds {MAX_EVENTS} values"
        ));
    }
    Ok(Alphabet {
        values,
        site,
        complete,
        failure: None,
    })
}

pub(super) fn walk(
    model: &Model<'_>,
    step: &OrderedPlan<'_>,
    source: &Scalar,
    alphabet: &[Scalar],
    max_depth: usize,
    max_steps: usize,
    mut goal: impl FnMut(&Scalar) -> Result<bool, ExecutionFailure>,
) -> Walk {
    let mut visited = vec![Visit {
        state: source.clone(),
        depth: 0,
        parent: None,
    }];
    let mut attempted_steps = 0;
    let mut truncated = false;
    let result = (|| {
        let path_to = |visited: &[Visit], mut end: usize| {
            let mut path = Vec::new();
            while let Some((parent, event)) = visited[end].parent {
                path.push(event);
                end = parent;
            }
            path.reverse();
            path
        };
        if goal(source).map_err(Stop::execution)? {
            return Ok(vec![]);
        }
        let mut cursor = 0;
        while cursor < visited.len() {
            for (event, input) in alphabet.iter().enumerate() {
                if attempted_steps == max_steps {
                    return Err(Stop::limit("step_limit"));
                }
                attempted_steps += 1;
                let current = &visited[cursor];
                let result = step
                    .run_machine::<false>(&[current.state.clone(), input.clone()], |_| {})
                    .map_err(Stop::execution)?;
                let Some((next, _)) = model.change(&result) else {
                    continue;
                };
                if has_structural_equality(next) && visited.iter().any(|visit| *next == visit.state)
                {
                    continue;
                }
                if current.depth == max_depth {
                    truncated = true;
                    continue;
                }
                if goal(next).map_err(Stop::execution)? {
                    let mut path = path_to(&visited, cursor);
                    path.push(event);
                    return Ok(path);
                }
                visited.push(Visit {
                    state: next.clone(),
                    depth: current.depth + 1,
                    parent: Some((cursor, event)),
                });
            }
            cursor += 1;
        }
        Err(Stop::limit(if truncated {
            "depth_limit"
        } else {
            "closed"
        }))
    })();
    Walk {
        attempted_steps,
        result,
    }
}

pub(super) fn replay<'a>(
    report: &Report,
    model: &Model<'_>,
    step: &OrderedPlan<'_>,
    source: &Scalar,
    events: impl IntoIterator<Item = &'a Scalar>,
) -> Result<(Vec<WitnessStep>, Scalar), String> {
    let mut state = source.clone();
    let mut witness = Vec::new();
    for input in events {
        let mut arms = vec![];
        let decision = step
            .run_machine::<true>(&[state.clone(), input.clone()], |site| arms.push(site))
            .map_err(|e| format!("could not replay machine witness: {e}"))?;
        let (next, commands, disposition, rejection) = match model.change(&decision) {
            Some((next, commands)) => (next, commands, "accepted", None),
            None => match &decision {
                Scalar::Result(Err(error)) => {
                    (&state, &[][..], "rejected", Some(error.to_string()))
                }
                _ => (&state, &[][..], "ignored", None),
            },
        };
        let event_case = tag(model.event_value(input));
        witness.push(WitnessStep {
            from: state.to_string(),
            event: input.to_string(),
            to: next.to_string(),
            commands: commands.iter().map(ToString::to_string).collect(),
            disposition,
            rejection,
            event_site: report
                .events
                .iter()
                .find(|case| case.name == event_case)
                .unwrap()
                .site
                .clone(),
            step_site: report.step.clone(),
            arms,
        });
        state = next.clone();
    }
    Ok((witness, state))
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
pub(super) fn has_structural_equality(value: &Scalar) -> bool {
    match value {
        Scalar::Int(_)
        | Scalar::Bool(_)
        | Scalar::Unit
        | Scalar::Rune(_)
        | Scalar::String(_)
        | Scalar::Bytes(_)
        | Scalar::Option(None) => true,
        Scalar::Variant(id, _, items) => !id.opaque && items.iter().all(has_structural_equality),
        Scalar::Tuple(items) => items.iter().all(has_structural_equality),
        Scalar::Seq(items) => items.iter().all(has_structural_equality),
        Scalar::Record(fields) => fields
            .iter()
            .all(|(_, value)| has_structural_equality(value)),
        Scalar::Option(Some(value)) | Scalar::Result(Ok(value) | Err(value)) => {
            has_structural_equality(value)
        }
        _ => false,
    }
}
