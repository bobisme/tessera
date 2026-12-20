//! Read-only projections of authorized, untimed integer snapshots.
use super::{
    CapturePolicy, Classification, Dictionary, Location, Mode, Work, WorkKind,
    events::{self, Application, Event, Id, MetadataRecorder, Recording, Run, TraceReport, code},
};
use serde::Serialize;
use std::path::{Path, PathBuf};

pub struct Snapshot {
    dictionary: Dictionary,
    run: Run,
    summary: TraceReport,
    paths: Vec<PathBuf>,
    evidence: Evidence,
}

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Evidence {
    Observed,
    Reconstructed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Ok,
    Arithmetic,
    Bounds,
    PredicateEvaluation,
    Precondition,
    Postcondition,
    UnknownFailure,
}

impl Outcome {
    fn from_code(code: u32) -> Self {
        use code::outcome::*;
        match code {
            OK => Self::Ok,
            ARITHMETIC => Self::Arithmetic,
            BOUNDS => Self::Bounds,
            PREDICATE_EVALUATION => Self::PredicateEvaluation,
            PRECONDITION => Self::Precondition,
            POSTCONDITION => Self::Postcondition,
            _ => Self::UnknownFailure,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct Attempt<'a> {
    pub event: Id,
    pub work: usize,
    pub kind: WorkKind,
    pub outcome: Outcome,
    pub failed: bool,
    pub sources: Vec<SourceLink<'a>>,
}

#[derive(Debug, Serialize)]
pub struct SourceLink<'a> {
    pub path: &'a str,
    pub snapshot: &'a str,
    pub location: &'a Location,
}

#[derive(Debug, Serialize)]
pub struct Admission {
    pub event: Id,
    pub outcome: Outcome,
}

#[derive(Debug, Serialize)]
pub struct View<'a> {
    pub version: u32,
    pub evidence: Evidence,
    pub run: &'a str,
    pub dictionary: &'a str,
    pub mode: Mode,
    pub static_work: &'a [Work],
    pub static_operations: Vec<OperationFact<'a>>,
    pub attempts: Vec<Attempt<'a>>,
    pub admission: Option<Admission>,
    pub summary: &'a TraceReport,
}

#[derive(Debug, Serialize)]
pub struct OperationFact<'a> {
    pub id: usize,
    pub kind: Option<&'static str>,
    pub inputs: &'a [usize],
    pub output: usize,
}

// Tessera's scalar interpreter accepts one JSON value per argument. Keep
// this typed projection aligned with edition 1's std.observe aliases.
#[derive(Debug, Serialize)]
pub struct TesseraSnapshot {
    pub complete: bool,
    pub application: &'static str,
    pub evidence: Evidence,
    pub attempts: Vec<TesseraAttempt>,
    pub failed: Vec<bool>,
}

#[derive(Debug, Serialize)]
pub struct TesseraAttempt {
    pub work: usize,
    pub kind: WorkKind,
    pub outcome: Outcome,
    pub failed: bool,
}

impl Snapshot {
    /// The host classifies the metadata, including whether events are present
    /// and their order. This authorizes no file loading or source disclosure.
    pub fn read(
        bytes: &[u8],
        salvage: bool,
        policy: CapturePolicy,
        metadata: Classification,
    ) -> Result<Self, &'static str> {
        policy.check_metadata(metadata)?;
        let (run, dictionary, summary) = events::read_trace(bytes, salvage)?;
        Ok(Self {
            dictionary,
            run,
            summary,
            paths: vec![],
            evidence: Evidence::Observed,
        })
    }

    pub fn summary(&self) -> &TraceReport {
        &self.summary
    }

    fn attempt_rows(&self) -> impl Iterator<Item = (&Event, &Work, Outcome)> {
        self.run
            .events
            .iter()
            .filter(|event| event.kind == code::kind::ATTEMPT)
            .map(|event| {
                let index = self
                    .dictionary
                    .work
                    .binary_search_by_key(&(event.work as usize), |work| work.id)
                    .expect("validated work");
                let outcome = Outcome::from_code(event.outcome);
                (event, &self.dictionary.work[index], outcome)
            })
    }

    fn failure_sources(&self, work: &Work) -> Vec<SourceLink<'_>> {
        let Some(sources) = &self.dictionary.sources else {
            return vec![];
        };
        let operations = work
            .operations
            .iter()
            .filter_map(|&op| self.dictionary.operations.get(op.checked_sub(1)?))
            .filter_map(|op| op.origin);
        let contract = work
            .contract
            .and_then(|id| self.dictionary.contracts.get(id)?.origin);
        operations
            .chain(contract)
            .filter_map(|id| {
                let site = sources.sites.get(id)?;
                Some(SourceLink {
                    path: self.paths.get(site.snapshot)?.to_str()?,
                    snapshot: &sources.snapshots.get(site.snapshot)?.exact_bytes,
                    location: &site.location,
                })
            })
            .collect()
    }

    pub fn view(&self) -> View<'_> {
        let attempts = self
            .attempt_rows()
            .map(|(event, work, outcome)| {
                let failed = outcome != Outcome::Ok;
                Attempt {
                    event: event.id,
                    work: work.id,
                    kind: work.kind,
                    outcome,
                    failed,
                    sources: if failed {
                        self.failure_sources(work)
                    } else {
                        vec![]
                    },
                }
            })
            .collect();
        let admission = self
            .run
            .events
            .iter()
            .find(|event| event.kind == code::kind::ADMISSION)
            .map(|event| Admission {
                event: event.id,
                outcome: Outcome::from_code(event.outcome),
            });
        View {
            version: 1,
            evidence: self.evidence,
            run: &self.run.header.run,
            dictionary: &self.dictionary.id,
            mode: self.dictionary.specialization.mode,
            static_work: &self.dictionary.work,
            static_operations: self
                .dictionary
                .operations
                .iter()
                .map(|op| OperationFact {
                    id: op.id,
                    kind: operation_kind(&op.kind),
                    inputs: &op.inputs,
                    output: op.output,
                })
                .collect(),
            attempts,
            admission,
            summary: &self.summary,
        }
    }

    pub fn tessera_snapshot(&self) -> TesseraSnapshot {
        let attempts: Vec<_> = self
            .attempt_rows()
            .map(|(_, work, outcome)| TesseraAttempt {
                work: work.id,
                kind: work.kind,
                outcome,
                failed: outcome != Outcome::Ok,
            })
            .collect();
        let failed = attempts.iter().map(|attempt| attempt.failed).collect();
        TesseraSnapshot {
            complete: self.summary.complete,
            application: match self.summary.application {
                Some(Application::Ok) => "ok",
                Some(Application::Failed) => "failed",
                _ => "unknown",
            },
            evidence: self.evidence,
            attempts,
            failed,
        }
    }
}

