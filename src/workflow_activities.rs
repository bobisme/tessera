// SQLite-backed provider activity protocol for public workflow data. This
// source can also be embedded in a standalone host alongside crate::journal.

use crate::journal::{self, Command, Identity, Journal, Transition};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{fmt, path::Path};

const CODEC: &str = "tessera-workflow-activities-v2";
const OPERATION_ID_DOMAIN: &str = "tessera-workflow-operation-id-v1";

/// A provider's recovery guarantee for a logical operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RecoveryPolicy {
    /// Never resend an uncertain operation without definitive absence evidence.
    ReconcileOnly,
    /// The provider deduplicates the original operation key across all attempts,
    /// including concurrent requests and requests made after a restart.
    SameKey,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RetryPolicy {
    pub max_attempts: u32,
    pub initial_delay_ms: i64,
    pub max_delay_ms: i64,
}

impl RetryPolicy {
    fn valid(self) -> bool {
        self.max_attempts > 0
            && self.initial_delay_ms > 0
            && self.max_delay_ms >= self.initial_delay_ms
    }

    /// Delay after a one-based attempt number, if another attempt is allowed.
    pub fn delay_ms(self, attempt: u32) -> Option<i64> {
        if !self.valid() || attempt == 0 || attempt >= self.max_attempts {
            return None;
        }
        // Positive i64 delays necessarily reach the cap in at most 63 doublings.
        let delay = if attempt > 63 {
            self.max_delay_ms
        } else {
            self.initial_delay_ms.saturating_mul(1_i64 << (attempt - 1))
        };
        Some(delay.min(self.max_delay_ms))
    }

