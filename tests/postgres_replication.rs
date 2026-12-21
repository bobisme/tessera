#![cfg(all(target_os = "linux", feature = "durable-postgres"))]

#[path = "support/pg_replica.rs"]
mod pg_replica;

use pg_replica::{PgReplica, eventually};
use std::{thread, time::Duration};
use tessera::journal::{
    Command, Commit, Error, Identity, PostgresJournal, PostgresReplicationPolicy, Transition,
    WorkflowJournal,
};

const IDENTITY: Identity<'_> = Identity {
    program: "checkout/1",
    state_codec: "cart/1",
};
const POLICY: PostgresReplicationPolicy<'_> = PostgresReplicationPolicy {
    standby_application_name: "tessera_standby",
};
const START: Transition<'_> = Transition {
    workflow_id: "cart-1",
    expected_revision: 0,
    event_id: "start/1",
    event: b"\x00start",
    state: b"open",
    commands: &[],
};
const CHECKOUT: Transition<'_> = Transition {
    expected_revision: 1,
    event_id: "checkout/1",
    event: b"\xffready",
    state: b"paid",
    commands: &[Command {
        operation_id: "notify",
        payload: b"receipt",
    }],
    ..START
};

#[test]
#[ignore = "requires private PostgreSQL server binaries; see the guide"]
fn acknowledged_signals_survive_promotion_without_enabling_unprotected_writes() {
    let mut pair = PgReplica::start().unwrap();
    let mut journal =
        PostgresJournal::create_replicated(pair.primary_dsn(), "orders", IDENTITY, POLICY).unwrap();
    assert_eq!(
        journal.commit(START).unwrap(),
        Commit::Applied { revision: 1 }
    );
    assert_eq!(
        journal.commit(START).unwrap(),
        Commit::AlreadyApplied { revision: 1 }
    );
    let ttl = Duration::from_secs(60);
    let grant = journal
        .acquire_lease(START.workflow_id, "worker-a", ttl)
        .unwrap()
        .unwrap();
    journal.renew_lease(&grant, ttl).unwrap();
    assert_eq!(
        journal
            .write_fenced_transaction(&grant, |tx| {
                tx.stage(CHECKOUT, tessera::observe::Classification::Public)
            })
            .unwrap(),
        Commit::Applied { revision: 2 }
    );
    pair.kill_primary().unwrap();
    pair.promote_standby().unwrap();

    let promoted = format!(
        "{} options='-c synchronous_commit=remote_apply'",
        pair.standby_dsn()
    );
    assert!(matches!(
        PostgresJournal::open_replicated(&promoted, "orders", IDENTITY, POLICY),
        Err(Error::UnsupportedStorage(
            "replicated journal requires exactly the declared synchronous streaming standby"
        ))
    ));

    // Inspect the promoted primary without accepting work under the local policy.
    let mut recovery = PostgresJournal::open(&promoted, "orders", IDENTITY).unwrap();
    assert_eq!(
        pair.standby_sql("SELECT worker_id || ':' || epoch FROM orders.workflow_lease WHERE workflow_id = 'cart-1'").unwrap(),
        format!("worker-a:{}", grant.epoch())
    );
    let recovered = recovery.recover().unwrap();
    assert_eq!(recovered.workflows.len(), 1);
    assert_eq!(recovered.workflows[0].revision, 2);
    assert_eq!(recovered.workflows[0].state, CHECKOUT.state);
    assert_eq!(recovered.intents.len(), 1);
    assert_eq!(recovered.intents[0].operation_id, "notify");
    assert_eq!(recovered.intents[0].payload, b"receipt");
    for (transition, revision) in [(START, 1), (CHECKOUT, 2)] {
        assert_eq!(
            recovery
                .consumed_revision(
                    transition.workflow_id,
                    transition.event_id,
                    transition.event
                )
                .unwrap(),
            Some(revision)
        );
        assert!(matches!(
            recovery.consumed_revision(transition.workflow_id, transition.event_id, b"different"),
            Err(Error::EventConflict)
        ));
    }
}

