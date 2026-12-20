use super::{Eligibility, Mode, Recording, Scenario, admit, f17, record, reexecute};
use crate::simulation::minimize::{FailureIdentity, Reproduction, reduce};
use serde::Serialize;
use serde_json::Value;
use std::num::NonZeroUsize;

const MAX_ATTEMPTS: NonZeroUsize = NonZeroUsize::new(256).unwrap();

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MinimizeRefusal {
    InsufficientRecording,
    UnsupportedObligation,
    OriginalFailureNotReproduced,
}

#[derive(Debug, Serialize)]
pub struct MinimizeReport {
    pub schema: u32,
    pub obligation: &'static str,
    pub original_events: usize,
    pub minimized_events: usize,
    pub attempts: usize,
    pub accepted: usize,
    pub locally_minimal: bool,
}

/// Strictly confirm the supplied capture, then record each candidate from
/// new model state. The original is borrowed and never rewritten.
pub fn minimize(recording: &Recording) -> Result<(MinimizeReport, Recording), MinimizeRefusal> {
    let verified =
        admit(recording, Mode::Strict).map_err(|_| MinimizeRefusal::InsufficientRecording)?;
    if !matches!(
        super::decode_required(&verified.inputs.choices, &[]),
        Ok(super::Choices::Incident(_))
    ) {
        return Err(MinimizeRefusal::UnsupportedObligation);
    }
    let original = reexecute(recording, None, Mode::Strict);
    if original.eligibility != Eligibility::Complete {
        return Err(MinimizeRefusal::InsufficientRecording);
    }
    if original.first_divergence.is_some() || original.failure != Some(f17::OBLIGATION) {
        return Err(MinimizeRefusal::OriginalFailureNotReproduced);
    }
    let identity = FailureIdentity {
        entry: verified.inputs.entry.clone(),
        obligation: f17::OBLIGATION.into(),
        class: "disk_full".into(),
        boundary: f17::CHECK.into(),
    };
    let mut inputs = verified.inputs.clone();
    let result = reduce(
        inputs.choices.clone(),
        &identity,
        MAX_ATTEMPTS,
        neighbors,
        |choices| {
            inputs.choices = choices.clone();
            let recording = record(Scenario {
                models: verified.models.clone(),
                inputs: inputs.clone(),
            })
            .ok()?;
            let verified = admit(&recording, Mode::Strict).ok()?;
            let observations = verified.observations();
            let ended = observations.len();
            // The typed adapter reports this obligation only after a
            // disk-full acknowledgment and a fresh post-restart read.
            let last = observations.last()?;
            if last.outcome["failure"].as_str() != Some(f17::OBLIGATION) {
                return None;
            }
            Some(Reproduction {
                failure: FailureIdentity {
                    entry: verified.inputs.entry.clone(),
                    obligation: f17::OBLIGATION.into(),
                    class: "disk_full".into(),
                    boundary: last.request.site.clone(),
                },
                evidence: (ended, recording),
            })
        },
    )
    .map_err(|_| MinimizeRefusal::OriginalFailureNotReproduced)?;
    let (minimized_events, evidence) = result.evidence;
    Ok((
        MinimizeReport {
            schema: super::super::SCHEMA,
            obligation: f17::OBLIGATION,
            original_events: original.matched,
            minimized_events,
            attempts: result.attempts,
            accepted: result.accepted,
            locally_minimal: result.locally_minimal,
        },
        evidence,
    ))
}

fn neighbors(choices: &Value) -> Box<dyn Iterator<Item = Value> + '_> {
    let diagnostic = (choices["diagnostic_read"] != false).then(|| {
        let mut candidate = choices.clone();
        candidate["diagnostic_read"] = Value::Bool(false);
        candidate
    });
    let drop_items = |key: &'static str| {
        let length = choices[key].as_array().map_or(0, Vec::len);
        (0..length).map(move |i| {
            let mut candidate = choices.clone();
            candidate[key].as_array_mut().unwrap().remove(i);
            candidate
        })
    };
    let shorter_delays = choices["preamble"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
        .filter_map(|(i, step)| {
            let delay = step["timer"]["delay"].as_u64()?;
            (delay > 0).then(|| {
                let mut candidate = choices.clone();
                candidate["preamble"][i]["timer"]["delay"] = Value::from(delay / 2);
                candidate
            })
        });
    let shorter_replacement = choices["replacement"]
        .as_str()
        .and_then(|text| text.strip_prefix("version="))
        .and_then(|digits| digits.parse::<u64>().ok())
        .into_iter()
        .flat_map(|version| {
            [Some(0), Some(1), (version / 2 > 1).then_some(version / 2)]
                .into_iter()
                .flatten()
                .filter(move |n| *n < version)
        })
        .map(|version| {
            let mut candidate = choices.clone();
            candidate["replacement"] = Value::from(format!("version={version}"));
            candidate
        });
    Box::new(
        diagnostic
            .into_iter()
            .chain(drop_items("faults"))
            .chain(drop_items("preamble"))
            .chain(shorter_delays)
            .chain(shorter_replacement),
    )
}
