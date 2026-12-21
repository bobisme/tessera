// Event-driven transitions for a single SQLite workflow writer. Application
// frames and commands are opaque public bytes owned by the pinned app codec.
use crate::journal::{self, Command, CommandIntent, Commit, Identity, Journal, Transition};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{fmt, path::Path};

const HEAD_FORMAT: &[u8] = b"TESWORKFLOW_HEAD\x01";
const DELIVERY_FORMAT: &[u8] = b"TESWORKFLOW_DELIVERY\x01";

#[derive(Debug)]
pub enum Error {
    Journal(journal::Error),
    Codec(serde_json::Error),
    Invalid(&'static str),
    Corrupt(&'static str),
    MissingWorkflow,
    WrongPhase,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Journal(error) => error.fmt(f),
            Self::Codec(error) => write!(f, "workflow encoding: {error}"),
            Self::Invalid(reason) => write!(f, "invalid workflow input: {reason}"),
            Self::Corrupt(reason) => write!(f, "corrupt workflow record: {reason}"),
            Self::MissingWorkflow => f.write_str("workflow does not exist"),
            Self::WrongPhase => f.write_str("workflow cannot checkpoint or finish in this phase"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Journal(error) => Some(error),
            Self::Codec(error) => Some(error),
            _ => None,
        }
    }
}

impl From<journal::Error> for Error {
    fn from(error: journal::Error) -> Self {
        Self::Journal(error)
    }
}

impl From<serde_json::Error> for Error {
    fn from(error: serde_json::Error) -> Self {
        Self::Codec(error)
    }
}

type Result<T> = std::result::Result<T, Error>;

/// Wait for a named signal, an absolute Unix deadline, or whichever wins.
/// At least one field must be set. A wait's token is the checkpoint revision.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WaitSpec {
    pub signal: Option<String>,
    pub deadline_unix_ns: Option<i64>,
}

