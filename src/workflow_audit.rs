//! Source-linked reads of a local workflow's journal, exact transition
//! transcript, and lossy diagnostics. The journal alone drives recovery.

use crate::journal::{self, Command, Commit, Identity, Journal, Transition};
use serde::{Deserialize, Serialize};
use std::{io, ops::Range, path::Path};

const FORMAT: u32 = 1;
const ATTEMPT_PREFIX: &str = "workflow-audit/v1/";
pub const MAX_TRACE_EVENTS: usize = 4096;
pub const MAX_REPLAY_EVENTS: usize = 4096;
pub const MAX_REPLAY_BYTES: usize = 1024 * 1024;

/// Location in a pinned, public source snapshot. `file` is a logical name
/// assigned by the host, never a file the query API will open.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceSite {
    file: String,
    snapshot: String,
    bytes: Range<usize>,
}

impl SourceSite {
    pub fn new(file: &str, source: &str, bytes: Range<usize>) -> Option<Self> {
        if file.is_empty() || bytes.is_empty() || source.get(bytes.clone()).is_none() {
            return None;
        }
        Some(Self {
            file: file.into(),
            snapshot: digest(source.as_bytes()),
            bytes,
        })
    }

    pub fn file(&self) -> &str {
        &self.file
    }

    pub fn snapshot(&self) -> &str {
        &self.snapshot
    }

    pub fn bytes(&self) -> Range<usize> {
        self.bytes.clone()
    }

    /// Resolve only against the source snapshot the host pinned.
    pub fn resolve<'a>(&self, source: &'a str) -> Option<&'a str> {
        (digest(source.as_bytes()) == self.snapshot)
            .then(|| source.get(self.bytes.clone()))
            .flatten()
    }

    fn valid(&self) -> bool {
        !self.file.is_empty()
            && !self.bytes.is_empty()
            && blake3::Hash::from_hex(&self.snapshot).is_ok()
    }
}

/// Envelope for an ordinary journal command payload. The application still
/// owns the request codec and the recovery policy.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Operation {
    pub source: SourceSite,
    pub request: Vec<u8>,
}

impl Operation {
    pub fn encode(&self) -> Result<Vec<u8>, serde_json::Error> {
        serde_json::to_vec(&(FORMAT, self))
    }

    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let (format, operation): (u32, Self) = serde_json::from_slice(bytes).ok()?;
        (format == FORMAT && operation.source.valid()).then_some(operation)
    }
}

/// A single persisted fact about an attempt. `Observed` may still carry an
/// ambiguous provider outcome; `Reconciled` records a later decision.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Started,
    Observed,
    Reconciled,
}

impl Phase {
    fn tag(self) -> &'static str {
        match self {
            Self::Started => "started",
            Self::Observed => "observed",
            Self::Reconciled => "reconciled",
        }
    }
}

/// Envelope for an ordinary journal event, committed with the resulting
/// workflow state. A retry uses a new attempt ID under the original operation.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AttemptEvent {
    pub operation_id: String,
    pub attempt_id: String,
    pub phase: Phase,
    pub data: Vec<u8>,
}

impl AttemptEvent {
    pub fn event_id(&self) -> String {
        format!(
            "{}/{}",
            attempt_namespace(&self.operation_id, &self.attempt_id),
            self.phase.tag(),
        )
    }

    pub fn encode(&self) -> Result<Vec<u8>, serde_json::Error> {
        serde_json::to_vec(&(FORMAT, self))
    }

    pub fn decode(event_id: &str, bytes: &[u8]) -> Option<Self> {
        let (format, event): (u32, Self) = serde_json::from_slice(bytes).ok()?;
        (format == FORMAT
            && valid_id(&event.operation_id)
            && valid_id(&event.attempt_id)
            && event.event_id() == event_id)
            .then_some(event)
    }
}

fn event_namespace(operation_id: &str) -> String {
    format!("{ATTEMPT_PREFIX}{}", digest(operation_id.as_bytes()))
}

fn attempt_namespace(operation_id: &str, attempt_id: &str) -> String {
    format!(
        "{}/{}",
        event_namespace(operation_id),
        digest(attempt_id.as_bytes())
    )
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && !id.contains('\0')
}

