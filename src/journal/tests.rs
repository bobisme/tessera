use super::*;
use crate::journal::Command;
use rusqlite::ErrorCode;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::process::{Command as Process, Stdio};

#[path = "tests/upgrades.rs"]
mod upgrades;

const IDENTITY: Identity<'_> = Identity {
    program: "fulfillment-fixture-v1",
    state_codec: "order-state-v1",
};

const INITIAL: Transition<'_> = Transition {
    workflow_id: "order-1",
    expected_revision: 0,
    event_id: "authorized",
    event: b"authorized by fixture",
    state: b"authorized",
    commands: &[
        Command {
            operation_id: "reserve",
            payload: b"one item",
        },
        Command {
            operation_id: "notify",
            payload: b"send receipt",
        },
    ],
};

const NEXT: Transition<'_> = Transition {
    workflow_id: "order-1",
    expected_revision: 1,
    event_id: "reserved",
    event: b"reservation confirmed",
    state: b"shipping",
    commands: &[Command {
        operation_id: "dispatch",
        payload: b"reservation 1",
    }],
};

fn has_code<T>(result: Result<T, Error>, code: ErrorCode) -> bool {
    matches!(result, Err(Error::Sqlite(rusqlite::Error::SqliteFailure(error, _))) if error.code == code)
}

#[test]
fn startup_refuses_history_gaps_even_when_foreign_keys_hold() {
    for (mutation, reason) in [
        (
            "DELETE FROM consumed_event WHERE revision = 1",
            "inconsistent workflow revision history",
        ),
        (
            "UPDATE workflow SET revision = 1",
            "inconsistent workflow revision history",
        ),
        (
            "UPDATE command SET ordinal = 1 WHERE revision = 2",
            "noncontiguous command ordinals",
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("orders.db");
        let mut journal = Journal::create(&path, IDENTITY).unwrap();
        journal
            .commit(Transition {
                commands: &[],
                ..INITIAL
            })
            .unwrap();
        journal.commit(NEXT).unwrap();
        drop(journal);
        let valid = Journal::open(&path, IDENTITY).unwrap();
        valid.connection.execute(mutation, []).unwrap();
        drop(valid);
        assert!(
            matches!(Journal::open(&path, IDENTITY), Err(Error::Corrupt(why)) if why == reason),
            "{mutation}"
        );
    }
}

#[test]
fn classified_transition_is_rejected_before_state_or_intents_are_written() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("orders.db");
    classified_transition(Journal::create(&path, IDENTITY).unwrap());
}

fn classified_transition(mut journal: impl WorkflowJournal) {
    use crate::observe::Classification;

    for classification in [
        Classification::Secret,
        Classification::Sensitive,
        Classification::Unknown,
    ] {
        assert!(matches!(
            journal.commit_classified(INITIAL, classification),
            Err(Error::InvalidInput("journal requires a public transition"))
        ));
    }
    let recovery = journal.recover().unwrap();
    assert!(recovery.workflows.is_empty());
    assert!(recovery.intents.is_empty());
    assert_eq!(
        journal
            .commit_classified(INITIAL, Classification::Public)
            .unwrap(),
        Commit::Applied { revision: 1 },
    );
}

#[test]
fn persists_state_events_and_ordered_intents() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("orders.db");
    workflow_history(Journal::create(&path, IDENTITY).unwrap(), || {
        Journal::open(&path, IDENTITY).unwrap()
    });
}

