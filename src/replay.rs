//! Dedicated, bounded recordings of explicitly authorized virtual runs.
//! Diagnostic effect traces are not replay inputs.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::BTreeSet, io};

mod execute;
mod regression;
use crate::ExecutionFailure;
pub use execute::minimize::{MinimizeRefusal, MinimizeReport, minimize};
pub use execute::{Difference, Divergence, Report, Scenario, check, record, reexecute};
pub use regression::{Proposal, RegressionRefusal, propose, reviewed_source};

pub(crate) trait Channel {
    fn active(&self) -> bool {
        true
    }

    fn checks_transcript(&self) -> bool {
        false
    }

    fn before(&mut self, request: &Request) -> Result<(), ExecutionFailure>;
    fn after(&mut self, observation: Observation) -> Result<(), ExecutionFailure>;
}

const SCHEMA: u32 = 1;
pub const MAX_BYTES: usize = 1024 * 1024;
pub const MAX_EVENTS: usize = 4096;
// Space for the outer framing, status, and trailer even at the capture limit.
const FRAMING_BYTES: usize = 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Identity {
    pub build: String,
    pub dependencies: String,
    pub target: String,
    pub runtime: String,
    pub numerics: String,
}

impl Identity {
    pub fn current() -> Self {
        Self {
            build: env!("TESSERA_BUILD_ID").into(),
            dependencies: env!("TESSERA_REPLAY_DEPS").into(),
            target: env!("TESSERA_REPLAY_TARGET").into(),
            runtime: "ordered-scalar-interpreter/1".into(),
            numerics: "edition-1-checked-source-order".into(),
        }
    }
}

