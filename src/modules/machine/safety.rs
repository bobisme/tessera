use super::{
    Report,
    extract::Model,
    reachability::{self, MAX_EVENTS, Stop, WitnessStep},
};
use crate::{ExecutionFailure, SourceSpan, composite::scalars::Scalar, modules::OrderedPlan};
use serde::Serialize;

const MAX_FINITE_STATES: usize = 1024;
const MAX_MONITOR_STEPS: usize = 256;

#[derive(Clone, Copy, Debug, Serialize)]
pub struct InvariantQuery<'a> {
    pub invariant: &'a str,
    pub events: Option<&'a str>,
    pub max_depth: usize,
    pub max_steps: usize,
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct MonitorQuery<'a> {
    pub monitor: &'a str,
    pub history: &'a str,
    pub max_steps: usize,
}

#[derive(Debug, Serialize)]
pub struct InvariantCheck {
    predicate_site: SourceSpan,
    initial_obligation: Initial,
    preservation_obligation: Preservation,
    induction: &'static str,
    reachable: Reachable,
}

#[derive(Debug, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
enum Initial {
    Holds {
        state: String,
    },
    Violated {
        state: String,
    },
    Unknown {
        #[serde(flatten)]
        stop: Stop,
    },
}

#[derive(Debug, Serialize)]
struct Preservation {
    checked_states: usize,
    attempted_steps: usize,
    max_steps: usize,
    #[serde(flatten)]
    outcome: PreservationOutcome,
}

#[derive(Debug, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
enum PreservationOutcome {
    Holds,
    Violated {
        step: Box<WitnessStep>,
    },
    Unknown {
        #[serde(flatten)]
        stop: Stop,
    },
}

#[derive(Debug, Serialize)]
struct Reachable {
    max_depth: usize,
    max_steps: usize,
    attempted_steps: usize,
    event_alphabet: Vec<String>,
    event_alphabet_site: Option<SourceSpan>,
    exhaustive_alphabet: bool,
    #[serde(flatten)]
    outcome: ReachableOutcome,
}

#[derive(Debug, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
enum ReachableOutcome {
    Counterexample {
        prefix: Vec<WitnessStep>,
    },
    Exhaustive,
    BoundedUnknown {
        #[serde(flatten)]
        stop: Stop,
    },
}