fn workflow_history<J: WorkflowJournal>(mut journal: J, reopen: impl FnOnce() -> J) {
    assert_eq!(journal.state("order-1").unwrap(), None);
    assert_eq!(
        journal.commit(INITIAL).unwrap(),
        Commit::Applied { revision: 1 }
    );
    assert_eq!(
        journal.commit(NEXT).unwrap(),
        Commit::Applied { revision: 2 }
    );
    // IDs are scoped to a workflow; intents need not be emitted alphabetically.
    assert_eq!(
        journal
            .commit(Transition {
                workflow_id: "order-2",
                ..INITIAL
            })
            .unwrap(),
        Commit::Applied { revision: 1 },
    );
    drop(journal);

    let mut journal = reopen();
    assert_eq!(
        journal
            .consumed_revision(INITIAL.workflow_id, INITIAL.event_id, INITIAL.event)
            .unwrap(),
        Some(1)
    );
    assert_eq!(
        journal
            .consumed_revision(INITIAL.workflow_id, "late", b"new")
            .unwrap(),
        None
    );
    assert_eq!(
        journal
            .commit(Transition {
                commands: &[],
                state: b"ignored retry",
                ..INITIAL
            })
            .unwrap(),
        Commit::AlreadyApplied { revision: 1 },
    );
    assert!(matches!(
        journal.commit(Transition {
            event: b"different",
            ..INITIAL
        }),
        Err(Error::EventConflict)
    ));
    assert!(matches!(
        journal.commit(Transition {
            event_id: "late",
            ..INITIAL
        }),
        Err(Error::StaleRevision { actual: 2 })
    ));
    let recovery = journal.recover().unwrap();
    assert_eq!(
        recovery.workflows,
        [
            WorkflowState {
                workflow_id: "order-1".into(),
                revision: 2,
                state: b"shipping".to_vec()
            },
            WorkflowState {
                workflow_id: "order-2".into(),
                revision: 1,
                state: b"authorized".to_vec()
            },
        ]
    );
    let intents: Vec<_> = recovery
        .intents
        .iter()
        .map(|intent| {
            (
                intent.workflow_id.as_str(),
                intent.revision,
                intent.ordinal,
                intent.operation_id.as_str(),
                intent.payload.as_slice(),
            )
        })
        .collect();
    assert_eq!(
        intents,
        [
            ("order-1", 1, 0, "reserve", b"one item".as_slice()),
            ("order-1", 1, 1, "notify", b"send receipt"),
            ("order-1", 2, 0, "dispatch", b"reservation 1"),
            ("order-2", 1, 0, "reserve", b"one item"),
            ("order-2", 1, 1, "notify", b"send receipt"),
        ]
    );
}

#[test]
fn rolls_back_state_event_and_earlier_intent_on_late_conflict() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("orders.db");
    late_conflict(Journal::create(&path, IDENTITY).unwrap(), || {
        Journal::open(&path, IDENTITY).unwrap()
    });
}

fn late_conflict<J: WorkflowJournal>(mut journal: J, reopen: impl FnOnce() -> J) {
    journal.commit(INITIAL).unwrap();
    let before = journal.recover().unwrap();
    let commands = [NEXT.commands[0], INITIAL.commands[0]];
    assert!(matches!(
        journal.commit(Transition {
            commands: &commands,
            ..NEXT
        }),
        Err(Error::OperationConflict)
    ));
    assert_eq!(journal.recover().unwrap(), before);
    drop(journal);
    let mut journal = reopen();
    assert_eq!(journal.recover().unwrap(), before);
    assert_eq!(
        journal.commit(NEXT).unwrap(),
        Commit::Applied { revision: 2 }
    );
}

#[cfg(all(unix, feature = "durable-postgres"))]
#[path = "../../tests/support/postgres.rs"]
mod postgres;

#[cfg(all(unix, feature = "durable-postgres"))]
#[test]
#[ignore = "requires private PostgreSQL server binaries; see the guide"]
fn postgres_workflow_parity() {
    use crate::journal::PostgresJournal;
    let cluster = postgres::Cluster::start();
    let conninfo = cluster.conninfo();
    workflow_history(
        PostgresJournal::create(&conninfo, "history", IDENTITY).unwrap(),
        || {
            cluster.restart_immediate();
            PostgresJournal::open(&conninfo, "history", IDENTITY).unwrap()
        },
    );
    late_conflict(
        PostgresJournal::create(&conninfo, "conflicts", IDENTITY).unwrap(),
        || PostgresJournal::open(&conninfo, "conflicts", IDENTITY).unwrap(),
    );
    classified_transition(PostgresJournal::create(&conninfo, "classified", IDENTITY).unwrap());
}

#[test]
fn refuses_second_writer_until_drop() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("orders.db");
    let journal = Journal::create(&path, IDENTITY).unwrap();
    assert!(has_code(
        Journal::open(&path, IDENTITY),
        ErrorCode::DatabaseBusy
    ));
    drop(journal);
    let journal = Journal::open(&path, IDENTITY).unwrap();
    assert!(has_code(
        Journal::open(&path, IDENTITY),
        ErrorCode::DatabaseBusy
    ));
    drop(journal);
    Journal::open(&path, IDENTITY).unwrap();
}

