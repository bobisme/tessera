use super::{
    CommandIntent, Commit, Error, Identity, Recovery, Transition, WorkflowJournal, WorkflowState,
    valid_id,
};
use crate::observe::Classification;

mod leases;
mod libpq;
mod replication;
use SqlParam::{Bytes, I64, Text};
pub use leases::PostgresLease;
use libpq::Connection;
pub use libpq::{SqlParam, SqlRows};
pub use replication::PostgresReplicationPolicy;
use replication::RequiredStandby;

const SCHEMA: [&str; 5] = [
    "CREATE TABLE identity (
        singleton integer PRIMARY KEY CHECK (singleton = 1),
        format integer NOT NULL CHECK (format = 1),
        program text NOT NULL CHECK (length(program) > 0),
        state_codec text NOT NULL CHECK (length(state_codec) > 0)
    )",
    "CREATE TABLE workflow (
        workflow_id text COLLATE \"C\" PRIMARY KEY CHECK (length(workflow_id) > 0),
        revision bigint NOT NULL CHECK (revision > 0),
        state bytea NOT NULL
    )",
    "CREATE TABLE consumed_event (
        workflow_id text COLLATE \"C\" NOT NULL REFERENCES workflow (workflow_id),
        event_id text COLLATE \"C\" NOT NULL CHECK (length(event_id) > 0),
        revision bigint NOT NULL CHECK (revision > 0),
        event bytea NOT NULL,
        PRIMARY KEY (workflow_id, event_id),
        UNIQUE (workflow_id, revision)
    )",
    "ALTER TABLE workflow ADD FOREIGN KEY (workflow_id, revision)
        REFERENCES consumed_event (workflow_id, revision) DEFERRABLE INITIALLY DEFERRED",
    "CREATE TABLE command (
        workflow_id text COLLATE \"C\" NOT NULL,
        revision bigint NOT NULL,
        ordinal bigint NOT NULL CHECK (ordinal >= 0),
        operation_id text COLLATE \"C\" NOT NULL CHECK (length(operation_id) > 0),
        payload bytea NOT NULL,
        PRIMARY KEY (workflow_id, revision, ordinal),
        UNIQUE (workflow_id, operation_id),
        FOREIGN KEY (workflow_id, revision) REFERENCES consumed_event (workflow_id, revision)
    )",
];

/// A shared journal in one dedicated PostgreSQL schema on a writable primary.
/// Writers serialize within the schema, and readers get repeatable snapshots.
pub struct PostgresJournal {
    connection: Connection,
    schema: String,
    failed: bool,
    replication: Option<RequiredStandby>,
}

/// One open PostgreSQL transaction. Intent outcomes returned by `stage` are
/// provisional until the enclosing `write_transaction` returns `Ok`.
pub struct PostgresTransaction<'a> {
    connection: &'a mut Connection,
    write: bool,
    finished: bool,
    rollback_only: bool,
    storage_error: bool,
    fenced_workflow: Option<String>,
}

impl PostgresJournal {
    pub const MAX_ID_BYTES: usize = 512;
    pub const MAX_COMMANDS: usize = 128;
    /// Total event, state and command payload bytes per transition.
    pub const MAX_PAYLOAD_BYTES: usize = 4 * 1024 * 1024;

    /// Provision a new schema. An existing schema is an error; on failure,
    /// creation rolls back unless the commit result itself was ambiguous.
    pub fn create(conninfo: &str, schema: &str, identity: Identity<'_>) -> Result<Self, Error> {
        Self::start(conninfo, schema, identity, true, None)
    }

    /// Open a previously created schema, validating its format and identities.
    pub fn open(conninfo: &str, schema: &str, identity: Identity<'_>) -> Result<Self, Error> {
        Self::start(conninfo, schema, identity, false, None)
    }