pub(super) fn check(
    query: InvariantQuery<'_>,
    report: &Report,
    model: &Model<'_>,
    step: &OrderedPlan<'_>,
    initial: &OrderedPlan<'_>,
    (predicate, predicate_site): (OrderedPlan<'_>, SourceSpan),
    events: Option<(OrderedPlan<'_>, SourceSpan)>,
) -> Result<InvariantCheck, String> {
    reachability::validate_limits(query.max_depth, query.max_steps)?;
    reachability::validate_model(model)?;
    let mut alphabet = reachability::alphabet(report, model, events, true)?;
    let source = initial.run_machine::<false>(&[], |_| {});
    let base = source
        .as_ref()
        .map_err(Clone::clone)
        .and_then(|state| test(&predicate, std::slice::from_ref(state)));
    let initial_obligation = match (&source, &base) {
        (Ok(state), Ok(true)) => Initial::Holds {
            state: state.to_string(),
        },
        (Ok(state), Ok(false)) => Initial::Violated {
            state: state.to_string(),
        },
        (_, Err(failure)) => Initial::Unknown {
            stop: Stop::execution(failure.clone()),
        },
        _ => unreachable!("predicate only evaluates after successful initialization"),
    };
    let preservation_obligation = preservation(report, model, step, &predicate, query.max_steps)?;
    let induction = match (&initial_obligation, &preservation_obligation.outcome) {
        (Initial::Holds { .. }, PreservationOutcome::Holds) => "proved",
        (Initial::Violated { .. }, _) | (_, PreservationOutcome::Violated { .. }) => {
            "not_inductive"
        }
        _ => "unknown",
    };

    let mut attempted_steps = 0;
    let outcome = match base {
        Err(failure) => ReachableOutcome::BoundedUnknown {
            stop: Stop::execution(failure),
        },
        Ok(false) => ReachableOutcome::Counterexample { prefix: vec![] },
        Ok(true) if let Some(failure) = alphabet.failure.take() => {
            ReachableOutcome::BoundedUnknown {
                stop: Stop::execution(failure),
            }
        }
        Ok(true) => {
            let source = source.expect("successful initial obligation");
            let search = reachability::walk(
                model,
                step,
                &source,
                &alphabet.values,
                query.max_depth,
                query.max_steps,
                |state| test(&predicate, std::slice::from_ref(state)).map(|holds| !holds),
            );
            attempted_steps = search.attempted_steps;
            match search.result {
                Ok(path) => {
                    let (prefix, last) = reachability::replay(
                        report,
                        model,
                        step,
                        &source,
                        path.iter().map(|&i| &alphabet.values[i]),
                    )?;
                    if test(&predicate, &[last]).map_err(|e| e.to_string())? {
                        return Err("machine witness replay did not violate the invariant".into());
                    }
                    ReachableOutcome::Counterexample { prefix }
                }
                Err(Stop {
                    reason: "closed", ..
                }) if alphabet.complete => ReachableOutcome::Exhaustive,
                Err(Stop {
                    reason: "closed", ..
                }) => ReachableOutcome::BoundedUnknown {
                    stop: Stop::limit("incomplete_event_alphabet"),
                },
                Err(stop) => ReachableOutcome::BoundedUnknown { stop },
            }
        }
    };
    Ok(InvariantCheck {
        predicate_site,
        initial_obligation,
        preservation_obligation,
        induction,
        reachable: Reachable {
            max_depth: query.max_depth,
            max_steps: query.max_steps,
            attempted_steps,
            event_alphabet: alphabet.values.iter().map(ToString::to_string).collect(),
            event_alphabet_site: alphabet.site,
            exhaustive_alphabet: alphabet.complete,
            outcome,
        },
    })
}

fn preservation(
    report: &Report,
    model: &Model<'_>,
    step: &OrderedPlan<'_>,
    predicate: &OrderedPlan<'_>,
    max_steps: usize,
) -> Result<Preservation, String> {
    let mut checked_states = 0;
    let mut attempted_steps = 0;
    let result = (|| {
        let states = model
            .finite_states(MAX_FINITE_STATES)
            .ok_or_else(|| Stop::limit("state_domain_not_enumerated"))?;
        let events = model
            .finite_events(MAX_EVENTS)
            .ok_or_else(|| Stop::limit("event_domain_not_enumerated"))?;
        for state in &states {
            let holds = test(predicate, std::slice::from_ref(state)).map_err(Stop::execution)?;
            checked_states += 1;
            if !holds {
                continue;
            }
            for event in &events {
                if attempted_steps == max_steps {
                    return Err(Stop::limit("step_limit"));
                }
                attempted_steps += 1;
                let decision = step
                    .run_machine::<false>(&[state.clone(), event.clone()], |_| {})
                    .map_err(Stop::execution)?;
                // A normal ignore or rejection keeps an already-valid state.
                if let Some((next, _)) = model.change(&decision)
                    && !test(predicate, std::slice::from_ref(next)).map_err(Stop::execution)?
                {
                    return Ok(Some((state.clone(), event.clone())));
                }
            }
        }
        Ok(None)
    })();
    let outcome = match result {
        Ok(None) => PreservationOutcome::Holds,
        Ok(Some((state, event))) => {
            let (mut witness, last) = reachability::replay(report, model, step, &state, [&event])?;
            if test(predicate, &[last]).map_err(|e| e.to_string())? {
                return Err("machine step replay did not violate preservation".into());
            }
            PreservationOutcome::Violated {
                step: Box::new(witness.remove(0)),
            }
        }
        Err(stop) => PreservationOutcome::Unknown { stop },
    };
    Ok(Preservation {
        checked_states,
        attempted_steps,
        max_steps,
        outcome,
    })
}

#[derive(Debug, Serialize)]
pub struct MonitorCheck {
    predicate_site: SourceSpan,
    history_site: SourceSpan,
    initial_state: Option<String>,
    history_length: Option<usize>,
    checked_prefixes: usize,
    max_steps: usize,
    #[serde(flatten)]
    outcome: MonitorOutcome,
}

#[derive(Debug, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
enum MonitorOutcome {
    RuntimePass,
    Counterexample {
        prefix: Vec<WitnessStep>,
    },
    RuntimeUnknown {
        #[serde(flatten)]
        stop: Stop,
    },
}

pub(super) fn monitor(
    query: MonitorQuery<'_>,
    report: &Report,
    model: &Model<'_>,
    step: &OrderedPlan<'_>,
    initial: &OrderedPlan<'_>,
    (predicate, predicate_site): (OrderedPlan<'_>, SourceSpan),
    (history, history_site): (OrderedPlan<'_>, SourceSpan),
) -> Result<MonitorCheck, String> {
    if query.max_steps > MAX_MONITOR_STEPS {
        return Err(format!(
            "machine monitor requires --max-steps ≤ {MAX_MONITOR_STEPS}"
        ));
    }
    reachability::validate_model(model)?;
    let mut initial_state = None;
    let mut history_length = None;
    let mut checked_prefixes = 0;
    let result = (|| {
        let source = initial
            .run_machine::<false>(&[], |_| {})
            .map_err(Stop::execution)?;
        initial_state = Some(source.to_string());
        let Scalar::Seq(history) = history
            .run_machine::<false>(&[], |_| {})
            .map_err(Stop::execution)?
        else {
            unreachable!("checked history generator");
        };
        history_length = Some(history.len());
        let mut decisions = Vec::new();
        let mut state = source.clone();
        for index in 0..=history.len() {
            let holds = test(
                &predicate,
                &[
                    source.clone(),
                    Scalar::Seq(history[..index].into()),
                    Scalar::Seq(decisions.clone().into()),
                ],
            )
            .map_err(Stop::execution)?;
            checked_prefixes += 1;
            if !holds {
                return Ok(Some((source, history[..index].to_vec())));
            }
            let Some(event) = history.get(index) else {
                return Ok(None);
            };
            if index == query.max_steps {
                return Err(Stop::limit("step_limit"));
            }
            let decision = step
                .run_machine::<false>(&[state.clone(), event.clone()], |_| {})
                .map_err(Stop::execution)?;
            if let Some((next, _)) = model.change(&decision) {
                state = next.clone();
            }
            decisions.push(decision);
        }
        unreachable!("finite history")
    })();
    let outcome = match result {
        Ok(None) => MonitorOutcome::RuntimePass,
        Ok(Some((source, prefix))) => MonitorOutcome::Counterexample {
            prefix: reachability::replay(report, model, step, &source, &prefix)?.0,
        },
        Err(stop) => MonitorOutcome::RuntimeUnknown { stop },
    };
    Ok(MonitorCheck {
        predicate_site,
        history_site,
        initial_state,
        history_length,
        checked_prefixes,
        max_steps: query.max_steps,
        outcome,
    })
}

pub(super) fn test(plan: &OrderedPlan<'_>, args: &[Scalar]) -> Result<bool, ExecutionFailure> {
    let Scalar::Bool(value) = plan.run_machine::<false>(args, |_| {})? else {
        unreachable!("checked Boolean machine predicate");
    };
    Ok(value)
}
