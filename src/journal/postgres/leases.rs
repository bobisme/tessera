//! Lease authority for one writable, synced primary. Committed lease rows are
//! permanent so expiry cannot reset either the epoch or the write guard.
use super::{Error, PostgresJournal, PostgresTransaction, SqlParam, validate_ids};
use SqlParam::{I64, Text};
use std::time::Duration;

/// A committed PostgreSQL lease grant. Holding this value does not imply that
/// the grant is still live; every renewal and fenced write checks PostgreSQL.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PostgresLease {
    workflow_id: String,
    worker_id: String,
    epoch: i64,
    grant_id: String,
}

impl PostgresLease {
    pub fn workflow_id(&self) -> &str {
        &self.workflow_id
    }

    pub fn worker_id(&self) -> &str {
        &self.worker_id
    }

    /// Monotonically increasing per workflow within this journal schema.
    /// Install the committed epoch at a fencing-aware provider before dispatch.
    pub fn epoch(&self) -> i64 {
        self.epoch
    }

    fn params(&self) -> [SqlParam<'_>; 4] {
        [
            Text(&self.workflow_id),
            Text(&self.worker_id),
            I64(self.epoch),
            Text(&self.grant_id),
        ]
    }
}

impl PostgresJournal {
    /// Acquire a committed lease if the workflow has no live grant, even if
    /// its first event has not been written yet. A live grant returns `None`,
    /// including when it belongs to the same worker. Use a distinct worker ID
    /// for each process incarnation. TTLs are 1 ms to 24 h, rounded down to ms.
    ///
    /// On an old journal the first acquisition installs the lease table and
    /// its guards atomically. That one-time upgrade needs table-owner rights.
    pub fn acquire_lease(
        &mut self,
        workflow_id: &str,
        worker_id: &str,
        ttl: Duration,
    ) -> Result<Option<PostgresLease>, Error> {
        validate_ids(&[workflow_id, worker_id])?;
        let ttl = milliseconds(ttl)?;
        let schema = self.schema.clone();
        self.write_transaction(|tx| {
            if !lease_support(tx)? {
                install(tx, &schema)?;
            }
            let rows = tx.query(
                "WITH tick AS MATERIALIZED (SELECT clock_timestamp() AS now)
                 INSERT INTO workflow_lease
                    (workflow_id, worker_id, epoch, grant_id, expires_at)
                 SELECT $1, $2, 1, gen_random_uuid(), now + $3 * interval '1 millisecond'
                 FROM tick
                 ON CONFLICT (workflow_id) DO UPDATE
                 SET worker_id = excluded.worker_id, epoch = workflow_lease.epoch + 1,
                     grant_id = excluded.grant_id, expires_at = excluded.expires_at,
                     authorized_xid = NULL
                 WHERE workflow_lease.expires_at <= (SELECT now FROM tick)
                 RETURNING epoch, grant_id::text",
                &[Text(workflow_id), Text(worker_id), I64(ttl)],
            )?;
            if rows.is_empty() {
                return Ok(None);
            }
            Ok(Some(PostgresLease {
                workflow_id: workflow_id.into(),
                worker_id: worker_id.into(),
                epoch: rows.number(0, 0)?,
                grant_id: rows.required(0, 1)?.into(),
            }))
        })
    }

    /// Extend a live grant to at least server time plus `ttl` without changing
    /// its epoch. An expired or superseded grant cannot be renewed.
    pub fn renew_lease(&mut self, lease: &PostgresLease, ttl: Duration) -> Result<(), Error> {
        let ttl = milliseconds(ttl)?;
        self.write_transaction(|tx| {
            if !lease_support(tx)? {
                return Err(Error::LeaseLost);
            }
            let [workflow, worker, epoch, grant] = lease.params();
            let rows = tx.query(
                "WITH tick AS MATERIALIZED (SELECT clock_timestamp() AS now)
                 UPDATE workflow_lease
                 SET expires_at = greatest(expires_at, now + $5 * interval '1 millisecond')
                 FROM tick
                 WHERE workflow_id = $1 AND worker_id = $2 AND epoch = $3
                   AND grant_id = $4::uuid AND expires_at > now
                 RETURNING 1",
                &[workflow, worker, epoch, grant, I64(ttl)],
            )?;
            require_one(rows.len())
        })
    }

    /// Check the live grant before entering the callback and immediately before
    /// attempting commit. The schema writer lock prevents a replacement from
    /// interleaving. A lost grant rolls back workflow and host-owned SQL writes.
    /// Do not dispatch external effects from this callback.
    pub fn write_fenced_transaction<T>(
        &mut self,
        lease: &PostgresLease,
        body: impl FnOnce(&mut PostgresTransaction<'_>) -> Result<T, Error>,
    ) -> Result<T, Error> {
        self.write_transaction(|tx| {
            if !lease_support(tx)? {
                return Err(Error::LeaseLost);
            }
            let rows = tx.query(
                "UPDATE workflow_lease SET authorized_xid = pg_current_xact_id()
                 WHERE workflow_id = $1 AND worker_id = $2 AND epoch = $3
                   AND grant_id = $4::uuid AND expires_at > clock_timestamp()
                 RETURNING 1",
                &lease.params(),
            )?;
            require_one(rows.len())?;
            tx.fenced_workflow = Some(lease.workflow_id.clone());
            body(tx)
        })
    }
}

impl PostgresTransaction<'_> {
    // Run last, after any standby checks. The authorization belongs to this
    // transaction alone and is cleared when a successor acquires the lease.
    pub(super) fn check_live_fence(&mut self) -> Result<(), Error> {
        if let Some(workflow) = &self.fenced_workflow {
            let rows = self.connection.query(
                "SELECT 1 FROM workflow_lease
                 WHERE workflow_id = $1 AND authorized_xid = pg_current_xact_id()
                   AND expires_at > clock_timestamp()",
                &[Text(workflow)],
            )?;
            require_one(rows.len())?;
        }
        Ok(())
    }

