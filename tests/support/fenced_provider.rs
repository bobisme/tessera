//! Independent payment provider for lease and failover fixtures. Authority to
//! install a new fence is separate from dispatch: a request cannot promote
//! itself by supplying a larger number.
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use std::path::Path;

pub struct Payments(Connection);

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Charged(i64),
    Duplicate(i64),
    Conflict,
    Fenced,
}

impl Payments {
    pub fn open(path: &Path) -> rusqlite::Result<Self> {
        let db = Connection::open(path)?;
        db.execute_batch(
            "PRAGMA synchronous = EXTRA;
             CREATE TABLE IF NOT EXISTS authority(
                workflow TEXT PRIMARY KEY NOT NULL, epoch INTEGER NOT NULL CHECK(epoch > 0)
             ) STRICT;
             CREATE TABLE IF NOT EXISTS payment(
                receipt INTEGER PRIMARY KEY, workflow TEXT NOT NULL, operation TEXT NOT NULL,
                amount INTEGER NOT NULL CHECK(amount > 0), UNIQUE(workflow, operation)
             ) STRICT;",
        )?;
        Ok(Self(db))
    }

    /// Called only by the authority after committing its new epoch. The
    /// replacement must wait for this acknowledgement before dispatching.
    pub fn install(&self, workflow: &str, epoch: i64) -> rusqlite::Result<bool> {
        Ok(self.0.execute(
            "INSERT INTO authority VALUES (?1, ?2)
             ON CONFLICT(workflow) DO UPDATE SET epoch = excluded.epoch
             WHERE authority.epoch <= excluded.epoch",
            params![workflow, epoch],
        )? == 1)
    }

    pub fn charge(
        &mut self,
        workflow: &str,
        epoch: i64,
        operation: &str,
        amount: i64,
    ) -> rusqlite::Result<Outcome> {
        // Serialize fence installation, deduplication and the charge itself.
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let authorized: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM authority WHERE workflow=?1 AND epoch=?2)",
            params![workflow, epoch],
            |r| r.get(0),
        )?;
        if !authorized {
            return Ok(Outcome::Fenced);
        }
        let old: Option<(i64, i64)> = tx
            .query_row(
                "SELECT receipt, amount FROM payment WHERE workflow=?1 AND operation=?2",
                params![workflow, operation],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((receipt, prior)) = old {
            return Ok(if prior == amount {
                Outcome::Duplicate(receipt)
            } else {
                Outcome::Conflict
            });
        }
        tx.execute(
            "INSERT INTO payment(workflow, operation, amount) VALUES (?1, ?2, ?3)",
            params![workflow, operation, amount],
        )?;
        let receipt = tx.last_insert_rowid();
        tx.commit()?;
        Ok(Outcome::Charged(receipt))
    }

    pub fn total(&self) -> rusqlite::Result<i64> {
        self.0
            .query_row("SELECT coalesce(sum(amount),0) FROM payment", [], |r| {
                r.get(0)
            })
    }
}
