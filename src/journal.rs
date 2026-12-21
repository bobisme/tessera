//! Local SQLite storage for a single workflow writer. The caller owns the
//! state codec, logical IDs, input acknowledgement and provider recovery.
//! See the guide's “Store workflow transitions in SQLite” section.

mod upgrade {
    include!("journal/upgrade.rs");
}
pub use upgrade::{Checkpoint, ConsumedEvent, RecoveryView, RetiredIntent};

use std::fmt;
use std::fs::{File, OpenOptions};
use std::io;
use std::path::Path;
use std::time::Duration;

use rusqlite::{
    Connection, MAIN_DB, OpenFlags, OptionalExtension, Transaction, TransactionBehavior, params,
};

const APPLICATION_ID: i32 = 0x5445_534a; // TESJ
const FORMAT_VERSION: i32 = 1;
const SCHEMA: [(&str, &str); 4] = [
    (
        "identity",
        "CREATE TABLE identity (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    program TEXT NOT NULL CHECK (length(program) > 0),
    state_codec TEXT NOT NULL CHECK (length(state_codec) > 0)
) STRICT",
    ),
    (
        "workflow",
        "CREATE TABLE workflow (
    workflow_id TEXT PRIMARY KEY CHECK (length(workflow_id) > 0),
    revision INTEGER NOT NULL CHECK (revision > 0),
    state BLOB NOT NULL,
    FOREIGN KEY (workflow_id, revision) REFERENCES consumed_event (workflow_id, revision)
        DEFERRABLE INITIALLY DEFERRED
) STRICT",
    ),
    (
        "consumed_event",
        "CREATE TABLE consumed_event (
    workflow_id TEXT NOT NULL REFERENCES workflow (workflow_id),
    event_id TEXT NOT NULL CHECK (length(event_id) > 0),
    revision INTEGER NOT NULL CHECK (revision > 0),
    event BLOB NOT NULL,
    PRIMARY KEY (workflow_id, event_id),
    UNIQUE (workflow_id, revision)
) STRICT",
    ),
    (
        "command",
        "CREATE TABLE command (
    workflow_id TEXT NOT NULL,
    revision INTEGER NOT NULL,
    ordinal INTEGER NOT NULL CHECK (ordinal >= 0),
    operation_id TEXT NOT NULL CHECK (length(operation_id) > 0),
    payload BLOB NOT NULL,
    PRIMARY KEY (workflow_id, revision, ordinal),
    UNIQUE (workflow_id, operation_id),
    FOREIGN KEY (workflow_id, revision) REFERENCES consumed_event (workflow_id, revision)
) STRICT",
    ),
];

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

pub(crate) struct AuditEventRow {
    pub revision: i64,
    pub id: String,
    pub bytes: Vec<u8>,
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
    Sqlite(rusqlite::Error),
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
            Self::Sqlite(error) => write!(f, "journal SQLite: {error}"),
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

impl From<rusqlite::Error> for Error {
    fn from(error: rusqlite::Error) -> Self {
        Self::Sqlite(error)
    }
}

/// Holds SQLite's exclusive database lock for the connection's lifetime.
/// Requires a local filesystem that honors SQLite locks and syncs.
pub struct Journal {
    connection: Connection,
    failed: bool,
}

impl Journal {
    /// Provision a new journal at a path that does not exist. The parent must
    /// already exist. A failed provisioning may leave a file for inspection.
    pub fn create(path: impl AsRef<Path>, identity: Identity<'_>) -> Result<Self, Error> {
        Self::start(path.as_ref(), identity, true)
    }

    /// Acquire writer authority and validate an existing journal. Missing or
    /// empty files are errors; this never provisions replacement storage.
    pub fn open(path: impl AsRef<Path>, identity: Identity<'_>) -> Result<Self, Error> {
        Self::start(path.as_ref(), identity, false)
    }