    fn start(
        conninfo: &str,
        schema: &str,
        identity: Identity<'_>,
        create: bool,
        replication: Option<RequiredStandby>,
    ) -> Result<Self, Error> {
        if schema.len() > 63
            || !schema.starts_with(|ch: char| ch.is_ascii_lowercase())
            || !schema
                .bytes()
                .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == b'_')
            || schema.starts_with("pg_")
            || schema == "information_schema"
        {
            return Err(Error::InvalidInput(
                "invalid PostgreSQL journal schema name",
            ));
        }
        validate_ids(&[identity.program, identity.state_codec])?;
        let mut connection = Connection::connect(conninfo)?;
        connection.query("SET search_path TO pg_catalog, pg_temp", &[])?;
        let settings = connection.query(
            "SELECT current_setting('server_version_num')::integer >= 170000
                AND current_setting('fsync') = 'on'
                AND current_setting('full_page_writes') = 'on'
                AND current_setting('server_encoding') = 'UTF8'
                AND current_setting('session_replication_role') = 'origin'
                AND NOT pg_is_in_recovery()",
            &[],
        )?;
        if settings.required(0, 0)? != "t" {
            return Err(Error::UnsupportedStorage(
                "PostgreSQL journal requires a synced UTF-8 PostgreSQL 17+ primary",
            ));
        }
        if replication.is_none() {
            connection.query("SET synchronous_commit TO on", &[])?;
        }
        for sql in [
            "SET lock_timeout TO '2s'",
            "SET statement_timeout TO '5s'",
            "SET idle_in_transaction_session_timeout TO '5s'",
            "SET transaction_timeout TO '15s'",
        ] {
            connection.query(sql, &[])?;
        }
        let mut journal = Self {
            connection,
            schema: schema.into(),
            failed: false,
            replication,
        };
        journal.run(create, |tx| {
            if create {
                tx.query(&format!("CREATE SCHEMA \"{schema}\""), &[])?;
                for sql in SCHEMA {
                    tx.query(sql, &[])?;
                }
                leases::install(tx, schema)?;
                tx.query(
                    "INSERT INTO identity VALUES (1, 1, $1, $2)",
                    &[Text(identity.program), Text(identity.state_codec)],
                )?;
            }
            validate(tx, schema, identity)
        })?;
        Ok(journal)
    }

    /// Run trusted host SQL and workflow stages in one READ COMMITTED
    /// transaction, serialized with other journal writers in this schema.
    /// Returning an error, or ignoring a failed stage or SQL statement,
    /// rolls back the entire callback. No automatic retry.
    pub fn write_transaction<T>(
        &mut self,
        body: impl FnOnce(&mut PostgresTransaction<'_>) -> Result<T, Error>,
    ) -> Result<T, Error> {
        self.run(true, |tx| {
            if tx
                .query(
                    "SELECT singleton FROM identity WHERE singleton = 1 FOR UPDATE",
                    &[],
                )?
                .len()
                != 1
            {
                return Err(Error::Corrupt("missing journal identity"));
            }
            body(tx)
        })
    }

    /// Run trusted host SQL in a read-only REPEATABLE READ snapshot.
    pub fn read_transaction<T>(
        &mut self,
        body: impl FnOnce(&mut PostgresTransaction<'_>) -> Result<T, Error>,
    ) -> Result<T, Error> {
        self.run(false, body)
    }

    fn run<T>(
        &mut self,
        write: bool,
        body: impl FnOnce(&mut PostgresTransaction<'_>) -> Result<T, Error>,
    ) -> Result<T, Error> {
        if self.failed {
            return Err(Error::ReopenRequired);
        }
        let begin = if write {
            "BEGIN ISOLATION LEVEL READ COMMITTED READ WRITE"
        } else {
            "BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY"
        };
        // Leave the handle poisoned on panic as well as on storage failure.
        self.failed = true;
        self.connection.query(begin, &[])?;
        let mut tx = PostgresTransaction {
            connection: &mut self.connection,
            write,
            finished: false,
            rollback_only: false,
            storage_error: false,
            fenced_workflow: None,
        };
        let search_path = format!("SET LOCAL search_path TO \"{}\", pg_temp", self.schema);
        let result = (|| {
            if let Some(policy) = &self.replication {
                policy.check(tx.connection)?;
            }
            tx.query(&search_path, &[])?;
            let value = body(&mut tx)?;
            if write
                && !tx.rollback_only
                && let Some(policy) = &self.replication
            {
                policy.check(tx.connection)?;
            }
            if !tx.rollback_only {
                tx.check_live_fence()?;
            }
            Ok(value)
        })();
        let outcome = match result {
            Ok(value) if !tx.rollback_only => {
                let rows = tx.connection.query("COMMIT", &[])?;
                tx.finished = true;
                if !rows.committed() {
                    return Err(Error::Postgres { sqlstate: None });
                }
                if let Some(policy) = &self.replication {
                    policy.confirm_replay(tx.connection)?;
                }
                Ok(value)
            }
            other => {
                let rollback = tx.connection.query("ROLLBACK", &[]);
                tx.finished = true;
                if let Err(rollback_error) = rollback {
                    return Err(other.err().unwrap_or(rollback_error));
                }
                other.and_then(|_| {
                    Err(Error::InvalidInput(
                        "transaction callback ignored a failure",
                    ))
                })
            }
        };
        self.failed =
            tx.storage_error || matches!(outcome, Err(Error::Postgres { .. } | Error::Corrupt(_)));
        outcome
    }
}

impl WorkflowJournal for PostgresJournal {
    fn state(&mut self, workflow_id: &str) -> Result<Option<WorkflowState>, Error> {
        self.read_transaction(|tx| tx.state(workflow_id))
    }

    fn consumed_revision(
        &mut self,
        workflow_id: &str,
        event_id: &str,
        event: &[u8],
    ) -> Result<Option<i64>, Error> {
        self.read_transaction(|tx| tx.consumed_revision(workflow_id, event_id, event))
    }

    fn recover(&mut self) -> Result<Recovery, Error> {
        self.read_transaction(|tx| tx.recover())
    }

    fn commit_classified(
        &mut self,
        transition: Transition<'_>,
        classification: Classification,
    ) -> Result<Commit, Error> {
        validate_request(&transition, classification)?;
        self.write_transaction(|tx| tx.stage_transition(transition))
    }
}

impl PostgresTransaction<'_> {
    /// Execute a single trusted statement with bound parameters. Use only
    /// journal reads or host-owned extension tables. Do not issue transaction
    /// control, COPY, session changes, or mutations of journal internals.
    pub fn query(&mut self, sql: &str, params: &[SqlParam<'_>]) -> Result<SqlRows, Error> {
        let result = self.connection.query(sql, params);
        self.rollback_only |= result.is_err();
        self.storage_error |= matches!(result, Err(Error::Postgres { .. }));
        result
    }

    pub fn state(&mut self, workflow_id: &str) -> Result<Option<WorkflowState>, Error> {
        // Invalid lookup IDs cannot match stored IDs (as in SQLite).
        if !valid_id(workflow_id) || workflow_id.len() > PostgresJournal::MAX_ID_BYTES {
            return Ok(None);
        }
        let rows = self.query(
            "SELECT workflow_id, revision, encode(state, 'hex') FROM workflow WHERE workflow_id = $1",
            &[Text(workflow_id)],
        )?;
        if rows.is_empty() {
            return Ok(None);
        }
        workflow_state(&rows, 0).map(Some)
    }

    pub fn consumed_revision(
        &mut self,
        workflow_id: &str,
        event_id: &str,
        event: &[u8],
    ) -> Result<Option<i64>, Error> {
        if [workflow_id, event_id]
            .iter()
            .any(|id| !valid_id(id) || id.len() > PostgresJournal::MAX_ID_BYTES)
        {
            return Ok(None);
        }
        let rows = self.query(
            "SELECT revision, length(event) = $3 AND event = $4
             FROM consumed_event WHERE workflow_id = $1 AND event_id = $2",
            &[
                Text(workflow_id),
                Text(event_id),
                I64(i64::try_from(event.len()).unwrap_or(i64::MAX)),
                Bytes(if event.len() <= PostgresJournal::MAX_PAYLOAD_BYTES {
                    event
                } else {
                    &[]
                }),
            ],
        )?;
        if rows.is_empty() {
            Ok(None)
        } else if rows.required(0, 1)? == "t" {
            Ok(Some(rows.number(0, 0)?))
        } else {
            Err(Error::EventConflict)
        }
    }

    pub fn recover(&mut self) -> Result<Recovery, Error> {
        let heads = self.query(
            "SELECT workflow_id, revision, encode(state, 'hex') FROM workflow ORDER BY workflow_id",
            &[],
        )?;
        let workflows = (0..heads.len())
            .map(|row| workflow_state(&heads, row))
            .collect::<Result<_, _>>()?;
        let commands = self.query(
            "SELECT workflow_id, revision, ordinal, operation_id, encode(payload, 'hex')
             FROM command ORDER BY workflow_id, revision, ordinal",
            &[],
        )?;
        let intents = (0..commands.len())
            .map(|row| {
                Ok(CommandIntent {
                    workflow_id: commands.required(row, 0)?.into(),
                    revision: commands.number(row, 1)?,
                    ordinal: commands.number(row, 2)?,
                    operation_id: commands.required(row, 3)?.into(),
                    payload: commands.bytes(row, 4)?,
                })
            })
            .collect::<Result<_, Error>>()?;
        Ok(Recovery { workflows, intents })
    }

    /// Stage a transition alongside host-owned SQL writes. Any error makes
    /// this transaction rollback-only, even if the host catches the error.
    pub fn stage(
        &mut self,
        change: Transition<'_>,
        classification: Classification,
    ) -> Result<Commit, Error> {
        let result = if self.write {
            validate_request(&change, classification).and_then(|_| self.stage_transition(change))
        } else {
            Err(Error::InvalidInput(
                "cannot stage in a read-only transaction",
            ))
        };
        self.rollback_only |= result.is_err();
        result
    }

    fn stage_transition(&mut self, change: Transition<'_>) -> Result<Commit, Error> {
        self.check_stage_fence(change.workflow_id)?;
        if let Some(revision) =
            self.consumed_revision(change.workflow_id, change.event_id, change.event)?
        {
            return Ok(Commit::AlreadyApplied { revision });
        }
        let heads = self.query(
            "SELECT revision FROM workflow WHERE workflow_id = $1",
            &[Text(change.workflow_id)],
        )?;
        let actual = if heads.is_empty() {
            0
        } else {
            heads.number(0, 0)?
        };
        if actual != change.expected_revision {
            return Err(Error::StaleRevision { actual });
        }
        validate_bounds(&change)?;
        let revision = actual
            .checked_add(1)
            .ok_or(Error::InvalidInput("workflow revision overflow"))?;
        self.query(
            "INSERT INTO workflow VALUES ($1, $2, $3)
             ON CONFLICT (workflow_id) DO UPDATE SET revision = excluded.revision, state = excluded.state",
            &[Text(change.workflow_id), I64(revision), Bytes(change.state)],
        )?;
        self.query(
            "INSERT INTO consumed_event VALUES ($1, $2, $3, $4)",
            &[
                Text(change.workflow_id),
                Text(change.event_id),
                I64(revision),
                Bytes(change.event),
            ],
        )?;
        for (ordinal, command) in change.commands.iter().enumerate() {
            validate_ids(&[command.operation_id])?;
            let rows = self.query(
                "INSERT INTO command VALUES ($1, $2, $3, $4, $5)
                 ON CONFLICT (workflow_id, operation_id) DO NOTHING",
                &[
                    Text(change.workflow_id),
                    I64(revision),
                    I64(ordinal as i64),
                    Text(command.operation_id),
                    Bytes(command.payload),
                ],
            )?;
            if rows.affected()? == 0 {
                return Err(Error::OperationConflict);
            }
        }
        Ok(Commit::Applied { revision })
    }
}

impl Drop for PostgresTransaction<'_> {
    fn drop(&mut self) {
        if !self.finished {
            let _ = self.connection.query("ROLLBACK", &[]);
        }
    }
}

fn validate_ids(ids: &[&str]) -> Result<(), Error> {
    if ids
        .iter()
        .any(|id| !valid_id(id) || id.len() > PostgresJournal::MAX_ID_BYTES)
    {
        return Err(Error::InvalidInput(
            "PostgreSQL journal IDs require 1 to 512 bytes without NUL",
        ));
    }
    Ok(())
}

fn validate_request(change: &Transition<'_>, classification: Classification) -> Result<(), Error> {
    if classification != Classification::Public {
        return Err(Error::InvalidInput("journal requires a public transition"));
    }
    validate_ids(&[change.workflow_id, change.event_id])?;
    if change.expected_revision < 0 {
        return Err(Error::InvalidInput("workflow revision must be nonnegative"));
    }
    Ok(())
}

fn validate_bounds(change: &Transition<'_>) -> Result<(), Error> {
    if change.commands.len() > PostgresJournal::MAX_COMMANDS {
        return Err(Error::InvalidInput("too many PostgreSQL journal commands"));
    }
    let mut remaining = PostgresJournal::MAX_PAYLOAD_BYTES;
    for payload in [change.event, change.state]
        .into_iter()
        .chain(change.commands.iter().map(|cmd| cmd.payload))
    {
        remaining = remaining
            .checked_sub(payload.len())
            .ok_or(Error::InvalidInput(
                "PostgreSQL journal transition payload too large",
            ))?;
    }
    Ok(())
}

fn workflow_state(rows: &SqlRows, row: usize) -> Result<WorkflowState, Error> {
    Ok(WorkflowState {
        workflow_id: rows.required(row, 0)?.into(),
        revision: rows.number(row, 1)?,
        state: rows.bytes(row, 2)?,
    })
}

fn validate(
    tx: &mut PostgresTransaction<'_>,
    schema: &str,
    identity: Identity<'_>,
) -> Result<(), Error> {
    let count = tx.query(
        "SELECT count(*) FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
         WHERE n.nspname = $1 AND c.relkind = 'r' AND c.relpersistence = 'p'
               AND c.relname IN ('identity', 'workflow', 'consumed_event', 'command')",
        &[Text(schema)],
    )?;
    if count.number(0, 0)? != 4 {
        return Err(Error::Incompatible(
            "missing or nonpersistent PostgreSQL journal tables",
        ));
    }
    let stored = tx.query(
        "SELECT format, program, state_codec FROM identity WHERE singleton = 1",
        &[],
    )?;
    if stored.len() != 1 {
        return Err(Error::Corrupt("missing journal identity"));
    }
    if stored.number(0, 0)? != 1
        || stored.required(0, 1)? != identity.program
        || stored.required(0, 2)? != identity.state_codec
    {
        return Err(Error::Incompatible(
            "journal format, program or state codec differs",
        ));
    }
    let gap = tx.query(
        "SELECT EXISTS (
            SELECT 1 FROM workflow w LEFT JOIN consumed_event e USING (workflow_id)
            GROUP BY w.workflow_id, w.revision
            HAVING count(e.revision) != w.revision OR max(e.revision) != w.revision
        )",
        &[],
    )?;
    if gap.required(0, 0)? == "t" {
        return Err(Error::Corrupt("inconsistent workflow revision history"));
    }
    let gap = tx.query(
        "SELECT EXISTS (
            SELECT 1 FROM command GROUP BY workflow_id, revision
            HAVING max(ordinal) != count(*) - 1
        )",
        &[],
    )?;
    if gap.required(0, 0)? == "t" {
        return Err(Error::Corrupt("noncontiguous command ordinals"));
    }
    Ok(())
}
