use super::{
    Connection, Error, Identity, Journal, OptionalExtension, Recovery, TransactionBehavior,
    WorkflowState, finish, params, recover, valid_id, validate, workflow_state,
};

pub(super) const CHECKPOINT_FORMAT: i32 = 2;
pub(super) const RETIRED_SCHEMA: (&str, &str) = (
    "retired_command",
    "CREATE TABLE retired_command (
    workflow_id TEXT NOT NULL,
    operation_id TEXT NOT NULL,
    checkpoint_revision INTEGER NOT NULL,
    payload_digest BLOB NOT NULL CHECK (length(payload_digest) = 32),
    PRIMARY KEY (workflow_id, operation_id),
    FOREIGN KEY (workflow_id, operation_id) REFERENCES command (workflow_id, operation_id),
    FOREIGN KEY (workflow_id, checkpoint_revision) REFERENCES consumed_event (workflow_id, revision)
) STRICT",
);

/// A committed input, retained verbatim so exact deduplication survives compaction.
#[derive(Debug, PartialEq, Eq)]
pub struct ConsumedEvent {
    pub revision: i64,
    pub event: Vec<u8>,
}

/// An operation ID reserved by a checkpoint. Its original command payload is
/// no longer available for dispatch.
#[derive(Debug, PartialEq, Eq)]
pub struct RetiredIntent {
    pub workflow_id: String,
    pub revision: i64,
    pub ordinal: i64,
    pub operation_id: String,
    pub checkpoint_revision: i64,
    payload_digest: [u8; 32],
}

impl RetiredIntent {
    /// Check recovered evidence against the retired payload's integrity digest.
    pub fn matches_payload(&self, payload: &[u8]) -> bool {
        blake3::hash(payload).as_bytes() == &self.payload_digest
    }
}

/// Read-only view of a consistent journal, including staged changes when used
/// by a migration or checkpoint validator. Callbacks must not dispatch work.
pub struct RecoveryView<'a>(&'a Connection);