    fn start(path: &Path, identity: Identity<'_>, create: bool) -> Result<Self, Error> {
        if path.as_os_str().is_empty()
            || !valid_id(identity.program)
            || !valid_id(identity.state_codec)
        {
            return Err(Error::InvalidInput(
                "path and both identity fields are required",
            ));
        }
        // An absolute filename cannot be interpreted as SQLite's :memory: or URI.
        let path = std::path::absolute(path)?;
        if create {
            let mut options = OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            options.open(&path)?;
        }
        if !std::fs::metadata(&path)?.is_file() {
            return Err(Error::UnsupportedStorage("journal must be a regular file"));
        }
        let mut connection = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        if connection.is_readonly(MAIN_DB)? {
            return Err(Error::UnsupportedStorage("journal must be writable"));
        }
        connection.busy_timeout(Duration::ZERO)?;
        connection.pragma_update(None, "locking_mode", "EXCLUSIVE")?;
        connection.pragma_update(None, "synchronous", "EXTRA")?;
        connection.pragma_update(None, "foreign_keys", "ON")?;
        connection.pragma_update(None, "trusted_schema", "OFF")?;

        // A write transaction obtains the lock even for a read-only startup
        // validation. EXCLUSIVE locking mode retains it after this commit.
        let tx = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
        verify_settings(&tx)?;
        if create {
            for (_, definition) in SCHEMA {
                tx.execute(definition, [])?;
            }
            tx.execute(
                "INSERT INTO identity VALUES (1, ?1, ?2)",
                params![identity.program, identity.state_codec],
            )?;
            tx.pragma_update(None, "application_id", APPLICATION_ID)?;
            tx.pragma_update(None, "user_version", FORMAT_VERSION)?;
        }
        validate(&tx, identity)?;
        if !create {
            // Rewriting the same header value exercises a real rollback
            // journal commit before accepting work, without changing the format.
            tx.pragma_update(None, "user_version", upgrade::format(&tx)?)?;
        }
        tx.commit()?;
        if create {
            // The provisioned database name must survive a crash too.
            File::open(path.parent().expect("absolute file has a parent"))?.sync_all()?;
        }
        Ok(Self {
            connection,
            failed: false,
        })
    }

    /// Look up the latest committed head before computing a transition.
    pub fn state(&mut self, workflow_id: &str) -> Result<Option<WorkflowState>, Error> {
        let result = self
            .connection()?
            .query_row(
                "SELECT workflow_id, revision, state FROM workflow WHERE workflow_id = ?1",
                [workflow_id],
                workflow_state,
            )
            .optional();
        self.checked(result.map_err(Error::from))
    }

    /// Check for a previously consumed input before evaluating a transition.
    /// Returns its committed revision, or `EventConflict` if its bytes differ.
    pub fn consumed_revision(
        &mut self,
        workflow_id: &str,
        event_id: &str,
        event: &[u8],
    ) -> Result<Option<i64>, Error> {
        let result = consumed_revision(self.connection()?, workflow_id, event_id, event);
        self.checked(result)
    }