#[test]
fn refuses_missing_foreign_and_incompatible_storage() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("orders.db");
    assert!(
        matches!(Journal::open(&path, IDENTITY), Err(Error::Io(error)) if error.kind() == io::ErrorKind::NotFound)
    );
    assert!(!path.exists());
    File::create(&path).unwrap();
    assert!(matches!(
        Journal::open(&path, IDENTITY),
        Err(Error::Incompatible(_))
    ));
    assert!(
        matches!(Journal::create(&path, IDENTITY), Err(Error::Io(error)) if error.kind() == io::ErrorKind::AlreadyExists)
    );
    let path = dir.path().join("valid.db");
    drop(Journal::create(&path, IDENTITY).unwrap());
    for wrong in [
        Identity {
            program: "other-program",
            ..IDENTITY
        },
        Identity {
            state_codec: "other-codec",
            ..IDENTITY
        },
    ] {
        assert!(matches!(
            Journal::open(&path, wrong),
            Err(Error::Incompatible(_))
        ));
    }
    Connection::open(&path)
        .unwrap()
        .pragma_update(None, "user_version", 99)
        .unwrap();
    assert!(matches!(
        Journal::open(&path, IDENTITY),
        Err(Error::Incompatible(_))
    ));
}

#[cfg(unix)]
#[test]
fn refuses_unwritable_rollback_journal_at_startup() {
    use std::fs::{Permissions, set_permissions};
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("orders.db");
    drop(Journal::create(&path, IDENTITY).unwrap());
    set_permissions(dir.path(), Permissions::from_mode(0o500)).unwrap();
    // Skip when the test user can bypass directory permission bits.
    let can_write = File::create(dir.path().join("permission-probe")).is_ok();
    let result = Journal::open(&path, IDENTITY);
    set_permissions(dir.path(), Permissions::from_mode(0o700)).unwrap();
    if !can_write {
        assert!(matches!(result, Err(Error::Sqlite(_))));
    }
}

#[test]
fn checks_durability_settings_and_refuses_wal() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("orders.db");
    let journal = Journal::create(&path, IDENTITY).unwrap();
    verify_settings(&journal.connection).unwrap();
    drop(journal);
    let connection = Connection::open(&path).unwrap();
    connection
        .pragma_update(None, "journal_mode", "WAL")
        .unwrap();
    drop(connection);
    assert!(matches!(
        Journal::open(&path, IDENTITY),
        Err(Error::UnsupportedStorage(_))
    ));
    let mode: String = Connection::open(&path)
        .unwrap()
        .pragma_query_value(None, "journal_mode", |row| row.get(0))
        .unwrap();
    assert_eq!(mode, "wal");
}

#[test]
fn refuses_corrupt_database_and_schema() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("orders.db");
    drop(Journal::create(&path, IDENTITY).unwrap());
    let connection = Connection::open(&path).unwrap();
    connection.execute("DROP TABLE command", []).unwrap();
    drop(connection);
    assert!(matches!(
        Journal::open(&path, IDENTITY),
        Err(Error::Corrupt(_))
    ));
    let path = dir.path().join("corrupt.db");
    drop(Journal::create(&path, IDENTITY).unwrap());
    OpenOptions::new()
        .write(true)
        .open(&path)
        .unwrap()
        .write_all(b"broken header")
        .unwrap();
    assert!(has_code(
        Journal::open(&path, IDENTITY),
        ErrorCode::NotADatabase
    ));
}

#[test]
fn refuses_orphaned_intent_even_when_the_schema_is_intact() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("orders.db");
    drop(Journal::create(&path, IDENTITY).unwrap());
    let connection = Connection::open(&path).unwrap();
    connection
        .pragma_update(None, "foreign_keys", false)
        .unwrap();
    connection
        .execute(
            "INSERT INTO command VALUES ('missing', 1, 0, 'dispatch', X'00')",
            [],
        )
        .unwrap();
    drop(connection);
    assert!(matches!(
        Journal::open(&path, IDENTITY),
        Err(Error::Corrupt("SQLite foreign key check failed"))
    ));
}