    pub(super) fn check_stage_fence(&mut self, workflow_id: &str) -> Result<(), Error> {
        if let Some(fenced_workflow) = &self.fenced_workflow {
            return if fenced_workflow == workflow_id {
                Ok(())
            } else {
                Err(Error::InvalidInput(
                    "fenced transaction can stage only its leased workflow",
                ))
            };
        }
        if lease_support(self)?
            && !self
                .query(
                    "SELECT 1 FROM workflow_lease WHERE workflow_id = $1",
                    &[Text(workflow_id)],
                )?
                .is_empty()
        {
            return Err(Error::LeaseRequired);
        }
        Ok(())
    }
}

fn milliseconds(ttl: Duration) -> Result<i64, Error> {
    if !(Duration::from_millis(1)..=Duration::from_secs(24 * 60 * 60)).contains(&ttl) {
        return Err(Error::InvalidInput(
            "PostgreSQL lease TTL must be between 1 ms and 24 hours",
        ));
    }
    Ok(ttl.as_millis() as i64)
}

fn require_one(count: usize) -> Result<(), Error> {
    if count == 1 {
        Ok(())
    } else {
        Err(Error::LeaseLost)
    }
}

fn lease_support(tx: &mut PostgresTransaction<'_>) -> Result<bool, Error> {
    let rows = tx.query(
        "SELECT relkind = 'r' AND relpersistence = 'p' FROM pg_class
         WHERE relnamespace = current_schema()::regnamespace AND relname = 'workflow_lease'
           AND EXISTS (
             SELECT 1 FROM pg_trigger WHERE tgrelid = 'workflow'::regclass
               AND tgname = 'guard_workflow_lease'
           )",
        &[],
    )?;
    if rows.is_empty() {
        return Ok(false);
    }
    if rows.required(0, 0)? != "t" {
        return Err(Error::Incompatible(
            "nonpersistent PostgreSQL workflow lease table",
        ));
    }
    Ok(true)
}

pub(super) fn install(tx: &mut PostgresTransaction<'_>, schema: &str) -> Result<(), Error> {
    tx.query(
        "CREATE TABLE workflow_lease (
            workflow_id text COLLATE \"C\" PRIMARY KEY CHECK (length(workflow_id) > 0),
            worker_id text COLLATE \"C\" NOT NULL CHECK (length(worker_id) > 0),
            epoch bigint NOT NULL CHECK (epoch > 0),
            grant_id uuid NOT NULL,
            expires_at timestamptz NOT NULL,
            authorized_xid xid8
        )",
        &[],
    )?;
    // Store authorization in the protected lease row, rather than in a
    // session setting. PostgreSQL compares the full transaction ID, so an
    // authorization from a committed or rolled-back transaction cannot carry
    // over to another transaction on this or any other connection.
    tx.query(
        &format!(
            "CREATE FUNCTION guard_workflow_lease() RETURNS trigger
             LANGUAGE plpgsql SET search_path = pg_catalog, pg_temp AS $guard$
             DECLARE target text; authorized xid8;
             BEGIN
                IF current_setting('transaction_isolation') <> 'read committed' THEN
                    RAISE EXCEPTION USING ERRCODE = '25000',
                        MESSAGE = 'journal writes need read committed isolation';
                END IF;
                IF TG_OP = 'DELETE' THEN
                    target := OLD.workflow_id;
                ELSE
                    target := NEW.workflow_id;
                    IF TG_OP = 'UPDATE' AND target IS DISTINCT FROM OLD.workflow_id THEN
                        RAISE EXCEPTION USING ERRCODE = '23514',
                            MESSAGE = 'cannot change a journal workflow ID';
                    END IF;
                END IF;
                PERFORM singleton FROM \"{schema}\".identity WHERE singleton = 1 FOR UPDATE;
                SELECT authorized_xid INTO authorized FROM \"{schema}\".workflow_lease
                    WHERE workflow_id = target;
                IF FOUND AND authorized IS DISTINCT FROM pg_current_xact_id() THEN
                    RAISE EXCEPTION USING ERRCODE = '23514',
                        MESSAGE = 'leased workflow requires a fenced transaction';
                END IF;
                IF TG_OP = 'DELETE' THEN
                    RETURN OLD;
                END IF;
                RETURN NEW;
             END;
             $guard$"
        ),
        &[],
    )?;
    for table in ["workflow", "consumed_event", "command"] {
        tx.query(
            &format!(
                "CREATE TRIGGER guard_workflow_lease BEFORE INSERT OR UPDATE OR DELETE ON {table}
                 FOR EACH ROW EXECUTE FUNCTION guard_workflow_lease()"
            ),
            &[],
        )?;
    }
    Ok(())
}