fn digest(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

/// The host constructs a grant for an authenticated requester and one workflow.
/// Only public information, including control dependencies and existence, may
/// be admitted. Treat all fields as explicit grants; the default denies all.
#[derive(Clone, Copy, Default)]
pub struct Grants {
    pub journal: bool,
    pub replay: bool,
    pub trace: bool,
}

pub struct Access<'a> {
    workflow_id: &'a str,
    grants: Grants,
}

impl<'a> Access<'a> {
    pub fn new(workflow_id: &'a str, grants: Grants) -> Self {
        Self {
            workflow_id,
            grants,
        }
    }

    pub(crate) fn check_journal(&self, workflow_id: &str) -> Result<(), Refusal> {
        if self.workflow_id != workflow_id || !self.grants.journal {
            return Err(Refusal::Denied);
        }
        Ok(())
    }

    pub(crate) fn allows_trace(&self) -> bool {
        self.grants.trace
    }
}

pub struct Selector<'a> {
    pub workflow_id: &'a str,
    pub operation_id: &'a str,
    /// When supplied, restrict the result to this attempt and its parent intent.
    pub attempt_id: Option<&'a str>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct EventRef {
    pub revision: i64,
    pub operation_id: String,
    #[serde(flatten)]
    pub kind: EventKind,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EventKind {
    Intent { ordinal: i64 },
    Attempt { attempt_id: String, phase: Phase },
}

impl EventRef {
    pub(crate) fn matches(&self, selector: &Selector<'_>) -> bool {
        self.operation_id == selector.operation_id
            && match (&self.kind, selector.attempt_id) {
                (EventKind::Attempt { attempt_id, .. }, Some(id)) => attempt_id == id,
                _ => true,
            }
    }
}

#[derive(PartialEq, Eq)]
struct Link {
    event: EventRef,
    digest: String,
}

impl Link {
    fn intent(revision: i64, ordinal: i64, operation_id: &str, payload: &[u8]) -> Self {
        Self {
            event: EventRef {
                revision,
                operation_id: operation_id.into(),
                kind: EventKind::Intent { ordinal },
            },
            digest: digest(payload),
        }
    }

    fn attempt(revision: i64, attempt: AttemptEvent, event: &[u8]) -> Self {
        Self {
            event: EventRef {
                revision,
                operation_id: attempt.operation_id,
                kind: EventKind::Attempt {
                    attempt_id: attempt.attempt_id,
                    phase: attempt.phase,
                },
            },
            digest: digest(event),
        }
    }
}

fn links(revision: i64, change: &Transition<'_>) -> impl Iterator<Item = Link> {
    let attempt = change
        .event_id
        .starts_with(ATTEMPT_PREFIX)
        .then(|| AttemptEvent::decode(change.event_id, change.event))
        .flatten()
        .map(|event| Link::attempt(revision, event, change.event));
    attempt
        .into_iter()
        .chain(
            change
                .commands
                .iter()
                .enumerate()
                .filter_map(move |(ordinal, command)| {
                    Operation::decode(command.payload).map(|_| {
                        Link::intent(
                            revision,
                            ordinal as i64,
                            command.operation_id,
                            command.payload,
                        )
                    })
                }),
        )
}

/// Per-workflow bounded diagnostics. Retains the oldest pending observations;
/// drain or rotate it according to the host's independent trace retention policy.
pub struct Trace {
    workflow_id: String,
    capacity: usize,
    events: Vec<Link>,
    dropped: u64,
}

impl Trace {
    pub fn new(workflow_id: &str, capacity: usize) -> Self {
        let capacity = capacity.min(MAX_TRACE_EVENTS);
        Self {
            workflow_id: workflow_id.into(),
            capacity,
            events: Vec::with_capacity(capacity),
            dropped: 0,
        }
    }