/// All bytes needed to instantiate a run, supplied by an authorized fixture.
/// Model-specific fields are decoded and checked by the isolated executor.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Inputs {
    pub source: String,
    pub entry: String,
    pub input: String,
    pub policy: Value,
    pub initial: Value,
    pub choices: Value,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Header {
    schema: u32,
    identity: Identity,
    models: BTreeSet<String>,
    inputs: Option<Inputs>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Eligibility {
    Complete,
    Sampled,
    Withheld,
    Truncated,
    RecorderFailed,
    SecretDependent,
    Invalid,
    Incompatible,
    Denied,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Capture {
    Dedicated,
    Sampled,
    Withheld,
    SecretDependent,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Strict,
    Experiment,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub site: String,
    pub task: u64,
    pub tick: u64,
    pub attempt: u64,
    pub arguments: Value,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Observation {
    pub request: Request,
    pub outcome: Value,
    pub state: Value,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    event: usize,
    previous: String,
    observation: Observation,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Trailer {
    events: usize,
    last: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Recording {
    header: Header,
    capture: Capture,
    records: Vec<Record>,
    trailer: Option<Trailer>,
}

impl Recording {
    pub fn decode(input: &[u8]) -> Result<Self, Eligibility> {
        if input.len() > MAX_BYTES {
            return Err(Eligibility::Invalid);
        }
        serde_json::from_slice(input).map_err(|error| {
            if error.is_eof() {
                Eligibility::Truncated
            } else {
                Eligibility::Invalid
            }
        })
    }

    pub fn identity(&self) -> &Identity {
        &self.header.identity
    }

    pub fn models(&self) -> &BTreeSet<String> {
        &self.header.models
    }

    /// Return inputs and observations only after checking the dedicated
    /// channel, all links, the trailer, and runtime/model admission.
    pub fn verify(
        &self,
        current: &Identity,
        supported_models: &BTreeSet<String>,
        mode: Mode,
    ) -> Result<Verified<'_>, Eligibility> {
        if self.header.schema != SCHEMA || self.records.len() > MAX_EVENTS {
            return Err(Eligibility::Invalid);
        }
        match self.capture {
            Capture::Sampled => return Err(Eligibility::Sampled),
            Capture::Withheld => return Err(Eligibility::Withheld),
            Capture::SecretDependent => return Err(Eligibility::SecretDependent),
            Capture::Failed => return Err(Eligibility::RecorderFailed),
            Capture::Dedicated => {}
        }
        let inputs = self.header.inputs.as_ref().ok_or(Eligibility::Withheld)?;
        let trailer = self.trailer.as_ref().ok_or(Eligibility::Truncated)?;
        if trailer.events > self.records.len() {
            return Err(Eligibility::Truncated);
        }
        if trailer.events != self.records.len() {
            return Err(Eligibility::Invalid);
        }
        let budget = MAX_BYTES - FRAMING_BYTES;
        let (mut last, size) = digest(&self.header, budget)?;
        let mut remaining = budget - size;
        for (index, record) in self.records.iter().enumerate() {
            if record.event != index + 1 || record.previous != last {
                return Err(Eligibility::Invalid);
            }
            let limit = remaining.checked_sub(1).ok_or(Eligibility::Invalid)?;
            let (hash, bytes) = digest(record, limit)?;
            last = hash;
            remaining = limit - bytes;
        }
        if trailer.last != last {
            return Err(Eligibility::Invalid);
        }
        let original = &self.header.identity;
        if (mode == Mode::Strict && original.build != current.build)
            || original.dependencies != current.dependencies
            || original.target != current.target
            || original.runtime != current.runtime
            || original.numerics != current.numerics
            || !self.header.models.is_subset(supported_models)
        {
            return Err(Eligibility::Incompatible);
        }
        Ok(Verified {
            inputs,
            models: &self.header.models,
            records: &self.records,
        })
    }
}

pub struct Verified<'a> {
    pub inputs: &'a Inputs,
    pub models: &'a BTreeSet<String>,
    records: &'a [Record],
}

impl<'a> Verified<'a> {
    pub fn observations(&self) -> impl ExactSizeIterator<Item = &'a Observation> {
        self.records.iter().map(|record| &record.observation)
    }
}

/// Capture every observation independently of any diagnostic sampler. When
/// full, retain a bounded prefix without a completion trailer. A caller's
/// result is independent of recorder limits or sink failure.
pub struct Recorder {
    recording: Recording,
    last: String,
    remaining: usize,
    truncated: bool,
}

impl Recorder {
    pub fn new(identity: Identity, models: BTreeSet<String>, inputs: Inputs) -> Self {
        let mut header = Header {
            schema: SCHEMA,
            identity,
            models,
            inputs: Some(inputs),
        };
        let budget = MAX_BYTES - FRAMING_BYTES;
        let (capture, last, remaining) = match digest(&header, budget) {
            Ok((hash, size)) => (Capture::Dedicated, hash, budget - size),
            Err(_) => {
                // The rejected payload must not remain in a bounded artifact.
                header.inputs = None;
                header.identity = Identity::current();
                header.models.clear();
                (Capture::Failed, String::new(), 0)
            }
        };
        Self {
            recording: Recording {
                header,
                capture,
                records: Vec::new(),
                trailer: None,
            },
            last,
            remaining,
            truncated: false,
        }
    }

    pub fn push(&mut self, observation: Observation) {
        if !matches!(self.recording.capture, Capture::Dedicated) || self.truncated {
            return;
        }
        if self.recording.records.len() == MAX_EVENTS || self.remaining == 0 {
            self.truncated = true;
            return;
        }
        let record = Record {
            event: self.recording.records.len() + 1,
            previous: self.last.clone(),
            observation,
        };
        let Ok((last, bytes)) = digest(&record, self.remaining - 1) else {
            self.truncated = true;
            return;
        };
        self.remaining -= bytes + 1;
        self.last = last;
        self.recording.records.push(record);
    }

    pub fn sink_failed(&mut self) {
        self.recording.capture = Capture::Failed;
    }

    pub fn finish(mut self) -> Recording {
        if matches!(self.recording.capture, Capture::Dedicated) && !self.truncated {
            self.recording.trailer = Some(Trailer {
                events: self.recording.records.len(),
                last: self.last,
            });
        }
        self.recording
    }
}

impl Channel for Recorder {
    fn active(&self) -> bool {
        matches!(self.recording.capture, Capture::Dedicated) && !self.truncated
    }

    fn before(&mut self, _request: &Request) -> Result<(), ExecutionFailure> {
        Ok(())
    }

    fn after(&mut self, observation: Observation) -> Result<(), ExecutionFailure> {
        self.push(observation);
        Ok(())
    }
}

pub(crate) fn state_key(state: &impl Serialize) -> String {
    digest(state, usize::MAX)
        .expect("model state is serializable")
        .0
}

fn digest(value: &impl Serialize, budget: usize) -> Result<(String, usize), Eligibility> {
    struct Sink {
        hash: blake3::Hasher,
        remaining: usize,
    }
    impl io::Write for Sink {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.remaining = self
                .remaining
                .checked_sub(bytes.len())
                .ok_or(io::ErrorKind::FileTooLarge)?;
            self.hash.update(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut sink = Sink {
        hash: blake3::Hasher::new(),
        remaining: budget,
    };
    serde_json::to_writer(&mut sink, value).map_err(|_| Eligibility::Invalid)?;
    Ok((
        sink.hash.finalize().to_hex().to_string(),
        budget - sink.remaining,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fixture() -> (Identity, BTreeSet<String>, Recorder) {
        let identity = Identity::current();
        let models = BTreeSet::from(["text-files/1".to_owned()]);
        let recorder = Recorder::new(
            identity.clone(),
            models.clone(),
            Inputs {
                source: "main() ← ()".into(),
                entry: "main".into(),
                input: "".into(),
                policy: json!({}),
                initial: json!({"file": "version=1"}),
                choices: json!([]),
            },
        );
        (identity, models, recorder)
    }

    fn event() -> Observation {
        Observation {
            request: Request {
                site: "read".into(),
                task: 0,
                tick: 0,
                attempt: 1,
                arguments: json!(["file"]),
            },
            outcome: json!("version=1"),
            state: json!({"file": "version=1"}),
        }
    }

    #[test]
    fn seal_checks_inputs_order_links_and_trailer() {
        let (identity, models, mut recorder) = fixture();
        recorder.push(event());
        recorder.push(event());
        let bytes = serde_json::to_vec(&recorder.finish()).unwrap();
        let mut recording = Recording::decode(&bytes).unwrap();
        let verified = recording.verify(&identity, &models, Mode::Strict).unwrap();
        assert_eq!(verified.observations().len(), 2);
        assert_eq!(verified.observations().next(), Some(&event()));
        let verify =
            |recording: &Recording| recording.verify(&identity, &models, Mode::Strict).err();
        recording.records.swap(0, 1);
        assert_eq!(verify(&recording), Some(Eligibility::Invalid));
        recording.records.swap(0, 1);
        recording.header.inputs.as_mut().unwrap().initial = json!({});
        assert_eq!(verify(&recording), Some(Eligibility::Invalid));
        recording.records.pop();
        assert_eq!(verify(&recording), Some(Eligibility::Truncated));
        assert_eq!(
            Recording::decode(&bytes[..bytes.len() - 1]).err(),
            Some(Eligibility::Truncated)
        );
    }

    #[test]
    fn ineligible_channels_never_unlock_inputs() {
        let (identity, models, recorder) = fixture();
        let mut recording = recorder.finish();
        for (capture, class) in [
            (Capture::Sampled, Eligibility::Sampled),
            (Capture::Withheld, Eligibility::Withheld),
            (Capture::SecretDependent, Eligibility::SecretDependent),
            (Capture::Failed, Eligibility::RecorderFailed),
        ] {
            recording.capture = capture;
            assert_eq!(
                recording.verify(&identity, &models, Mode::Experiment).err(),
                Some(class)
            );
        }
    }

    #[test]
    fn build_change_is_experiment_only_and_models_remain_required() {
        let (mut current, models, recorder) = fixture();
        let recording = recorder.finish();
        current.build = "other build".into();
        assert_eq!(
            recording.verify(&current, &models, Mode::Strict).err(),
            Some(Eligibility::Incompatible)
        );
        assert!(
            recording
                .verify(&current, &models, Mode::Experiment)
                .is_ok()
        );
        assert_eq!(
            recording
                .verify(&current, &BTreeSet::new(), Mode::Experiment)
                .err(),
            Some(Eligibility::Incompatible)
        );
        current.dependencies = "other dependencies".into();
        assert_eq!(
            recording.verify(&current, &models, Mode::Experiment).err(),
            Some(Eligibility::Incompatible)
        );
    }

    #[test]
    fn limits_and_sink_failure_invalidate_without_growing_the_artifact() {
        let (identity, models, mut recorder) = fixture();
        for _ in 0..=MAX_EVENTS {
            recorder.push(event());
        }
        let recording = recorder.finish();
        assert_eq!(recording.records.len(), MAX_EVENTS);
        assert!(serde_json::to_vec(&recording).unwrap().len() <= MAX_BYTES);
        assert_eq!(
            recording.verify(&identity, &models, Mode::Strict).err(),
            Some(Eligibility::Truncated)
        );
        let (_, _, mut recorder) = fixture();
        let mut oversized = event();
        oversized.outcome = json!("x".repeat(MAX_BYTES));
        recorder.push(oversized);
        assert!(recorder.recording.records.is_empty());
        recorder.sink_failed();
        assert_eq!(
            recorder
                .finish()
                .verify(&identity, &models, Mode::Strict)
                .err(),
            Some(Eligibility::RecorderFailed)
        );
    }
}
