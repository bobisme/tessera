use super::{
    Report,
    extract::Model,
    reachability::{self, Stop, WitnessStep},
};
use crate::{SourceSpan, composite::scalars::Scalar, modules::OrderedPlan};
use serde::Serialize;

/// Environmental declarations are recorded as supplied, never used to filter
/// transitions or promoted to verified facts.
#[derive(Clone, Copy, Debug, Default, Serialize)]
pub struct TemporalAssumptions<'a> {
    pub fairness: Option<&'a str>,
    pub availability: Option<&'a str>,
    pub retry: Option<&'a str>,
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct TemporalQuery<'a> {
    pub trigger: &'a str,
    pub goal: &'a str,
    pub events: Option<&'a str>,
    pub max_depth: usize,
    pub max_steps: usize,
    pub assumptions: TemporalAssumptions<'a>,
}

#[derive(Debug, Serialize)]
pub struct TemporalCheck {
    trigger_site: SourceSpan,
    goal_site: SourceSpan,
    event_alphabet: Vec<String>,
    event_alphabet_site: Option<SourceSpan>,
    exhaustive_alphabet: bool,
    trigger: Search,
    /// From only the destination of the reported trigger witness.
    response_from_witnessed_trigger: Option<Search>,
    pub findings: Vec<&'static str>,
    eventuality: &'static str,
}

#[derive(Debug, Serialize)]
struct Search {
    source: Option<String>,
    attempted_steps: usize,
    #[serde(flatten)]
    outcome: Outcome,
}

#[derive(Debug, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
enum Outcome {
    Reachable {
        destination: String,
        witness: Vec<WitnessStep>,
    },
    Unreachable,
    BoundedUnknown {
        #[serde(flatten)]
        stop: Stop,
    },
}

pub(super) fn check(
    query: TemporalQuery<'_>,
    report: &Report,
    model: &Model<'_>,
    step: &OrderedPlan<'_>,
    initial: &OrderedPlan<'_>,
    [(trigger, trigger_site), (goal, goal_site)]: [(OrderedPlan<'_>, SourceSpan); 2],
    events: Option<(OrderedPlan<'_>, SourceSpan)>,
) -> Result<TemporalCheck, String> {
    reachability::validate_limits(query.max_depth, query.max_steps)?;
    reachability::validate_model(model)?;
    let alphabet = reachability::alphabet(report, model, events, true)?;
    let search = |source: Result<Scalar, Stop>,
                  predicate: &OrderedPlan<'_>|
     -> Result<(Search, Option<Scalar>), String> {
        let source = match source {
            Ok(source) => source,
            Err(stop) => {
                return Ok((
                    Search {
                        source: None,
                        attempted_steps: 0,
                        outcome: Outcome::BoundedUnknown { stop },
                    },
                    None,
                ));
            }
        };
        let walk = reachability::walk(
            model,
            step,
            &source,
            &alphabet.values,
            query.max_depth,
            query.max_steps,
            |state| super::safety::test(predicate, std::slice::from_ref(state)),
        );
        let (outcome, destination) = match walk.result {
            Ok(path) => {
                let (witness, last) = reachability::replay(
                    report,
                    model,
                    step,
                    &source,
                    path.iter().map(|&i| &alphabet.values[i]),
                )?;
                if !super::safety::test(predicate, std::slice::from_ref(&last))
                    .map_err(|failure| failure.to_string())?
                {
                    return Err("machine witness replay did not satisfy the predicate".into());
                }
                (
                    Outcome::Reachable {
                        destination: last.to_string(),
                        witness,
                    },
                    Some(last),
                )
            }
            Err(Stop {
                reason: "closed", ..
            }) if alphabet.complete => (Outcome::Unreachable, None),
            Err(Stop {
                reason: "closed", ..
            }) => (
                Outcome::BoundedUnknown {
                    stop: alphabet
                        .failure
                        .clone()
                        .map_or_else(|| Stop::limit("incomplete_event_alphabet"), Stop::execution),
                },
                None,
            ),
            Err(stop) => (Outcome::BoundedUnknown { stop }, None),
        };
        Ok((
            Search {
                source: Some(source.to_string()),
                attempted_steps: walk.attempted_steps,
                outcome,
            },
            destination,
        ))
    };
    let (trigger, reached) = search(
        initial
            .run_machine::<false>(&[], |_| {})
            .map_err(Stop::execution),
        &trigger,
    )?;
    let response = reached
        .map(|state| search(Ok(state), &goal).map(|(search, _)| search))
        .transpose()?;
    let mut findings = vec![];
    if query.assumptions.fairness.is_none() {
        findings.push("missing_fairness");
    }
    match &trigger.outcome {
        Outcome::Unreachable => findings.push("unreachable_trigger"),
        Outcome::BoundedUnknown { .. } => findings.push("trigger_inconclusive"),
        Outcome::Reachable { .. } => {}
    }
    if let Some(response) = &response {
        match &response.outcome {
            Outcome::Unreachable => findings.push("unreachable_response_from_witnessed_trigger"),
            Outcome::BoundedUnknown { .. } => findings.push("response_inconclusive"),
            Outcome::Reachable { .. } => {}
        }
    }
    Ok(TemporalCheck {
        trigger_site,
        goal_site,
        event_alphabet: alphabet.values.iter().map(ToString::to_string).collect(),
        event_alphabet_site: alphabet.site,
        exhaustive_alphabet: alphabet.complete,
        trigger,
        response_from_witnessed_trigger: response,
        findings,
        eventuality: "unverified",
    })
}