    /// Call after a successful commit. Duplicate delivery adds no observation.
    pub fn record(&mut self, change: &Transition<'_>, commit: Commit) {
        if let Commit::Applied { revision } = commit
            && self.workflow_id == change.workflow_id
        {
            for link in links(revision, change) {
                if self.events.len() == self.capacity {
                    self.dropped = self.dropped.saturating_add(1);
                } else {
                    self.events.push(link);
                }
            }
        }
    }

    /// Forget retained records and count the removal as loss.
    pub fn discard(&mut self) {
        self.dropped = self.dropped.saturating_add(self.events.len() as u64);
        self.events.clear();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Refusal {
    Denied,
    Missing,
    Unlinked,
    Incomplete,
    Invalid,
    Incompatible,
    Storage,
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "workflow audit: {self:?}")
    }
}

impl std::error::Error for Refusal {}

#[derive(Debug, Serialize)]
pub struct View {
    pub workflow_id: String,
    pub source: SourceSite,
    pub journal: Vec<EventRef>,
    pub replay: Result<Vec<EventRef>, Refusal>,
    pub trace: Result<TraceView, Refusal>,
}

#[derive(Debug, Serialize)]
pub struct TraceView {
    pub events: Vec<EventRef>,
    /// Capacity and explicit discard loss for this workflow's trace session.
    pub dropped: u64,
}

