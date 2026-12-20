//! Destination-authorized, metadata-only JSON interchange. No transport.
use super::{
    CapturePolicy, Classification, Grant,
    events::{self, Application, Count, Event, Id, Run, code},
};
use serde::Serialize;
use std::{collections::BTreeSet, path::Path};

/// An independent host grant for one local file in a trusted directory.
/// Hosted callers must establish this grant from policy, never from a
/// requester-supplied destination alone.
pub struct DestinationGrant<'a> {
    path: &'a Path,
    grant: Grant,
}

impl<'a> DestinationGrant<'a> {
    pub fn new(path: &'a Path, grant: Grant) -> Self {
        Self { path, grant }
    }

    /// Check both the current read policy and the exact destination before
    /// reading the artifact. `metadata` classifies the projected numeric IDs,
    /// topology, collection health and outcomes, including what controls them.
    pub fn authorize(
        &self,
        requested: &Path,
        policy: CapturePolicy,
        metadata: Classification,
    ) -> Result<AuthorizedDestination<'a>, &'static str> {
        policy.check_metadata(metadata)?;
        if self.grant < Grant::Metadata
            || self.path.as_os_str() != requested.as_os_str()
            || self.path.file_name().is_none()
            || self.path.as_os_str() == "-"
        {
            return Err("trace export destination not authorized");
        }
        Ok(AuthorizedDestination(self.path))
    }
}

/// Prepared bytes are authorized only for this local destination. The host
/// must publish there privately and must not redirect or reuse the payload.
pub struct AuthorizedDestination<'a>(&'a Path);

#[derive(Clone, Copy)]
pub enum Input {
    LocalTrace,
    BinaryEvents,
}

impl AuthorizedDestination<'_> {
    pub fn path(&self) -> &Path {
        self.0
    }

    /// Validate the snapshot and serialize only the projected fields. No
    /// source dictionary, arbitrary labels, or source-derived hashes are copied.
    pub fn prepare(
        &self,
        bytes: &[u8],
        input: Input,
        salvage: bool,
    ) -> Result<Vec<u8>, &'static str> {
        let run = match input {
            Input::LocalTrace => events::read_trace(bytes, salvage)?.0,
            Input::BinaryEvents => events::decode(bytes)?,
        };
        if !salvage && (run.truncated || run.trailer.is_none()) {
            return Err("unsealed recording; use --salvage to export a valid prefix");
        }
        serde_json::to_vec(&project(&run)?).map_err(|_| "cannot encode trace export")
    }
}

#[derive(Serialize)]
struct Export {
    version: u32,
    events: Vec<EventFact>,
    spans: Vec<Span>,
    links: Vec<Link>,
    counters: Counters,
    collection: Collection,
    omissions: &'static [&'static str],
}

#[derive(Serialize)]
struct EventFact {
    id: Id,
    kind: Option<u32>,
    invocation: u32,
    work: u32,
    attempt: u32,
    outcome: Option<u32>,
}

impl From<&Event> for EventFact {
    fn from(event: &Event) -> Self {
        use code::{kind as k, outcome as o};
        Self {
            id: event.id,
            kind: match event.kind {
                k::BEGIN | k::END | k::USE | k::ATTEMPT | k::ENQUEUE | k::RESULT | k::ADMISSION => {
                    Some(event.kind)
                }
                _ => None,
            },
            invocation: event.invocation,
            work: event.work,
            attempt: event.attempt,
            outcome: match event.outcome {
                o::PENDING
                | o::OK
                | o::FAILED
                | o::TIMEOUT
                | o::ACCEPTED
                | o::ARITHMETIC
                | o::BOUNDS
                | o::PREDICATE_EVALUATION
                | o::PRECONDITION
                | o::POSTCONDITION
                | o::UNKNOWN_FAILURE => Some(event.outcome),
                _ => None,
            },
        }
    }
}

#[derive(Serialize)]
struct Span {
    begin: Id,
    end: Id,
}

#[derive(Serialize)]
struct Link {
    event: Id,
    role: u32,
    target: Id,
}

#[derive(Serialize)]
struct Counters {
    observed_events: Count,
    observed_attempts: Count,
    observed_consumers: Count,
    observed_results: Count,
}

#[derive(Serialize)]
struct Collection {
    complete: bool,
    application: Option<Application>,
    issues: BTreeSet<&'static str>,
    sequence_gaps: Count,
    unfinished: Vec<Id>,
    orphans: Vec<Id>,
    /// Keep every reported count and overflow bit, without copying names.
    loss: Option<Vec<Count>>,
}

fn project(run: &Run) -> Result<Export, &'static str> {
    let (mut spans, mut links) = (Vec::new(), Vec::new());
    let report = run.validate_with_links(|event, role, target| {
        if role == code::role::BEGIN {
            spans.push(Span {
                begin: target,
                end: event,
            });
        } else {
            links.push(Link {
                event,
                role,
                target,
            });
        }
    })?;
    let loss = run.trailer.as_ref().map(|trailer| {
        let mut counts: Vec<_> = trailer.loss.values().copied().collect();
        counts.sort_unstable_by_key(|count| (count.value, count.overflow));
        counts
    });
    Ok(Export {
        version: 1,
        events: run.events.iter().map(EventFact::from).collect(),
        spans,
        links,
        counters: Counters {
            observed_events: Count {
                value: run.events.len() as u64,
                overflow: false,
            },
            observed_attempts: report.attempts,
            observed_consumers: report.consumers,
            observed_results: report.results,
        },
        collection: Collection {
            complete: report.complete,
            application: report.application,
            issues: report.issues,
            sequence_gaps: report.gaps,
            unfinished: report.unfinished,
            orphans: report.orphans,
            loss,
        },
        omissions: &[
            "run_and_dictionary_identity",
            "graph_inventory_and_origins",
            "application_values_and_diagnostics",
            "labels_and_extensions",
            "clock_domains_and_timestamps_including_virtual_time",
            "proof_status",
            "replay_data",
        ],
    })
}