impl WaitSpec {
    fn valid(&self) -> bool {
        match &self.signal {
            Some(signal) => valid_id(signal),
            None => self.deadline_unix_ns.is_some(),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Wake {
    Signal { name: String, payload: Vec<u8> },
    Deadline { deadline_unix_ns: i64 },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Phase {
    Running,
    Waiting { spec: WaitSpec, wait_revision: i64 },
    Ready { wait_revision: i64, wake: Wake },
    Cancelled { reason: String },
    Finished,
}

#[derive(Debug)]
pub struct State {
    pub workflow_id: String,
    pub revision: i64,
    pub frame: Vec<u8>,
    pub phase: Phase,
    /// Maximum clock sample committed for this workflow.
    pub observed_unix_ns: i64,
}

pub struct Recovery {
    pub workflows: Vec<State>,
    /// All committed command intents, not just those still awaiting dispatch.
    pub intents: Vec<CommandIntent>,
}

/// The same logical checkpoint or finish must reuse the same event ID,
/// revision, frame, wait (for checkpoints), and commands on retry.
pub struct Save<'a> {
    pub workflow_id: &'a str,
    pub expected_revision: i64,
    pub event_id: &'a str,
    pub now_unix_ns: i64,
    pub frame: &'a [u8],
    pub commands: &'a [Command<'a>],
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Signal {
        wait_revision: i64,
        name: String,
        payload: Vec<u8>,
    },
    Cancel {
        reason: String,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Disposition {
    Signalled,
    Cancelled,
    /// The deadline expired before or at receipt; the deadline wake committed.
    DeadlineWon,
    /// The signal did not match the current wait token and name.
    NoMatchingWait,
    /// Cancellation lost to a committed wake or a terminal state.
    TooLate,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Receipt {
    pub commit: Commit,
    pub disposition: Disposition,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Head {
    frame: Vec<u8>,
    phase: Phase,
    observed_unix_ns: i64,
}

impl Head {
    fn expire(&mut self) -> Option<i64> {
        if let Phase::Waiting {
            spec:
                WaitSpec {
                    deadline_unix_ns: Some(deadline_unix_ns),
                    ..
                },
            wait_revision,
        } = self.phase
            && self.observed_unix_ns >= deadline_unix_ns
        {
            self.phase = Phase::Ready {
                wait_revision,
                wake: Wake::Deadline { deadline_unix_ns },
            };
            return Some(wait_revision);
        }
        None
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Delivery {
    input: Input,
    disposition: Disposition,
}

pub struct Store {
    journal: Journal,
}

impl Store {
    pub fn create(path: impl AsRef<Path>, identity: Identity<'_>) -> Result<Self> {
        Ok(Self {
            journal: Journal::create(path, identity)?,
        })
    }

    /// Validate stored workflow envelopes while acquiring a new writer.
    /// The application must validate its opaque frames and command codecs.
    pub fn open(path: impl AsRef<Path>, identity: Identity<'_>) -> Result<Self> {
        let mut store = Self {
            journal: Journal::open(path, identity)?,
        };
        store.recover()?;
        Ok(store)
    }

    pub fn recover(&mut self) -> Result<Recovery> {
        let recovery = self.journal.recover()?;
        Ok(Recovery {
            workflows: recovery
                .workflows
                .into_iter()
                .map(decode_head)
                .collect::<Result<_>>()?,
            intents: recovery.intents,
        })
    }

    pub fn state(&mut self, workflow_id: &str) -> Result<Option<State>> {
        self.journal
            .state(workflow_id)?
            .map(decode_head)
            .transpose()
    }

    /// Save an initial (revision zero), running, or ready workflow. A wait
    /// and its resumable frame become visible in the same commit as commands.
    pub fn checkpoint(&mut self, save: Save<'_>, wait: Option<WaitSpec>) -> Result<Commit> {
        if wait.as_ref().is_some_and(|spec| !spec.valid()) {
            return Err(Error::Invalid("wait requires a valid signal or deadline"));
        }
        self.save(save, wait, false)
    }

    /// Commit the final public result and any final commands.
    pub fn finish(&mut self, save: Save<'_>) -> Result<Commit> {
        self.save(save, None, true)
    }

    fn save(&mut self, save: Save<'_>, wait: Option<WaitSpec>, finished: bool) -> Result<Commit> {
        check_ids(save.workflow_id, save.event_id)?;
        if save.expected_revision < 0 {
            return Err(Error::Invalid("expected revision must be nonnegative"));
        }
        let id = format!("save/1/{}", save.event_id);
        let commands: Vec<_> = save
            .commands
            .iter()
            .map(|command| (command.operation_id, command.payload))
            .collect();
        let request = serde_json::to_vec(&(
            save.expected_revision,
            save.frame,
            &wait,
            finished,
            commands,
        ))?;
        let fingerprint = blake3::hash(&request);
        let event = fingerprint.as_bytes();
        if let Some(revision) = self
            .journal
            .consumed_revision(save.workflow_id, &id, event)?
        {
            return Ok(Commit::AlreadyApplied { revision });
        }
        let current = self.state(save.workflow_id)?;
        let actual = current.as_ref().map_or(0, |state| state.revision);
        if actual != save.expected_revision {
            return Err(journal::Error::StaleRevision { actual }.into());
        }
        if let Some(state) = &current
            && !matches!(state.phase, Phase::Running | Phase::Ready { .. })
        {
            return Err(Error::WrongPhase);
        }
        let phase = match wait {
            Some(spec) => Phase::Waiting {
                spec,
                wait_revision: next_revision(actual)?,
            },
            None if finished => Phase::Finished,
            None => Phase::Running,
        };
        let head = Head {
            frame: save.frame.to_vec(),
            phase,
            observed_unix_ns: current.map_or(save.now_unix_ns, |state| {
                state.observed_unix_ns.max(save.now_unix_ns)
            }),
        };
        self.commit(save.workflow_id, actual, &id, event, &head, save.commands)
    }

    /// Durably handle input and retain its response for exact retries. A
    /// retry ignores the new clock sample and returns the original disposition.
    /// Missing workflows are errors and do not acknowledge the input.
    pub fn deliver(
        &mut self,
        workflow_id: &str,
        delivery_id: &str,
        now_unix_ns: i64,
        input: Input,
    ) -> Result<Receipt> {
        check_ids(workflow_id, delivery_id)?;
        if let Input::Signal {
            wait_revision,
            name,
            ..
        } = &input
            && (*wait_revision <= 0 || !valid_id(name))
        {
            return Err(Error::Invalid(
                "signal requires a positive wait token and valid name",
            ));
        }
        let id = format!("delivery/1/{delivery_id}");
        if let Some((revision, bytes)) = self.journal.consumed_event(workflow_id, &id)? {
            let delivery: Delivery = decode(DELIVERY_FORMAT, workflow_id, revision, &id, &bytes)?;
            if delivery.input != input {
                return Err(journal::Error::EventConflict.into());
            }
            return Ok(Receipt {
                commit: Commit::AlreadyApplied { revision },
                disposition: delivery.disposition,
            });
        }

        let (revision, mut head) = self.load(workflow_id, now_unix_ns)?;
        let disposition = if head.expire().is_some() {
            Disposition::DeadlineWon
        } else {
            match (&input, &head.phase) {
                (
                    Input::Signal {
                        wait_revision,
                        name,
                        payload,
                    },
                    Phase::Waiting {
                        spec,
                        wait_revision: active,
                    },
                ) if wait_revision == active && spec.signal.as_ref() == Some(name) => {
                    head.phase = Phase::Ready {
                        wait_revision: *wait_revision,
                        wake: Wake::Signal {
                            name: name.clone(),
                            payload: payload.clone(),
                        },
                    };
                    Disposition::Signalled
                }
                (Input::Signal { .. }, _) => Disposition::NoMatchingWait,
                (Input::Cancel { reason }, Phase::Running | Phase::Waiting { .. }) => {
                    head.phase = Phase::Cancelled {
                        reason: reason.clone(),
                    };
                    Disposition::Cancelled
                }
                (Input::Cancel { .. }, _) => Disposition::TooLate,
            }
        };
        let bytes = encode(
            DELIVERY_FORMAT,
            workflow_id,
            next_revision(revision)?,
            &id,
            &Delivery { input, disposition },
        )?;
        let commit = self.commit(workflow_id, revision, &id, &bytes, &head, &[])?;
        Ok(Receipt {
            commit,
            disposition,
        })
    }

    /// Promote a due timer to Ready, committing the wake once. There is no
    /// write for an idle poll. On restart, poll each waiting workflow again.
    pub fn advance(&mut self, workflow_id: &str, now_unix_ns: i64) -> Result<Option<Commit>> {
        let (revision, mut head) = self.load(workflow_id, now_unix_ns)?;
        let Some(wait_revision) = head.expire() else {
            return Ok(None);
        };
        let id = format!("timer/1/{wait_revision}");
        self.commit(workflow_id, revision, &id, &[], &head, &[])
            .map(Some)
    }

    fn load(&mut self, workflow_id: &str, now_unix_ns: i64) -> Result<(i64, Head)> {
        let state = self.state(workflow_id)?.ok_or(Error::MissingWorkflow)?;
        Ok((
            state.revision,
            Head {
                frame: state.frame,
                phase: state.phase,
                observed_unix_ns: state.observed_unix_ns.max(now_unix_ns),
            },
        ))
    }

    fn commit(
        &mut self,
        workflow_id: &str,
        revision: i64,
        id: &str,
        event: &[u8],
        head: &Head,
        commands: &[Command<'_>],
    ) -> Result<Commit> {
        let state = encode(HEAD_FORMAT, workflow_id, next_revision(revision)?, "", head)?;
        Ok(self.journal.commit(Transition {
            workflow_id,
            expected_revision: revision,
            event_id: id,
            event,
            state: &state,
            commands,
        })?)
    }
}

fn next_revision(revision: i64) -> Result<i64> {
    revision
        .checked_add(1)
        .ok_or(Error::Invalid("workflow revision overflow"))
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && !id.contains('\0')
}

fn check_ids(workflow_id: &str, input_id: &str) -> Result<()> {
    if !valid_id(workflow_id) || !valid_id(input_id) {
        return Err(Error::Invalid("workflow and input IDs are required"));
    }
    Ok(())
}

fn decode_head(record: journal::WorkflowState) -> Result<State> {
    let id = record.workflow_id;
    let revision = record.revision;
    if !valid_id(&id) {
        return Err(Error::Corrupt("invalid workflow ID"));
    }
    let head: Head = decode(HEAD_FORMAT, &id, revision, "", &record.state)?;
    let valid = match &head.phase {
        Phase::Waiting {
            spec,
            wait_revision,
        } => spec.valid() && (1..=revision).contains(wait_revision),
        Phase::Ready {
            wait_revision,
            wake,
        } => {
            (1..revision).contains(wait_revision)
                && match wake {
                    Wake::Signal { name, .. } => valid_id(name),
                    Wake::Deadline { deadline_unix_ns } => {
                        *deadline_unix_ns <= head.observed_unix_ns
                    }
                }
        }
        _ => true,
    };
    if !valid {
        return Err(Error::Corrupt("invalid wait or wake"));
    }
    Ok(State {
        workflow_id: id,
        revision,
        frame: head.frame,
        phase: head.phase,
        observed_unix_ns: head.observed_unix_ns,
    })
}

// Bind an envelope to its journal position to detect damaged or misplaced
// records. These checksums do not authenticate journal files.
fn digest(format: &[u8], workflow: &str, revision: i64, id: &str, body: &[u8]) -> blake3::Hash {
    let mut hash = blake3::Hasher::new();
    hash.update(format);
    hash.update(workflow.as_bytes());
    hash.update(b"\0");
    hash.update(&revision.to_le_bytes());
    hash.update(id.as_bytes());
    hash.update(b"\0");
    hash.update(body);
    hash.finalize()
}

fn encode(
    format: &[u8],
    workflow: &str,
    revision: i64,
    id: &str,
    value: &impl Serialize,
) -> Result<Vec<u8>> {
    let body = serde_json::to_vec(value)?;
    let hash = digest(format, workflow, revision, id, &body);
    let mut bytes = Vec::with_capacity(format.len() + hash.as_bytes().len() + body.len());
    bytes.extend_from_slice(format);
    bytes.extend_from_slice(hash.as_bytes());
    bytes.extend(body);
    Ok(bytes)
}

fn decode<T: DeserializeOwned>(
    format: &[u8],
    workflow: &str,
    revision: i64,
    id: &str,
    bytes: &[u8],
) -> Result<T> {
    let (hash, body) = bytes
        .strip_prefix(format)
        .and_then(|bytes| bytes.split_first_chunk::<32>())
        .ok_or(Error::Corrupt("unknown record format"))?;
    if digest(format, workflow, revision, id, body).as_bytes() != hash {
        return Err(Error::Corrupt("record checksum mismatch"));
    }
    serde_json::from_slice(body).map_err(|_| Error::Corrupt("invalid record payload"))
}