/// Read a source-linked operation or attempt. Journal admission precedes all
/// lookups; unavailable or ungranted optional channels remain separate.
pub fn query(
    journal: &mut Journal,
    access: &Access<'_>,
    selector: Selector<'_>,
    replay: Option<&Replay>,
    trace: Option<&Trace>,
) -> Result<View, Refusal> {
    access.check_journal(selector.workflow_id)?;
    let workflow_id = selector.workflow_id;
    let intent = journal
        .command_intent(workflow_id, selector.operation_id)
        .map_err(|_| Refusal::Storage)?
        .ok_or(Refusal::Missing)?;
    let operation = Operation::decode(&intent.payload).ok_or(Refusal::Unlinked)?;
    let namespace = match selector.attempt_id {
        Some(attempt_id) => attempt_namespace(selector.operation_id, attempt_id),
        None => event_namespace(selector.operation_id),
    };
    let attempts = journal
        .events_in_range(
            workflow_id,
            &format!("{namespace}/"),
            &format!("{namespace}0"),
        )
        .map_err(|_| Refusal::Storage)?;
    let parent = Link::intent(
        intent.revision,
        intent.ordinal,
        &intent.operation_id,
        &intent.payload,
    );
    let mut committed = vec![parent];
    for row in attempts {
        let event = AttemptEvent::decode(&row.id, &row.bytes).ok_or(Refusal::Invalid)?;
        if event.operation_id != selector.operation_id || row.revision <= intent.revision {
            return Err(Refusal::Invalid);
        }
        let link = Link::attempt(row.revision, event, &row.bytes);
        if !link.event.matches(&selector) {
            return Err(Refusal::Invalid);
        }
        committed.push(link);
    }
    if selector.attempt_id.is_some() && committed.len() == 1 {
        return Err(Refusal::Missing);
    }
    let replay = (|| {
        if !access.grants.replay {
            return Err(Refusal::Denied);
        }
        let replay = replay
            .filter(|replay| replay.workflow_id == workflow_id)
            .ok_or(Refusal::Missing)?;
        replay.verify()?;
        replay.check_identity(journal)?;
        if replay.records.len() as i64
            != journal
                .head_revision(workflow_id)
                .map_err(|_| Refusal::Storage)?
        {
            return Err(Refusal::Incomplete);
        }
        let mut linked = Vec::new();
        for (index, recorded) in replay.records.iter().enumerate() {
            let commands = recorded.commands();
            let change = recorded.transition(workflow_id, &commands, index as i64);
            linked.extend(
                links(index as i64 + 1, &change).filter(|link| link.event.matches(&selector)),
            );
        }
        if linked != committed {
            return Err(Refusal::Invalid);
        }
        Ok(linked.into_iter().map(|link| link.event).collect())
    })();
    let trace = (|| {
        if !access.grants.trace {
            return Err(Refusal::Denied);
        }
        let trace = trace
            .filter(|trace| trace.workflow_id == workflow_id)
            .ok_or(Refusal::Missing)?;
        Ok(TraceView {
            events: trace
                .events
                .iter()
                .filter(|link| {
                    committed
                        .binary_search_by_key(&link.event.revision, |row| row.event.revision)
                        .is_ok_and(|index| committed[index] == **link)
                })
                .map(|link| link.event.clone())
                .collect(),
            dropped: trace.dropped,
        })
    })();
    Ok(View {
        workflow_id: workflow_id.into(),
        source: operation.source,
        journal: committed.into_iter().map(|link| link.event).collect(),
        replay,
        trace,
    })
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RecordedTransition {
    event_id: String,
    event: Vec<u8>,
    state: Vec<u8>,
    commands: Vec<(String, Vec<u8>)>,
}

impl RecordedTransition {
    fn capture(change: &Transition<'_>) -> Self {
        Self {
            event_id: change.event_id.into(),
            event: change.event.to_vec(),
            state: change.state.to_vec(),
            commands: change
                .commands
                .iter()
                .map(|command| (command.operation_id.into(), command.payload.to_vec()))
                .collect(),
        }
    }

    fn commands(&self) -> Vec<Command<'_>> {
        self.commands
            .iter()
            .map(|(id, payload)| Command {
                operation_id: id,
                payload,
            })
            .collect()
    }

    fn transition<'a>(
        &'a self,
        workflow_id: &'a str,
        commands: &'a [Command<'a>],
        expected_revision: i64,
    ) -> Transition<'a> {
        Transition {
            workflow_id,
            expected_revision,
            event_id: &self.event_id,
            event: &self.event,
            state: &self.state,
            commands,
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Replay {
    format: u32,
    workflow_id: String,
    program: String,
    state_codec: String,
    records: Vec<RecordedTransition>,
    seal: Option<String>,
}

/// Dedicated transition capture, begun before the first commit of the workflow.
/// Use only with explicitly approved public test inputs, states and outcomes.
pub struct ReplayRecorder {
    replay: Replay,
    remaining: usize,
    incomplete: bool,
}

impl ReplayRecorder {
    pub fn new(workflow_id: &str, identity: Identity<'_>) -> Result<Self, Refusal> {
        let replay = Replay {
            format: FORMAT,
            workflow_id: workflow_id.into(),
            program: identity.program.into(),
            state_codec: identity.state_codec.into(),
            records: Vec::new(),
            seal: None,
        };
        // Room for the seal and JSON array separators.
        let remaining = MAX_REPLAY_BYTES - 64;
        let used = measure(&replay, remaining)?.0;
        Ok(Self {
            replay,
            remaining: remaining - used,
            incomplete: false,
        })
    }

    /// Record each newly applied input and its exact committed state and ordered
    /// requests. Recorder saturation never changes the commit result.
    pub fn record(&mut self, change: &Transition<'_>, commit: Commit) {
        let Commit::Applied { revision } = commit else {
            return;
        };
        if self.incomplete || self.replay.workflow_id != change.workflow_id {
            return;
        }
        if revision != self.replay.records.len() as i64 + 1
            || change.expected_revision != revision - 1
            || self.replay.records.len() == MAX_REPLAY_EVENTS
        {
            self.incomplete = true;
            return;
        }
        // Serialize borrowed bytes first so oversized transitions never get copied.
        let Some(limit) = self.remaining.checked_sub(1) else {
            self.incomplete = true;
            return;
        };
        if change.commands.len() > limit {
            self.incomplete = true;
            return;
        }
        #[derive(Serialize)]
        struct Borrowed<'a> {
            event_id: &'a str,
            event: &'a [u8],
            state: &'a [u8],
            commands: Vec<(&'a str, &'a [u8])>,
        }
        let view = Borrowed {
            event_id: change.event_id,
            event: change.event,
            state: change.state,
            commands: change
                .commands
                .iter()
                .map(|command| (command.operation_id, command.payload))
                .collect(),
        };
        let Ok((used, _)) = measure(&view, limit) else {
            self.incomplete = true;
            return;
        };
        self.remaining = limit - used;
        self.replay
            .records
            .push(RecordedTransition::capture(change));
    }

    /// Mark recorder interruption or loss. An interrupted prefix cannot seal.
    pub fn interrupted(&mut self) {
        self.incomplete = true;
    }

    /// Seal only if capture reached the actual durable head.
    pub fn finish(mut self, journal: &mut Journal) -> Result<Replay, Refusal> {
        self.replay.check_identity(journal)?;
        let revision = journal
            .head_revision(&self.replay.workflow_id)
            .map_err(|_| Refusal::Storage)?;
        if !self.incomplete && revision == self.replay.records.len() as i64 {
            self.replay.seal = Some(self.replay.digest()?);
        }
        Ok(self.replay)
    }
}