fn operation_kind(kind: &str) -> Option<&'static str> {
    // Project closed labels, never arbitrary strings from an uploaded file.
    match kind {
        "keys_by_count" => Some("keys_by_count"),
        "select_rank" => Some("select_rank"),
        "indexed_sum" => Some("indexed_sum"),
        _ => crate::catalogue::find(kind)
            .find(|primitive| primitive.name == kind)
            .map(|primitive| primitive.name),
    }
}

/// A new checked CPU execution, prepared before reading application inputs.
/// Source links use only the in-memory snapshot that produced the graph.
pub struct Explain {
    graph: crate::Graph,
    dictionary: Dictionary,
    reconstruction: Option<Dictionary>,
    paths: Vec<PathBuf>,
}

/// Classifications established by the caller for all run metadata (including
/// an optional reference execution) and, separately, the full source closure
/// and its paths. The caller must authorize loading the program independently.
#[derive(Clone, Copy)]
pub struct Access {
    pub policy: CapturePolicy,
    pub metadata: Classification,
    pub source: Classification,
}

impl Explain {
    pub fn prepare(
        path: &Path,
        only: Option<&str>,
        edition: Option<&str>,
        access: Access,
        reconstruct: bool,
    ) -> Result<Self, String> {
        let loaded = super::load_graph(
            path,
            only,
            edition,
            Mode::Optimized,
            access.policy,
            access.metadata,
            access.source,
        )?;
        let reconstruction = reconstruct
            .then(|| loaded.graph.execution_dictionary(Mode::Reference))
            .transpose()?;
        Ok(Self {
            graph: loaded.graph,
            dictionary: loaded.dictionary,
            reconstruction,
            paths: loaded.paths,
        })
    }

    /// Execute an optimized run once. An explicitly prepared reconstruction
    /// executes this pure graph separately in reference mode with the same
    /// input. Neither run exposes application values or rendered diagnostics.
    pub fn run(self, input: Vec<i64>, capacity: usize) -> Result<Explanation, String> {
        let observed = MetadataRecorder::with_dictionary(&self.graph, self.dictionary, capacity)?;
        let reference = self
            .reconstruction
            .map(|dict| MetadataRecorder::with_dictionary(&self.graph, dict, capacity))
            .transpose()?;
        let reference_input = reference.as_ref().map(|_| input.clone());
        let (_, recording) = observed.run_with(input, |_| ());
        let observed = project(recording, self.paths, Evidence::Observed)?;
        let reconstructed = reference
            .zip(reference_input)
            .map(|(recorder, input)| {
                let (_, recording) = recorder.run_with(input, |_| ());
                project(recording, vec![], Evidence::Reconstructed)
            })
            .transpose()?;
        Ok(Explanation {
            observed,
            reconstructed,
        })
    }
}

pub struct Explanation {
    pub observed: Snapshot,
    pub reconstructed: Option<Snapshot>,
}

fn project(
    recording: Recording,
    paths: Vec<PathBuf>,
    evidence: Evidence,
) -> Result<Snapshot, String> {
    let run = Run {
        header: recording.header,
        events: recording.events,
        trailer: Some(recording.trailer),
        truncated: false,
        unknown_required: false,
    };
    let summary = events::trace_report(&run)?;
    Ok(Snapshot {
        dictionary: recording.dictionary,
        run,
        summary,
        paths,
        evidence,
    })
}