#[test]
#[ignore = "requires private PostgreSQL server binaries; see the guide"]
fn replicated_journal_refuses_weakened_settings_and_a_disconnected_standby() {
    let pair = PgReplica::start().unwrap();
    let primary = pair.primary_dsn();
    let mut journal =
        PostgresJournal::create_replicated(primary, "orders", IDENTITY, POLICY).unwrap();

    pair.primary_sql(
        "CREATE ROLE journal_reader;
         GRANT USAGE ON SCHEMA orders TO journal_reader;
         GRANT SELECT ON ALL TABLES IN SCHEMA orders TO journal_reader",
    )
    .unwrap();
    let reader = format!("{primary} options='-c role=journal_reader'");
    assert!(matches!(
        PostgresJournal::open_replicated(&reader, "orders", IDENTITY, POLICY),
        Err(Error::UnsupportedStorage(
            "replicated journal requires pg_read_all_stats privileges"
        ))
    ));
    pair.primary_sql("GRANT pg_read_all_stats TO journal_reader")
        .unwrap();
    let mut reader = PostgresJournal::open_replicated(&reader, "orders", IDENTITY, POLICY).unwrap();
    assert_eq!(reader.state(START.workflow_id).unwrap(), None);

    for mode in ["local", "on", "remote_write"] {
        let weaker = format!("{primary} options='-c synchronous_commit={mode}'");
        assert!(matches!(
            PostgresJournal::open_replicated(&weaker, "orders", IDENTITY, POLICY),
            Err(Error::UnsupportedStorage(_))
        ));
    }
    let wrong = PostgresReplicationPolicy {
        standby_application_name: "wrong_standby",
    };
    assert!(matches!(
        PostgresJournal::open_replicated(primary, "orders", IDENTITY, wrong),
        Err(Error::UnsupportedStorage(_))
    ));
    assert!(matches!(
        journal.write_transaction(|tx| {
            tx.query("SET LOCAL synchronous_commit = local", &[])?;
            tx.stage(START, tessera::observe::Classification::Public)
        }),
        Err(Error::UnsupportedStorage(_))
    ));
    assert_eq!(journal.state(START.workflow_id).unwrap(), None);

    pair.primary_sql("ALTER SYSTEM SET fsync TO off").unwrap();
    pair.primary_sql("SELECT pg_reload_conf()").unwrap();
    eventually("primary fsync is off", Duration::from_secs(5), || {
        pair.primary_sql("SHOW fsync")
            .map(|setting| setting == "off")
    })
    .unwrap();
    assert!(matches!(
        journal.commit(START),
        Err(Error::UnsupportedStorage(_))
    ));
    pair.primary_sql("ALTER SYSTEM RESET fsync").unwrap();
    pair.primary_sql("SELECT pg_reload_conf()").unwrap();
    eventually("primary fsync is back on", Duration::from_secs(5), || {
        pair.primary_sql("SHOW fsync")
            .map(|setting| setting == "on")
    })
    .unwrap();
    assert_eq!(
        journal.commit(START).unwrap(),
        Commit::Applied { revision: 1 }
    );

    pair.standby_sql("ALTER SYSTEM SET primary_conninfo TO ''")
        .unwrap();
    pair.standby_sql("SELECT pg_reload_conf()").unwrap();
    eventually("standby disconnected", Duration::from_secs(5), || {
        pair.primary_sql("SELECT count(*) FROM pg_stat_replication")
            .map(|count| count == "0")
    })
    .unwrap();
    assert!(matches!(
        journal.commit(CHECKOUT),
        Err(Error::UnsupportedStorage(_))
    ));
    let mut local = PostgresJournal::open(primary, "orders", IDENTITY).unwrap();
    assert_eq!(
        local
            .consumed_revision(CHECKOUT.workflow_id, CHECKOUT.event_id, CHECKOUT.event)
            .unwrap(),
        None
    );
}

#[test]
#[ignore = "requires private PostgreSQL server binaries; see the guide"]
fn canceled_synchronous_wait_cannot_acknowledge_a_locally_committed_signal() {
    let pair = PgReplica::start().unwrap();
    let primary = pair.primary_dsn();
    let conninfo = format!("{primary} application_name=journal_cancel_test");
    PostgresJournal::create_replicated(&conninfo, "orders", IDENTITY, POLICY).unwrap();

    thread::scope(|scope| {
        let writer = scope.spawn(|| {
            let mut journal =
                PostgresJournal::open_replicated(&conninfo, "orders", IDENTITY, POLICY).unwrap();
            pair.standby_sql("SELECT pg_wal_replay_pause()").unwrap();
            eventually("standby replay paused", Duration::from_secs(5), || {
                pair.standby_sql("SELECT pg_get_wal_replay_pause_state()")
                    .map(|state| state == "paused")
            })
            .unwrap();
            let outcome = journal.commit(START);
            assert!(matches!(journal.recover(), Err(Error::ReopenRequired)));
            outcome
        });
        eventually(
            "cancel COMMIT while waiting for replay",
            Duration::from_secs(4),
            || {
                pair.primary_sql(
                    "SELECT pg_cancel_backend(pid) FROM pg_stat_activity
                 WHERE application_name = 'journal_cancel_test' AND wait_event = 'SyncRep'",
                )
                .map(|canceled| canceled == "t")
            },
        )
        .unwrap();
        assert!(matches!(
            writer.join().unwrap(),
            Err(Error::UnsupportedStorage(
                "PostgreSQL transaction replay was not confirmed; reopen before retrying"
            ))
        ));
    });
    let mut local = PostgresJournal::open(primary, "orders", IDENTITY).unwrap();
    assert_eq!(
        local
            .consumed_revision(START.workflow_id, START.event_id, START.event)
            .unwrap(),
        Some(1)
    );
    assert_eq!(
        pair.standby_sql("SELECT count(*) FROM orders.consumed_event")
            .unwrap(),
        "0"
    );
    assert!(matches!(
        PostgresJournal::open_replicated(primary, "orders", IDENTITY, POLICY),
        Err(Error::UnsupportedStorage(_))
    ));

    pair.standby_sql("SELECT pg_wal_replay_resume()").unwrap();
    let mut restored =
        PostgresJournal::open_replicated(primary, "orders", IDENTITY, POLICY).unwrap();
    assert_eq!(
        restored.commit(START).unwrap(),
        Commit::AlreadyApplied { revision: 1 }
    );
}