impl Replay {
    // Trusted host persistence APIs: the encoded transcript contains raw inputs
    // and states. Never hand its bytes to a metadata-only viewer.
    pub fn encode(&self) -> Result<Vec<u8>, serde_json::Error> {
        serde_json::to_vec(self)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, Refusal> {
        if bytes.len() > MAX_REPLAY_BYTES {
            return Err(Refusal::Invalid);
        }
        serde_json::from_slice(bytes).map_err(|error| {
            if error.is_eof() {
                Refusal::Incomplete
            } else {
                Refusal::Invalid
            }
        })
    }

    fn digest(&self) -> Result<String, Refusal> {
        measure(
            &(
                self.format,
                &self.workflow_id,
                &self.program,
                &self.state_codec,
                &self.records,
            ),
            MAX_REPLAY_BYTES,
        )
        .map(|(_, digest)| digest)
    }

    fn verify(&self) -> Result<(), Refusal> {
        if self.format != FORMAT || self.records.len() > MAX_REPLAY_EVENTS {
            return Err(Refusal::Invalid);
        }
        let seal = self.seal.as_ref().ok_or(Refusal::Incomplete)?;
        if *seal != self.digest()? {
            return Err(Refusal::Invalid);
        }
        Ok(())
    }

    fn check_identity(&self, journal: &mut Journal) -> Result<(), Refusal> {
        let identity = Identity {
            program: &self.program,
            state_codec: &self.state_codec,
        };
        if !journal
            .matches_identity(identity)
            .map_err(|_| Refusal::Storage)?
        {
            return Err(Refusal::Incompatible);
        }
        Ok(())
    }

    /// Apply every recorded transition to fresh SQLite storage without
    /// dispatching providers. The path must not exist. Incomplete, damaged or
    /// incompatible captures are refused before touching the destination.
    pub fn reproduce(
        &self,
        access: &Access<'_>,
        identity: Identity<'_>,
        destination: impl AsRef<Path>,
    ) -> Result<Journal, Refusal> {
        if !access.grants.replay || access.workflow_id != self.workflow_id {
            return Err(Refusal::Denied);
        }
        self.verify()?;
        if self.program != identity.program || self.state_codec != identity.state_codec {
            return Err(Refusal::Incompatible);
        }
        let mut journal = Journal::create(destination, identity).map_err(|_| Refusal::Storage)?;
        for (index, record) in self.records.iter().enumerate() {
            let expected_revision = index as i64;
            let commands = record.commands();
            let change = record.transition(&self.workflow_id, &commands, expected_revision);
            match journal.commit(change) {
                Ok(Commit::Applied { revision }) if revision == expected_revision + 1 => {}
                Ok(_) => return Err(Refusal::Invalid),
                Err(journal::Error::Sqlite(_) | journal::Error::Io(_)) => {
                    return Err(Refusal::Storage);
                }
                Err(_) => return Err(Refusal::Invalid),
            }
        }
        Ok(journal)
    }
}

fn measure(value: &impl Serialize, budget: usize) -> Result<(usize, String), Refusal> {
    struct Sink {
        remaining: usize,
        hash: blake3::Hasher,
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
        remaining: budget,
        hash: blake3::Hasher::new(),
    };
    serde_json::to_writer(&mut sink, value).map_err(|_| Refusal::Invalid)?;
    Ok((
        budget - sink.remaining,
        sink.hash.finalize().to_hex().to_string(),
    ))
}
