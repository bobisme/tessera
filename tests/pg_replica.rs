#![cfg(target_os = "linux")]

#[path = "support/pg_replica.rs"]
mod pg_replica;

use pg_replica::{PgReplica, eventually};
use std::{thread, time::Duration};

#[test]
#[ignore = "requires local PostgreSQL 18.7 server binaries and psql"]
fn acknowledged_rows_survive_synchronous_standby_promotion() -> Result<(), String> {
    let mut pair = PgReplica::start()?;
    assert_eq!(pair.primary_sql("SHOW server_version_num")?, "180007");
    assert_eq!(pair.standby_sql("SHOW server_version_num")?, "180007");
    for setting in ["listen_addresses", "fsync"] {
        let expected = if setting == "listen_addresses" {
            ""
        } else {
            "on"
        };
        assert_eq!(pair.primary_sql(&format!("SHOW {setting}"))?, expected);
        assert_eq!(pair.standby_sql(&format!("SHOW {setting}"))?, expected);
    }
    assert_eq!(pair.primary_sql("SHOW synchronous_commit")?, "remote_apply");
    pair.primary_sql("CREATE TABLE acknowledged (id integer PRIMARY KEY)")?;

    pair.standby_sql("SELECT pg_wal_replay_pause()")?;
    eventually("standby replay is paused", Duration::from_secs(5), || {
        pair.standby_sql("SELECT pg_get_wal_replay_pause_state()")
            .map(|state| state == "paused")
    })?;
    assert_eq!(
        pair.primary_sql(
            "BEGIN;
             SET LOCAL synchronous_commit = local;
             SHOW synchronous_commit;
             INSERT INTO acknowledged VALUES (1);
             COMMIT;
             SHOW synchronous_commit"
        )?,
        "local\nremote_apply"
    );
    assert_eq!(pair.standby_sql("SELECT count(*) FROM acknowledged")?, "0");

    thread::scope(|scope| -> Result<(), String> {
        let commit = scope.spawn(|| {
            pair.primary_sql(
                "SET application_name = 'remote_apply_check';
                 INSERT INTO acknowledged VALUES (2)",
            )
        });
        let waiting = eventually(
            "remote_apply waits for replay",
            Duration::from_secs(5),
            || {
                pair.primary_sql(
                    "SELECT EXISTS (
                    SELECT FROM pg_stat_activity
                    WHERE application_name = 'remote_apply_check' AND wait_event = 'SyncRep'
                )",
                )
                .map(|value| value == "t")
            },
        );
        let resumed = pair.standby_sql("SELECT pg_wal_replay_resume()");
        let committed = commit.join().expect("remote_apply session panicked");
        waiting?;
        resumed?;
        committed?;
        Ok(())
    })?;
    assert_eq!(
        pair.standby_sql("SELECT id FROM acknowledged ORDER BY id")?,
        "1\n2"
    );

    // Fail over immediately after the final acknowledgment, without polling for
    // the row or copying data from the primary after the crash.
    pair.primary_sql("INSERT INTO acknowledged VALUES (3)")?;
    pair.kill_primary()?;
    assert!(pair.primary_sql("SELECT 1").is_err());
    pair.promote_standby()?;
    assert_eq!(
        pair.standby_sql("SELECT id FROM acknowledged ORDER BY id")?,
        "1\n2\n3"
    );
    pair.standby_sql("INSERT INTO acknowledged VALUES (4)")?;
    assert_eq!(pair.standby_sql("SELECT max(id) FROM acknowledged")?, "4");
    Ok(())
}