impl RecoveryView<'_> {
    pub fn recover(&self) -> Result<Recovery, Error> {
        recover(self.0)
    }

    pub fn consumed_event(
        &self,
        workflow_id: &str,
        event_id: &str,
    ) -> Result<Option<ConsumedEvent>, Error> {
        Ok(self.0.query_row(
            "SELECT revision, event FROM consumed_event WHERE workflow_id = ?1 AND event_id = ?2",
            params![workflow_id, event_id],
            |row| Ok(ConsumedEvent { revision: row.get(0)?, event: row.get(1)? }),
        ).optional()?)
    }

    /// Ordered by workflow ID, revision and emission order, like live intents.
    pub fn retired_intents(&self) -> Result<Vec<RetiredIntent>, Error> {
        if format(self.0)? != CHECKPOINT_FORMAT {
            return Ok(Vec::new());
        }
        let mut stmt = self.0.prepare(
            "SELECT c.workflow_id, c.revision, c.ordinal, c.operation_id,
                    r.checkpoint_revision, r.payload_digest
             FROM retired_command r JOIN command c USING (workflow_id, operation_id)
             ORDER BY c.workflow_id, c.revision, c.ordinal",
        )?;
        Ok(stmt
            .query_map([], |row| {
                Ok(RetiredIntent {
                    workflow_id: row.get(0)?,
                    revision: row.get(1)?,
                    ordinal: row.get(2)?,
                    operation_id: row.get(3)?,
                    checkpoint_revision: row.get(4)?,
                    payload_digest: row.get(5)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }
}

/// A request to retire settled operations as of a committed workflow head.
/// Operations emitted by the checkpoint revision itself cannot be retired.
#[derive(Debug)]
pub struct Checkpoint<'a> {
    pub workflow_id: &'a str,
    pub expected_revision: i64,
    pub settled_operations: &'a [&'a str],
}

impl Journal {
    /// Inspect a consistent snapshot under the journal's writer lock.
    pub fn inspect<T>(
        &mut self,
        read: impl FnOnce(&RecoveryView<'_>) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let result = read(&RecoveryView(self.connection()?));
        self.checked(result)
    }

    /// Migrate the entire journal from the identity it was opened with.
    /// Validate old recovery, transform only committed head bytes, then
    /// validate target recovery before committing the heads and new pin in
    /// one transaction. IDs, revisions, events, and intents cannot be edited.
    /// This consumes the writer; reopen with the appropriate identity after
    /// success, rejection or uncertain storage failure.
    pub fn migrate(
        mut self,
        target: Identity<'_>,
        validate_source: impl FnOnce(&RecoveryView<'_>) -> Result<(), Error>,
        mut migrate_head: impl FnMut(&WorkflowState) -> Result<Vec<u8>, Error>,
        validate_target: impl FnOnce(&RecoveryView<'_>) -> Result<(), Error>,
    ) -> Result<(), Error> {
        self.connection()?;
        if !valid_id(target.program) || !valid_id(target.state_codec) {
            return Err(Error::InvalidInput(
                "both target identity fields are required",
            ));
        }
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Exclusive)?;
        finish(tx, |tx| {
            let unchanged: bool = tx.query_row(
                "SELECT program = ?1 AND state_codec = ?2 FROM identity WHERE singleton = 1",
                params![target.program, target.state_codec],
                |row| row.get(0),
            )?;
            if unchanged {
                return Err(Error::InvalidInput(
                    "migration must change the pinned identity",
                ));
            }
            validate_source(&RecoveryView(tx))?;
            let heads = tx
                .prepare("SELECT workflow_id, revision, state FROM workflow ORDER BY workflow_id")?
                .query_map([], workflow_state)?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let mut update = tx.prepare("UPDATE workflow SET state = ?2 WHERE workflow_id = ?1")?;
            for head in heads {
                update.execute(params![head.workflow_id, migrate_head(&head)?])?;
            }
            tx.execute(
                "UPDATE identity SET program = ?1, state_codec = ?2 WHERE singleton = 1",
                params![target.program, target.state_codec],
            )?;
            validate(tx, target)?;
            validate_target(&RecoveryView(tx))
        })
    }

    /// Validate recovery at the committed heads and again after staging
    /// retirement. The validator must check that all requested operations
    /// are settled, and that recovery still has the required evidence after
    /// their payloads go away. Retains inputs and operation ID reservations.
    pub fn compact(
        &mut self,
        checkpoints: &[Checkpoint<'_>],
        validate_recovery: impl Fn(&RecoveryView<'_>) -> Result<(), Error>,
    ) -> Result<(), Error> {
        self.connection()?;
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Exclusive)?;
        let result = finish(tx, |tx| {
            validate_recovery(&RecoveryView(tx))?;
            for checkpoint in checkpoints {
                stage_checkpoint(tx, checkpoint)?;
            }
            if format(tx)? == CHECKPOINT_FORMAT {
                validate_retirement(tx)?;
            }
            validate_recovery(&RecoveryView(tx))
        });
        self.checked(result)
    }
}

pub(super) fn format(connection: &Connection) -> Result<i32, Error> {
    Ok(connection.pragma_query_value(None, "user_version", |row| row.get(0))?)
}

pub(super) fn validate_retirement(connection: &Connection) -> Result<(), Error> {
    let invalid: bool = connection.query_row(
        "SELECT EXISTS (
            SELECT 1 FROM retired_command r
            JOIN command c USING (workflow_id, operation_id)
            JOIN workflow w USING (workflow_id)
            WHERE length(c.payload) != 0 OR r.checkpoint_revision <= c.revision
                OR r.checkpoint_revision > w.revision
        )",
        [],
        |row| row.get(0),
    )?;
    if invalid {
        return Err(Error::Corrupt("invalid checkpoint retirement"));
    }
    Ok(())
}

fn stage_checkpoint(connection: &Connection, checkpoint: &Checkpoint<'_>) -> Result<(), Error> {
    if !valid_id(checkpoint.workflow_id) || checkpoint.expected_revision <= 0 {
        return Err(Error::InvalidInput(
            "checkpoint requires a committed workflow head",
        ));
    }
    let actual = connection
        .query_row(
            "SELECT revision FROM workflow WHERE workflow_id = ?1",
            [checkpoint.workflow_id],
            |row| row.get(0),
        )
        .optional()?
        .unwrap_or(0);
    if actual != checkpoint.expected_revision {
        return Err(Error::StaleRevision { actual });
    }
    if checkpoint.settled_operations.is_empty() {
        return Ok(());
    }
    if format(connection)? != CHECKPOINT_FORMAT {
        connection.execute(RETIRED_SCHEMA.1, [])?;
        connection.pragma_update(None, "user_version", CHECKPOINT_FORMAT)?;
    }
    for operation in checkpoint.settled_operations {
        let (revision, payload, retired): (i64, Vec<u8>, bool) = connection
            .query_row(
                "SELECT c.revision, c.payload, r.operation_id IS NOT NULL
             FROM command c LEFT JOIN retired_command r USING (workflow_id, operation_id)
             WHERE c.workflow_id = ?1 AND c.operation_id = ?2",
                params![checkpoint.workflow_id, operation],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?
            .ok_or(Error::InvalidInput("unknown checkpoint operation"))?;
        if revision >= actual {
            return Err(Error::InvalidInput(
                "cannot retire an operation emitted by the head",
            ));
        }
        if !retired {
            connection.execute(
                "INSERT INTO retired_command VALUES (?1, ?2, ?3, ?4)",
                params![
                    checkpoint.workflow_id,
                    operation,
                    actual,
                    blake3::hash(&payload).as_bytes()
                ],
            )?;
            connection.execute(
                "UPDATE command SET payload = X'' WHERE workflow_id = ?1 AND operation_id = ?2",
                params![checkpoint.workflow_id, operation],
            )?;
        }
    }
    Ok(())
}