#[test]
fn sqlite_full_requires_reopen_and_preserves_committed_state() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("orders.db");
    let mut journal = Journal::create(&path, IDENTITY).unwrap();
    journal.commit(INITIAL).unwrap();
    let before = journal.recover().unwrap();
    let pages: i64 = journal
        .connection
        .pragma_query_value(None, "page_count", |row| row.get(0))
        .unwrap();
    journal
        .connection
        .pragma_update(None, "max_page_count", pages)
        .unwrap();
    let commands = [
        NEXT.commands[0],
        Command {
            operation_id: "large",
            payload: &vec![b'X'; 1024 * 1024],
        },
    ];
    assert!(has_code(
        journal.commit(Transition {
            commands: &commands,
            ..NEXT
        }),
        ErrorCode::DiskFull
    ));
    assert!(matches!(journal.recover(), Err(Error::ReopenRequired)));
    assert!(matches!(journal.commit(NEXT), Err(Error::ReopenRequired)));
    drop(journal);

    let mut journal = Journal::open(&path, IDENTITY).unwrap();
    assert_eq!(journal.recover().unwrap(), before);
    assert_eq!(
        journal.commit(NEXT).unwrap(),
        Commit::Applied { revision: 2 }
    );
}

// Subprocess entry point for the kill/restart fixture. Keep the live SQLite
// connection (and, before commit, its transaction) blocked on a pipe.
#[test]
fn crash_child() {
    let Some(path) = std::env::var_os("TESSERA_TEST_JOURNAL_PATH") else {
        return;
    };
    let mut journal = Journal::open(path, IDENTITY).unwrap();
    let tx = journal
        .connection
        .transaction_with_behavior(TransactionBehavior::Exclusive)
        .unwrap();
    tx.pragma_update(None, "cache_size", 4).unwrap();
    let large_state = vec![b'X'; 1024 * 1024];
    assert_eq!(
        stage(
            &tx,
            Transition {
                state: &large_state,
                ..NEXT
            }
        )
        .unwrap(),
        Commit::Applied { revision: 2 }
    );
    if std::env::var_os("TESSERA_TEST_JOURNAL_COMMIT").unwrap() == "yes" {
        tx.commit().unwrap();
        ready_and_block();
    } else {
        ready_and_block();
        tx.rollback().unwrap();
    }
}

fn ready_and_block() {
    println!("journal-child-ready");
    io::stdout().flush().unwrap();
    let _ = io::stdin().read(&mut [0u8]).unwrap();
}

#[test]
fn process_kill_recovers_hot_journal_or_committed_intent() {
    for committed in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("orders.db");
        let mut journal = Journal::create(&path, IDENTITY).unwrap();
        journal.commit(INITIAL).unwrap();
        let before = journal.recover().unwrap();
        drop(journal);
        let original_size = std::fs::metadata(&path).unwrap().len();

        let mut child = Process::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                concat!(module_path!(), "::crash_child").trim_start_matches("tessera::"),
                "--nocapture",
            ])
            .env("TESSERA_TEST_JOURNAL_PATH", &path)
            .env(
                "TESSERA_TEST_JOURNAL_COMMIT",
                if committed { "yes" } else { "no" },
            )
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let ready = BufReader::new(child.stdout.take().unwrap())
            .lines()
            .any(|line| line.unwrap() == "journal-child-ready");
        let spilled = std::fs::metadata(&path).unwrap().len() > original_size;
        let busy = has_code(Journal::open(&path, IDENTITY), ErrorCode::DatabaseBusy);
        child.kill().unwrap();
        assert!(!child.wait().unwrap().success());
        assert!(ready);
        assert!(
            spilled,
            "the child must have written database pages before it was killed"
        );
        assert!(busy, "the child must hold the exclusive lock");

        let mut journal = Journal::open(&path, IDENTITY).unwrap();
        if committed {
            let after = journal.recover().unwrap();
            assert_eq!(after.workflows[0].revision, 2);
            assert_eq!(after.workflows[0].state, vec![b'X'; 1024 * 1024]);
            assert_eq!(&after.intents[..2], &before.intents);
            assert_eq!(after.intents[2].operation_id, "dispatch");
            assert_eq!(
                journal.commit(NEXT).unwrap(),
                Commit::AlreadyApplied { revision: 2 }
            );
        } else {
            assert_eq!(journal.recover().unwrap(), before);
            assert_eq!(
                journal.commit(NEXT).unwrap(),
                Commit::Applied { revision: 2 }
            );
        }
    }
}