    /// Recover the original bytes for an input whose committed response was lost.
    pub fn consumed_event(
        &mut self,
        workflow_id: &str,
        event_id: &str,
    ) -> Result<Option<(i64, Vec<u8>)>, Error> {
        let result = self
            .connection()?
            .query_row(
                "SELECT revision, event FROM consumed_event WHERE workflow_id = ?1 AND event_id = ?2",
                params![workflow_id, event_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional();
        self.checked(result.map_err(Error::from))
    }

    /// Restore the current heads and committed intent history while holding
    /// the writer lock. Recovery code must determine provider status before dispatch.
    pub fn recover(&mut self) -> Result<Recovery, Error> {
        let result = recover(self.connection()?);
        self.checked(result)
    }

    pub(crate) fn command_intent(
        &mut self,
        workflow_id: &str,
        operation_id: &str,
    ) -> Result<Option<CommandIntent>, Error> {
        let result = self
            .connection()?
            .query_row(
                "SELECT workflow_id, revision, ordinal, operation_id, payload
                 FROM command WHERE workflow_id = ?1 AND operation_id = ?2",
                params![workflow_id, operation_id],
                command_intent,
            )
            .optional();
        self.checked(result.map_err(Error::from))
    }

    /// Inclusive lower and exclusive upper event-ID bounds, in commit order.
    pub(crate) fn events_in_range(
        &mut self,
        workflow_id: &str,
        lower: &str,
        upper: &str,
    ) -> Result<Vec<AuditEventRow>, Error> {
        let result = (|| {
            self.connection()?
                .prepare(
                    "SELECT revision, event_id, event FROM consumed_event
                 WHERE workflow_id = ?1 AND event_id >= ?2 AND event_id < ?3 ORDER BY revision",
                )?
                .query_map(params![workflow_id, lower, upper], |row| {
                    Ok(AuditEventRow {
                        revision: row.get(0)?,
                        id: row.get(1)?,
                        bytes: row.get(2)?,
                    })
                })?
                .collect::<rusqlite::Result<_>>()
                .map_err(Error::from)
        })();
        self.checked(result)
    }

    pub(crate) fn head_revision(&mut self, workflow_id: &str) -> Result<i64, Error> {
        let result = workflow_revision(self.connection()?, workflow_id);
        self.checked(result.map_err(Error::from))
    }

    pub(crate) fn events_after(
        &mut self,
        workflow_id: &str,
        revision: i64,
    ) -> Result<Vec<AuditEventRow>, Error> {
        let result = (|| {
            self.connection()?
                .prepare(
                    "SELECT revision, event_id, event FROM consumed_event
                     WHERE workflow_id = ?1 AND revision > ?2 ORDER BY revision",
                )?
                .query_map(params![workflow_id, revision], |row| {
                    Ok(AuditEventRow {
                        revision: row.get(0)?,
                        id: row.get(1)?,
                        bytes: row.get(2)?,
                    })
                })?
                .collect::<rusqlite::Result<_>>()
                .map_err(Error::from)
        })();
        self.checked(result)
    }

    pub(crate) fn matches_identity(&mut self, identity: Identity<'_>) -> Result<bool, Error> {
        let result = storage_identity(self.connection()?);
        let (program, codec) = self.checked(result)?;
        Ok(program == identity.program && codec == identity.state_codec)
    }

    /// Install the new state, consume the event and append intents atomically.
    /// Acknowledge an input only on `Ok`. When a storage error is reported,
    /// stop dispatch and reopen before deciding whether this event committed.
    /// The caller attests the whole transition is public. Hosts with
    /// classified state should use [`Self::commit_classified`].
    pub fn commit(&mut self, transition: Transition<'_>) -> Result<Commit, Error> {
        self.commit_classified(transition, crate::observe::Classification::Public)
    }

    /// The classification must include IDs, event, state, command payloads,
    /// and all dependencies controlling the transition's presence or order.
    pub fn commit_classified(
        &mut self,
        transition: Transition<'_>,
        classification: crate::observe::Classification,
    ) -> Result<Commit, Error> {
        if classification != crate::observe::Classification::Public {
            return Err(Error::InvalidInput("journal requires a public transition"));
        }
        self.connection()?;
        let result = commit(&mut self.connection, transition);
        self.checked(result)
    }

    fn connection(&self) -> Result<&Connection, Error> {
        if self.failed {
            return Err(Error::ReopenRequired);
        }
        Ok(&self.connection)
    }

    fn checked<T>(&mut self, result: Result<T, Error>) -> Result<T, Error> {
        if matches!(result, Err(Error::Sqlite(_))) {
            self.failed = true;
        }
        result
    }
}

fn verify_settings(connection: &Connection) -> Result<(), Error> {
    let text = |name| connection.pragma_query_value(None, name, |row| row.get::<_, String>(0));
    let number = |name| connection.pragma_query_value(None, name, |row| row.get::<_, i32>(0));
    if !text("locking_mode")?.eq_ignore_ascii_case("exclusive")
        || !text("journal_mode")?.eq_ignore_ascii_case("delete")
        || number("synchronous")? != 3
        || number("foreign_keys")? != 1
        || number("trusted_schema")? != 0
    {
        return Err(Error::UnsupportedStorage(
            "SQLite durability settings differ",
        ));
    }
    Ok(())
}

fn validate(connection: &Connection, identity: Identity<'_>) -> Result<(), Error> {
    let application_id: i32 =
        connection.pragma_query_value(None, "application_id", |row| row.get(0))?;
    let version = upgrade::format(connection)?;
    if application_id != APPLICATION_ID
        || !matches!(version, FORMAT_VERSION | upgrade::CHECKPOINT_FORMAT)
    {
        return Err(Error::Incompatible(
            "unknown application ID or format version",
        ));
    }
    let integrity: String = connection.query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
    if integrity != "ok" {
        return Err(Error::Corrupt("SQLite integrity check failed"));
    }
    if connection
        .prepare("PRAGMA foreign_key_check")?
        .query([])?
        .next()?
        .is_some()
    {
        return Err(Error::Corrupt("SQLite foreign key check failed"));
    }
    let mut schema = connection
        .prepare("SELECT name, sql FROM sqlite_schema WHERE sql IS NOT NULL ORDER BY name")?;
    let mut expected = SCHEMA.to_vec();
    if version == upgrade::CHECKPOINT_FORMAT {
        expected.push(upgrade::RETIRED_SCHEMA);
    }
    expected.sort_unstable_by_key(|(name, _)| *name);
    let mut rows = schema.query([])?;
    for (name, definition) in expected {
        let Some(row) = rows.next()? else {
            return Err(Error::Corrupt("missing journal table"));
        };
        if row.get::<_, String>(0)? != name || row.get::<_, String>(1)? != definition {
            return Err(Error::Corrupt("unexpected journal schema"));
        }
    }
    if rows.next()?.is_some() {
        return Err(Error::Corrupt("unexpected journal schema"));
    }
    let (program, state_codec) = storage_identity(connection)?;
    if program != identity.program || state_codec != identity.state_codec {
        return Err(Error::Incompatible(
            "program or state codec identity differs",
        ));
    }
    // Both formats retain every event. Positive, unique revision numbers must
    // exhaust 1..=head. A foreign key alone only proves the head exists.
    let gap: bool = connection.query_row(
        "SELECT EXISTS (
            SELECT 1 FROM workflow w JOIN consumed_event e USING (workflow_id)
            GROUP BY w.workflow_id
            HAVING count(*) != w.revision OR max(e.revision) != w.revision
        )",
        [],
        |row| row.get(0),
    )?;
    if gap {
        return Err(Error::Corrupt("inconsistent workflow revision history"));
    }
    // Command ordinals are unique, nonnegative and restart at zero per event.
    let gap: bool = connection.query_row(
        "SELECT EXISTS (
            SELECT 1 FROM command GROUP BY workflow_id, revision
            HAVING max(ordinal) != count(*) - 1
        )",
        [],
        |row| row.get(0),
    )?;
    if gap {
        return Err(Error::Corrupt("noncontiguous command ordinals"));
    }
    if version == upgrade::CHECKPOINT_FORMAT {
        upgrade::validate_retirement(connection)?;
    }
    Ok(())
}

fn storage_identity(connection: &Connection) -> Result<(String, String), Error> {
    connection
        .query_row(
            "SELECT program, state_codec FROM identity WHERE singleton = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?
        .ok_or(Error::Corrupt("missing journal identity"))
}

fn workflow_revision(connection: &Connection, workflow_id: &str) -> rusqlite::Result<i64> {
    Ok(connection
        .query_row(
            "SELECT revision FROM workflow WHERE workflow_id = ?1",
            [workflow_id],
            |row| row.get(0),
        )
        .optional()?
        .unwrap_or(0))
}

fn workflow_state(row: &rusqlite::Row<'_>) -> rusqlite::Result<WorkflowState> {
    Ok(WorkflowState {
        workflow_id: row.get(0)?,
        revision: row.get(1)?,
        state: row.get(2)?,
    })
}

fn command_intent(row: &rusqlite::Row<'_>) -> rusqlite::Result<CommandIntent> {
    Ok(CommandIntent {
        workflow_id: row.get(0)?,
        revision: row.get(1)?,
        ordinal: row.get(2)?,
        operation_id: row.get(3)?,
        payload: row.get(4)?,
    })
}

fn recover(connection: &Connection) -> Result<Recovery, Error> {
    let workflows = connection
        .prepare("SELECT workflow_id, revision, state FROM workflow ORDER BY workflow_id")?
        .query_map([], workflow_state)?
        .collect::<rusqlite::Result<_>>()?;
    let intents = connection
        .prepare(if upgrade::format(connection)? == upgrade::CHECKPOINT_FORMAT {
            "SELECT workflow_id, revision, ordinal, operation_id, payload FROM command c
             WHERE NOT EXISTS (SELECT 1 FROM retired_command r
                               WHERE r.workflow_id = c.workflow_id AND r.operation_id = c.operation_id)
             ORDER BY workflow_id, revision, ordinal"
        } else {
            "SELECT workflow_id, revision, ordinal, operation_id, payload
             FROM command ORDER BY workflow_id, revision, ordinal"
        })?
        .query_map([], command_intent)?
        .collect::<rusqlite::Result<_>>()?;
    Ok(Recovery { workflows, intents })
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && !id.contains('\0')
}

fn commit(connection: &mut Connection, transition: Transition<'_>) -> Result<Commit, Error> {
    if !valid_id(transition.workflow_id)
        || !valid_id(transition.event_id)
        || transition.expected_revision < 0
    {
        return Err(Error::InvalidInput(
            "workflow ID, event ID and nonnegative revision required",
        ));
    }
    let tx = connection.transaction_with_behavior(TransactionBehavior::Exclusive)?;
    finish(tx, |tx| stage(tx, transition))
}

fn finish<T>(
    tx: Transaction<'_>,
    stage: impl FnOnce(&Transaction<'_>) -> Result<T, Error>,
) -> Result<T, Error> {
    let result = stage(&tx);
    match result {
        Ok(outcome) => {
            tx.commit()?;
            Ok(outcome)
        }
        Err(error) => {
            // SQLite can already have rolled back after SQLITE_FULL or I/O errors.
            if !tx.is_autocommit() {
                tx.rollback()?;
            }
            Err(error)
        }
    }
}

fn consumed_revision(
    connection: &Connection,
    workflow_id: &str,
    event_id: &str,
    event: &[u8],
) -> Result<Option<i64>, Error> {
    let consumed: Option<(i64, bool)> = connection.query_row(
        "SELECT revision, event = ?3 FROM consumed_event WHERE workflow_id = ?1 AND event_id = ?2",
        params![workflow_id, event_id, event],
        |row| Ok((row.get(0)?, row.get(1)?)),
    ).optional()?;
    match consumed {
        None => Ok(None),
        Some((revision, true)) => Ok(Some(revision)),
        Some((_, false)) => Err(Error::EventConflict),
    }
}

fn stage(tx: &Transaction<'_>, change: Transition<'_>) -> Result<Commit, Error> {
    if let Some(revision) =
        consumed_revision(tx, change.workflow_id, change.event_id, change.event)?
    {
        return Ok(Commit::AlreadyApplied { revision });
    }
    let actual = workflow_revision(tx, change.workflow_id)?;
    if actual != change.expected_revision {
        return Err(Error::StaleRevision { actual });
    }
    let revision = actual
        .checked_add(1)
        .ok_or(Error::InvalidInput("workflow revision overflow"))?;
    tx.execute(
        "INSERT INTO workflow VALUES (?1, ?2, ?3)
         ON CONFLICT (workflow_id) DO UPDATE SET revision = excluded.revision, state = excluded.state",
        params![change.workflow_id, revision, change.state],
    )?;
    tx.execute(
        "INSERT INTO consumed_event VALUES (?1, ?2, ?3, ?4)",
        params![change.workflow_id, change.event_id, revision, change.event],
    )?;
    let mut insert = tx.prepare(
        "INSERT INTO command VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT (workflow_id, operation_id) DO NOTHING",
    )?;
    for (ordinal, command) in change.commands.iter().enumerate() {
        if !valid_id(command.operation_id) {
            return Err(Error::InvalidInput("operation ID is required"));
        }
        let ordinal =
            i64::try_from(ordinal).map_err(|_| Error::InvalidInput("command ordinal overflow"))?;
        if insert.execute(params![
            change.workflow_id,
            revision,
            ordinal,
            command.operation_id,
            command.payload
        ])? == 0
        {
            return Err(Error::OperationConflict);
        }
    }
    Ok(Commit::Applied { revision })
}

#[cfg(test)]
mod tests;
