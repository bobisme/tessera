//! Transactional storage for workflow heads, consumed events, and command
//! intents. The host owns codecs, input acknowledgement, and provider recovery.

mod common;
use common::valid_id;
pub use common::*;
#[cfg(feature = "durable-postgres")]
mod postgres;
#[cfg(feature = "durable-postgres")]
pub use postgres::{
    PostgresJournal, PostgresLease, PostgresReplicationPolicy, PostgresTransaction, SqlParam,
    SqlRows,
};
#[cfg(feature = "durable-sqlite")]
mod sqlite;
#[cfg(feature = "durable-sqlite")]
pub(crate) use sqlite::AuditEventRow;
#[cfg(feature = "durable-sqlite")]
pub use sqlite::{Checkpoint, ConsumedEvent, Journal, RecoveryView, RetiredIntent};