    fn retry_at(self, attempt: u32, now_ms: i64) -> Option<i64> {
        self.delay_ms(attempt)?.checked_add(now_ms)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    /// Stable provider/action name selected by the host.
    pub activity: String,
    pub payload: Value,
    pub recovery: RecoveryPolicy,
    pub retry: RetryPolicy,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attempt {
    /// The provider idempotency key under `SameKey`.
    pub operation_id: String,
    /// The separate, one-based dispatch identity within the operation.
    pub number: u32,
    pub started_at_ms: i64,
}

/// Success, rejection, and safe retry must describe the *logical operation*,
/// including older attempts. Indeterminate transport failures are `Unknown`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Outcome {
    Succeeded(Value),
    Rejected(String),
    Retryable(String),
    Unknown(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Resolution {
    Applied(Value),
    /// Authoritative evidence that no outstanding attempt applied or can apply.
    NotApplied(String),
    Inconclusive(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Status {
    Ready,
    InFlight,
    Waiting {
        retry_at_ms: i64,
    },
    Unknown {
        reason: String,
        retry_at_ms: Option<i64>,
    },
    Succeeded(Value),
    Failed(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttemptRecord {
    pub attempt: Attempt,
    pub outcome: Option<Outcome>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OperatorResolution {
    pub event_id: String,
    pub evidence: String,
    pub resolution: Resolution,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Operation {
    pub id: String,
    pub workflow_id: String,
    pub step: String,
    pub compensates: Option<String>,
    pub request: Request,
    pub revision: i64,
    pub status: Status,
    pub attempts: Vec<AttemptRecord>,
    pub operator_resolutions: Vec<OperatorResolution>,
}

#[derive(Debug)]
pub enum Error {
    Journal(journal::Error),
    Codec(serde_json::Error),
    Invalid(&'static str),
    Corrupt(&'static str),
    MissingOperation,
    IntentConflict,
    StaleRevision { actual: i64 },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Journal(error) => error.fmt(f),
            Self::Codec(error) => write!(f, "activity codec: {error}"),
            Self::Invalid(reason) => write!(f, "invalid activity request: {reason}"),
            Self::Corrupt(reason) => write!(f, "corrupt activity journal: {reason}"),
            Self::MissingOperation => f.write_str("no such activity operation"),
            Self::IntentConflict => f.write_str("activity already has a different request"),
            Self::StaleRevision { actual } => write!(f, "activity is at revision {actual}"),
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

/// Holds exclusive SQLite writer authority. After a storage error, stop work
/// and reopen; an attempt may already have committed. Dispatch only an attempt
/// newly returned by `begin`, never one read from history.
pub struct Activities {
    journal: Journal,
    program: String,
}

impl Activities {
    pub fn create(path: impl AsRef<Path>, program: &str) -> Result<Self, Error> {
        Ok(Self {
            journal: Journal::create(
                path,
                Identity {
                    program,
                    state_codec: CODEC,
                },
            )?,
            program: program.to_owned(),
        })
    }

    pub fn open(path: impl AsRef<Path>, program: &str) -> Result<Self, Error> {
        let mut activities = Self {
            journal: Journal::open(
                path,
                Identity {
                    program,
                    state_codec: CODEC,
                },
            )?,
            program: program.to_owned(),
        };
        activities.recover()?;
        Ok(activities)
    }

    /// Recover operation heads for the host scheduler. An InFlight head may
    /// have reached the provider and needs reconciliation before dispatch.
    pub fn recover(&mut self) -> Result<Vec<Operation>, Error> {
        let recovery = self.journal.recover()?;
        let mut intents = recovery.intents.into_iter();
        let mut operations = Vec::with_capacity(recovery.workflows.len());
        for head in recovery.workflows {
            let operation = self.decode(head)?;
            let intent = intents
                .next()
                .ok_or(Error::Corrupt("missing activity intent"))?;
            if intent.workflow_id != operation.id
                || intent.revision != 1
                || intent.ordinal != 0
                || intent.operation_id != operation.id
                || serde_json::from_slice::<Request>(&intent.payload)? != operation.request
            {
                return Err(Error::Corrupt("activity intent differs from its head"));
            }
            operations.push(operation);
        }
        if intents.next().is_some() {
            return Err(Error::Corrupt("unexpected activity intent"));
        }
        for operation in &operations {
            if let Some(parent) = &operation.compensates {
                let parent = operations
                    .binary_search_by_key(&parent.as_str(), |candidate| candidate.id.as_str())
                    .ok()
                    .map(|index| &operations[index]);
                if !parent.is_some_and(|parent| {
                    parent.compensates.is_none()
                        && parent.workflow_id == operation.workflow_id
                        && matches!(parent.status, Status::Succeeded(_))
                }) {
                    return Err(Error::Corrupt("invalid compensation target"));
                }
            }
        }
        Ok(operations)
    }

    pub fn get(&mut self, id: &str) -> Result<Option<Operation>, Error> {
        self.journal
            .state(id)?
            .map(|head| self.decode(head))
            .transpose()
    }

    #[allow(dead_code, reason = "standalone hosts can omit the audit reader")]
    pub(crate) fn audit_context(&mut self) -> (&str, &mut Journal) {
        (&self.program, &mut self.journal)
    }

    /// Commit a forward intent. Repeating the logical step with the same
    /// request returns its current state, even if it is already terminal.
    pub fn start(
        &mut self,
        workflow_id: &str,
        step: &str,
        request: Request,
    ) -> Result<Operation, Error> {
        self.start_operation(workflow_id, step, request, None)
    }

    /// Commit a separate, fallible compensation for a known successful step.
    pub fn compensate(
        &mut self,
        forward_id: &str,
        step: &str,
        request: Request,
    ) -> Result<Operation, Error> {
        let forward = self.require(forward_id)?;
        if forward.compensates.is_some() || !matches!(forward.status, Status::Succeeded(_)) {
            return Err(Error::Invalid(
                "compensation requires a successful forward operation",
            ));
        }
        self.start_operation(&forward.workflow_id, step, request, Some(forward.id))
    }

    /// Commit a new attempt before contacting the provider. `None` makes no
    /// change. The caller supplies a nonnegative Unix wall clock in ms.
    pub fn begin(&mut self, id: &str, now_ms: i64) -> Result<Option<Attempt>, Error> {
        check_time(now_ms)?;
        let mut operation = self.require(id)?;
        let ready = match operation.status {
            Status::Ready => true,
            Status::Waiting { retry_at_ms }
            | Status::Unknown {
                retry_at_ms: Some(retry_at_ms),
                ..
            } => now_ms >= retry_at_ms,
            _ => false,
        };
        if !ready {
            return Ok(None);
        }
        let number = operation.attempts.len() as u32 + 1;
        let attempt = Attempt {
            operation_id: id.to_owned(),
            number,
            started_at_ms: now_ms,
        };
        operation.attempts.push(AttemptRecord {
            attempt: attempt.clone(),
            outcome: None,
        });
        operation.status = Status::InFlight;
        self.save(&mut operation, &format!("begin/{number}"), &attempt, &[])?;
        Ok(Some(attempt))
    }

    /// Commit a provider reply before exposing it to the continuation.
    /// Repeated identical replies are accepted without a new revision.
    pub fn record(
        &mut self,
        attempt: &Attempt,
        now_ms: i64,
        outcome: Outcome,
    ) -> Result<Operation, Error> {
        check_time(now_ms)?;
        let mut operation = self.require(&attempt.operation_id)?;
        let index = attempt
            .number
            .checked_sub(1)
            .ok_or(Error::Invalid("invalid attempt"))? as usize;
        let saved = operation
            .attempts
            .get(index)
            .ok_or(Error::Invalid("invalid attempt"))?;
        if &saved.attempt != attempt {
            return Err(Error::Invalid("invalid attempt"));
        }
        let event = format!("reply/{}", attempt.number);
        let bytes = serde_json::to_vec(&outcome)?;
        if self
            .journal
            .consumed_revision(&operation.id, &event, &bytes)?
            .is_some()
        {
            return Ok(operation);
        }
        if index + 1 != operation.attempts.len() || operation.status != Status::InFlight {
            return Err(Error::Invalid(
                "attempt is no longer in flight; reconcile the operation",
            ));
        }
        operation.status = match &outcome {
            Outcome::Succeeded(value) => Status::Succeeded(value.clone()),
            Outcome::Rejected(reason) => Status::Failed(reason.clone()),
            Outcome::Retryable(reason) => retry_or_fail(&operation, now_ms, reason),
            Outcome::Unknown(reason) => unknown(&operation, now_ms, reason),
        };
        operation.attempts[index].outcome = Some(outcome.clone());
        self.save(&mut operation, &event, &outcome, &[])?;
        Ok(operation)
    }

    /// Commit lookup evidence against the observed revision of an unresolved
    /// operation. Call this only when the host has stopped dispatching the
    /// active attempt (e.g. after reopen or after a provider timeout).
    pub fn reconcile(
        &mut self,
        id: &str,
        expected_revision: i64,
        now_ms: i64,
        resolution: Resolution,
    ) -> Result<Operation, Error> {
        check_time(now_ms)?;
        let mut operation = self.require(id)?;
        let event = format!("reconcile/{expected_revision}");
        let bytes = serde_json::to_vec(&resolution)?;
        if self
            .journal
            .consumed_revision(id, &event, &bytes)?
            .is_some()
        {
            return Ok(operation);
        }
        check_revision(&operation, expected_revision)?;
        if !unresolved(&operation) {
            return Err(Error::Invalid(
                "reconciliation requires an unresolved attempt",
            ));
        }
        apply_resolution(&mut operation, now_ms, &resolution);
        self.save(&mut operation, &event, &resolution, &[])?;
        Ok(operation)
    }

    /// Commit explicit operator evidence. IDs are scoped to this operation.
    /// A failed compensation can be closed with confirmed manual application
    /// or an explicit acknowledgment of absence. Budgets are never reset.
    pub fn resolve(
        &mut self,
        id: &str,
        expected_revision: i64,
        event_id: &str,
        now_ms: i64,
        resolution: Resolution,
        evidence: &str,
    ) -> Result<Operation, Error> {
        check_time(now_ms)?;
        if !valid_id(event_id)
            || evidence.trim().is_empty()
            || matches!(resolution, Resolution::Inconclusive(_))
        {
            return Err(Error::Invalid(
                "operator resolution requires a stable ID and definitive evidence",
            ));
        }
        let mut operation = self.require(id)?;
        let resolution = OperatorResolution {
            event_id: event_id.to_owned(),
            evidence: evidence.to_owned(),
            resolution,
        };
        let event = format!("operator/{event_id}");
        let bytes = serde_json::to_vec(&resolution)?;
        if self
            .journal
            .consumed_revision(id, &event, &bytes)?
            .is_some()
        {
            return Ok(operation);
        }
        check_revision(&operation, expected_revision)?;
        let failed_compensation =
            operation.compensates.is_some() && matches!(operation.status, Status::Failed(_));
        if !unresolved(&operation) && !failed_compensation {
            return Err(Error::Invalid(
                "operator resolution requires an unresolved attempt or failed compensation",
            ));
        }
        if failed_compensation && let Resolution::NotApplied(reason) = &resolution.resolution {
            operation.status = Status::Failed(reason.clone());
        } else {
            apply_resolution(&mut operation, now_ms, &resolution.resolution);
        }
        operation.operator_resolutions.push(resolution.clone());
        self.save(&mut operation, &event, &resolution, &[])?;
        Ok(operation)
    }

    fn start_operation(
        &mut self,
        workflow_id: &str,
        step: &str,
        request: Request,
        compensates: Option<String>,
    ) -> Result<Operation, Error> {
        if !valid_id(workflow_id)
            || !valid_id(step)
            || !valid_id(&request.activity)
            || !request.retry.valid()
        {
            return Err(Error::Invalid(
                "activity requires nonempty identifiers and a valid retry policy",
            ));
        }
        let id = self.operation_id(workflow_id, step, compensates.as_deref());
        if let Some(operation) = self.get(&id)? {
            if operation.request != request {
                return Err(Error::IntentConflict);
            }
            return Ok(operation);
        }
        let payload = serde_json::to_vec(&request)?;
        let mut operation = Operation {
            id: id.clone(),
            workflow_id: workflow_id.to_owned(),
            step: step.to_owned(),
            compensates,
            request,
            revision: 0,
            status: Status::Ready,
            attempts: Vec::new(),
            operator_resolutions: Vec::new(),
        };
        let commands = [Command {
            operation_id: &id,
            payload: &payload,
        }];
        let event = operation.request.clone();
        self.save(&mut operation, "intent", &event, &commands)?;
        Ok(operation)
    }

    fn operation_id(&self, workflow_id: &str, step: &str, compensates: Option<&str>) -> String {
        let mut hash = blake3::Hasher::new();
        for field in [
            OPERATION_ID_DOMAIN,
            &self.program,
            workflow_id,
            step,
            compensates.unwrap_or(""),
        ] {
            hash.update(&(field.len() as u64).to_le_bytes());
            hash.update(field.as_bytes());
        }
        hash.finalize().to_hex().to_string()
    }

    fn require(&mut self, id: &str) -> Result<Operation, Error> {
        self.get(id)?.ok_or(Error::MissingOperation)
    }

    fn decode(&self, head: journal::WorkflowState) -> Result<Operation, Error> {
        // A valid JSON value can still be a damaged receipt or retry deadline.
        // Verify the original bytes before relying on any recovered decision.
        let (checksum, payload) = head
            .state
            .split_first_chunk::<32>()
            .ok_or(Error::Corrupt("truncated activity head"))?;
        if blake3::hash(payload).as_bytes() != checksum {
            return Err(Error::Corrupt("damaged activity head"));
        }
        let operation: Operation = serde_json::from_slice(payload)?;
        if operation.id != head.workflow_id
            || operation.id
                != self.operation_id(
                    &operation.workflow_id,
                    &operation.step,
                    operation.compensates.as_deref(),
                )
            || operation.revision != head.revision
            || !valid_id(&operation.workflow_id)
            || !valid_id(&operation.step)
            || !valid_id(&operation.request.activity)
            || !operation.request.retry.valid()
            || operation.attempts.len() > operation.request.retry.max_attempts as usize
            || operation
                .attempts
                .iter()
                .enumerate()
                .any(|(index, record)| {
                    record.attempt.operation_id != operation.id
                        || record.attempt.number as usize != index + 1
                        || record.attempt.started_at_ms < 0
                })
            || !valid_status(&operation)
        {
            return Err(Error::Corrupt("invalid activity head"));
        }
        Ok(operation)
    }

    fn save(
        &mut self,
        operation: &mut Operation,
        event_id: &str,
        event: &impl Serialize,
        commands: &[Command<'_>],
    ) -> Result<(), Error> {
        let expected_revision = operation.revision;
        operation.revision = expected_revision
            .checked_add(1)
            .ok_or(Error::Invalid("revision exhausted"))?;
        let mut state = vec![0; 32];
        serde_json::to_writer(&mut state, operation)?;
        let (checksum, payload) = state.split_at_mut(32);
        // Serialization can exceed the recovery decoder's recursion limit.
        // Check the whole head because request and receipt wrappers differ.
        serde_json::from_slice::<Operation>(payload)?;
        checksum.copy_from_slice(blake3::hash(payload).as_bytes());
        let event = serde_json::to_vec(event)?;
        match self.journal.commit(Transition {
            workflow_id: &operation.id,
            expected_revision,
            event_id,
            event: &event,
            state: &state,
            commands,
        })? {
            journal::Commit::Applied { .. } => Ok(()),
            journal::Commit::AlreadyApplied { .. } => {
                Err(Error::Corrupt("unexpected duplicate activity event"))
            }
        }
    }
}

fn valid_status(operation: &Operation) -> bool {
    let Some(last) = operation.attempts.last() else {
        return operation.status == Status::Ready
            && operation.revision == 1
            && operation.operator_resolutions.is_empty();
    };
    let retry = operation
        .request
        .retry
        .delay_ms(last.attempt.number)
        .is_some();
    match operation.status {
        Status::Ready => false,
        Status::InFlight => last.outcome.is_none(),
        Status::Waiting { retry_at_ms } => retry && retry_at_ms > 0,
        Status::Unknown {
            retry_at_ms: Some(retry_at_ms),
            ..
        } => retry && retry_at_ms > 0 && operation.request.recovery == RecoveryPolicy::SameKey,
        _ => true,
    }
}

fn valid_id(id: &str) -> bool {
    !id.trim().is_empty() && !id.contains('\0')
}

fn check_time(now_ms: i64) -> Result<(), Error> {
    if now_ms < 0 {
        return Err(Error::Invalid("timestamp must be nonnegative"));
    }
    Ok(())
}

fn check_revision(operation: &Operation, expected_revision: i64) -> Result<(), Error> {
    if operation.revision != expected_revision {
        return Err(Error::StaleRevision {
            actual: operation.revision,
        });
    }
    Ok(())
}

fn unresolved(operation: &Operation) -> bool {
    matches!(operation.status, Status::InFlight | Status::Unknown { .. })
}

fn retry_or_fail(operation: &Operation, now_ms: i64, reason: &str) -> Status {
    match operation
        .request
        .retry
        .retry_at(operation.attempts.len() as u32, now_ms)
    {
        Some(retry_at_ms) => Status::Waiting { retry_at_ms },
        None => Status::Failed(reason.to_owned()),
    }
}

fn unknown(operation: &Operation, now_ms: i64, reason: &str) -> Status {
    let retry_at_ms = match operation.request.recovery {
        RecoveryPolicy::SameKey => operation
            .request
            .retry
            .retry_at(operation.attempts.len() as u32, now_ms),
        RecoveryPolicy::ReconcileOnly => None,
    };
    Status::Unknown {
        reason: reason.to_owned(),
        retry_at_ms,
    }
}

fn apply_resolution(operation: &mut Operation, now_ms: i64, resolution: &Resolution) {
    operation.status = match resolution {
        Resolution::Applied(value) => Status::Succeeded(value.clone()),
        Resolution::NotApplied(reason) => retry_or_fail(operation, now_ms, reason),
        Resolution::Inconclusive(reason) => match &operation.status {
            Status::Unknown { retry_at_ms, .. } => Status::Unknown {
                reason: reason.clone(),
                retry_at_ms: *retry_at_ms,
            },
            _ => unknown(operation, now_ms, reason),
        },
    };
}
