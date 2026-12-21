//! Opt-in acknowledgment policy for one operator-designated physical standby.

use super::{
    Error, Identity, PostgresJournal,
    SqlParam::{Null, Text},
    libpq::Connection,
};
use std::{
    thread,
    time::{Duration, Instant},
};

/// Require `remote_apply` through one named synchronous standby. This is a
/// handle policy, not journal metadata. The operator owns the standby's
/// identity, durable storage, and fencing of the old primary before promotion.
#[derive(Clone, Copy, Debug)]
pub struct PostgresReplicationPolicy<'a> {
    /// The standby's replication `application_name`, 1–63 lowercase ASCII
    /// letters, digits, or underscores, starting with a letter.
    pub standby_application_name: &'a str,
}

impl PostgresJournal {
    /// Create a journal while requiring synchronous replay on the named standby.
    /// A failed confirmation after COMMIT can leave an unacknowledged schema.
    pub fn create_replicated(
        conninfo: &str,
        schema: &str,
        identity: Identity<'_>,
        policy: PostgresReplicationPolicy<'_>,
    ) -> Result<Self, Error> {
        Self::start(conninfo, schema, identity, true, Some(policy.validate()?))
    }

    /// Open a journal with the same replay requirement as `create_replicated`.
    /// Every successful transaction, including deduplication reads, is checked.
    pub fn open_replicated(
        conninfo: &str,
        schema: &str,
        identity: Identity<'_>,
        policy: PostgresReplicationPolicy<'_>,
    ) -> Result<Self, Error> {
        Self::start(conninfo, schema, identity, false, Some(policy.validate()?))
    }
}

pub(super) struct RequiredStandby {
    name: String,
    roster: String,
}

impl PostgresReplicationPolicy<'_> {
    fn validate(self) -> Result<RequiredStandby, Error> {
        let name = self.standby_application_name;
        if name.len() > 63
            || !name.starts_with(|ch: char| ch.is_ascii_lowercase())
            || !name
                .bytes()
                .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == b'_')
        {
            return Err(Error::InvalidInput(
                "invalid PostgreSQL synchronous standby application_name",
            ));
        }
        Ok(RequiredStandby {
            name: name.into(),
            roster: format!("FIRST 1 ({name})"),
        })
    }
}

impl RequiredStandby {
    pub(super) fn check(&self, connection: &mut Connection) -> Result<(), Error> {
        self.replayed(connection, None)?;
        Ok(())
    }

    pub(super) fn confirm_replay(&self, connection: &mut Connection) -> Result<(), Error> {
        // COMMIT can return success with a warning if its replication wait
        // was canceled or the synchronous roster was removed. A WAL position
        // sampled after COMMIT covers that commit and the transaction snapshot,
        // even for a deduplication read of a previously unconfirmed commit.
        let rows = connection.query("SELECT pg_current_wal_insert_lsn()", &[])?;
        let target = rows.required(0, 0)?;
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            if self.replayed(connection, Some(target))? {
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err(Error::UnsupportedStorage(
                    "PostgreSQL transaction replay was not confirmed; reopen before retrying",
                ));
            }
            thread::sleep(Duration::from_millis(25));
        }
    }

    fn replayed(&self, connection: &mut Connection, target: Option<&str>) -> Result<bool, Error> {
        let rows = connection.query(
            "SELECT current_setting('synchronous_commit') = 'remote_apply'
                    AND current_setting('fsync') = 'on'
                    AND current_setting('full_page_writes') = 'on'
                    AND NOT pg_is_in_recovery(),
                    pg_has_role('pg_read_all_stats', 'USAGE'),
                    current_setting('synchronous_standby_names') COLLATE \"C\" IN ($1, $2),
                    count(*) = 1 AND count(*) FILTER (
                        WHERE state = 'streaming' AND sync_state = 'sync' AND replay_lsn IS NOT NULL
                          AND NOT EXISTS (
                              SELECT FROM pg_catalog.pg_replication_slots
                              WHERE active_pid = sender.pid AND slot_type = 'logical'
                          )
                    ) = 1,
                    count(*) FILTER (
                        WHERE flush_lsn >= $3::pg_lsn AND replay_lsn >= $3::pg_lsn
                    ) = 1
             FROM pg_catalog.pg_stat_replication sender
             WHERE application_name COLLATE \"C\" = $1",
            &[
                Text(&self.name),
                Text(&self.roster),
                target.map_or(Null, Text),
            ],
        )?;
        if rows.required(0, 0)? != "t" {
            return Err(Error::UnsupportedStorage(
                "replicated journal requires a writable primary with remote_apply, fsync and full_page_writes",
            ));
        }
        if rows.required(0, 1)? != "t" {
            return Err(Error::UnsupportedStorage(
                "replicated journal requires pg_read_all_stats privileges",
            ));
        }
        if rows.required(0, 2)? != "t" || rows.required(0, 3)? != "t" {
            return Err(Error::UnsupportedStorage(
                "replicated journal requires exactly the declared synchronous streaming standby",
            ));
        }
        Ok(rows.required(0, 4)? == "t")
    }
}
