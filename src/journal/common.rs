use crate::observe::Classification;
use std::{fmt, io};

/// Both identities must match exactly when opening an existing journal.
#[derive(Clone, Copy, Debug)]
pub struct Identity<'a> {
    pub program: &'a str,
    pub state_codec: &'a str,
}

/// A committed workflow head. Revisions start at 1 and increase by one.
#[derive(Debug, PartialEq, Eq)]
pub struct WorkflowState {
    pub workflow_id: String,
    pub revision: i64,
    pub state: Vec<u8>,
}

/// A stable operation ID and encoded request. IDs are unique per workflow.
#[derive(Clone, Copy, Debug)]
pub struct Command<'a> {
    pub operation_id: &'a str,
    pub payload: &'a [u8],
}

/// A committed intent. Its presence does not imply dispatch or completion.
#[derive(Debug, PartialEq, Eq)]
pub struct CommandIntent {
    pub workflow_id: String,
    pub revision: i64,
    pub ordinal: i64,
    pub operation_id: String,
    pub payload: Vec<u8>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Recovery {
    /// Heads ordered by workflow ID.
    pub workflows: Vec<WorkflowState>,
    /// Committed intents whose payloads have not been compacted, ordered by
    /// workflow ID, revision and emission order.
    pub intents: Vec<CommandIntent>,
}

/// A proposed change. Use expected revision 0 for a workflow with no head.
/// Event IDs are unique per workflow and retries must use identical event bytes.
#[derive(Debug)]
pub struct Transition<'a> {
    pub workflow_id: &'a str,
    pub expected_revision: i64,
    pub event_id: &'a str,
    pub event: &'a [u8],
    pub state: &'a [u8],
    pub commands: &'a [Command<'a>],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Commit {
    Applied {
        revision: i64,
    },
    /// The original committed revision, which may precede the workflow head.
    AlreadyApplied {
        revision: i64,
    },
}

#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    /// Includes SQLite's extended result code (for example BUSY or FULL).
    #[cfg(feature = "durable-sqlite")]
    Sqlite(rusqlite::Error),
    /// Server SQLSTATE, when available. A connection loss can make commit ambiguous.
    #[cfg(feature = "durable-postgres")]
    Postgres {
        sqlstate: Option<String>,
    },
    #[cfg(feature = "durable-postgres")]
    LeaseRequired,
    #[cfg(feature = "durable-postgres")]
    LeaseLost,
    InvalidInput(&'static str),
    Incompatible(&'static str),
    Corrupt(&'static str),
    Validation(String),
    UnsupportedStorage(&'static str),
    StaleRevision {
        actual: i64,
    },
    EventConflict,
    OperationConflict,
    ReopenRequired,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "journal I/O: {error}"),
            #[cfg(feature = "durable-sqlite")]
            Self::Sqlite(error) => write!(f, "journal SQLite: {error}"),
            #[cfg(feature = "durable-postgres")]
            Self::Postgres { sqlstate } => match sqlstate {
                Some(code) => write!(f, "journal PostgreSQL: SQLSTATE {code}"),
                None => f.write_str("journal PostgreSQL: connection or protocol error"),
            },
            #[cfg(feature = "durable-postgres")]
            Self::LeaseRequired => f.write_str("journal workflow requires a fenced transaction"),
            #[cfg(feature = "durable-postgres")]
            Self::LeaseLost => f.write_str("journal lease has expired or does not match"),
            Self::InvalidInput(reason) => write!(f, "invalid journal input: {reason}"),
            Self::Incompatible(reason) => write!(f, "incompatible journal: {reason}"),
            Self::Corrupt(reason) => write!(f, "corrupt journal: {reason}"),
            Self::Validation(reason) => write!(f, "journal recovery validation: {reason}"),
            Self::UnsupportedStorage(reason) => write!(f, "unsupported journal storage: {reason}"),
            Self::StaleRevision { actual } => write!(f, "journal head is at revision {actual}"),
            Self::EventConflict => f.write_str("journal event ID already has different bytes"),
            Self::OperationConflict => {
                f.write_str("journal operation ID is already committed or repeated")
            }
            Self::ReopenRequired => f.write_str("journal must be reopened after a storage error"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            #[cfg(feature = "durable-sqlite")]
            Self::Sqlite(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

#[cfg(feature = "durable-sqlite")]
impl From<rusqlite::Error> for Error {
    fn from(error: rusqlite::Error) -> Self {
        Self::Sqlite(error)
    }
}

/// Storage operations shared by the local SQLite and shared PostgreSQL journals.
/// The host may acknowledge an input after a successful commit or confirmed
/// prior consumption. After a storage error, reopen before deciding whether
/// an input committed. A committed intent does not confirm external dispatch.
pub trait WorkflowJournal {
    fn state(&mut self, workflow_id: &str) -> Result<Option<WorkflowState>, Error>;
    fn consumed_revision(
        &mut self,
        workflow_id: &str,
        event_id: &str,
        event: &[u8],
    ) -> Result<Option<i64>, Error>;
    /// Reads heads and intents from one snapshot.
    fn recover(&mut self) -> Result<Recovery, Error>;
    /// The host attests the whole transition is public.
    fn commit(&mut self, transition: Transition<'_>) -> Result<Commit, Error> {
        self.commit_classified(transition, Classification::Public)
    }
    /// Classification includes values, IDs, and dependencies controlling
    /// presence or order.
    fn commit_classified(
        &mut self,
        transition: Transition<'_>,
        classification: Classification,
    ) -> Result<Commit, Error>;
}

pub(super) fn valid_id(id: &str) -> bool {
    !id.is_empty() && !id.contains('\0')
}
