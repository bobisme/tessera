#![cfg(all(unix, feature = "durable-postgres"))]

#[cfg(feature = "durable-sqlite")]
#[path = "support/fenced_provider.rs"]
mod fenced_provider;
#[path = "support/postgres.rs"]
mod postgres;

use postgres::Cluster;
use std::sync::{Arc, Barrier, mpsc};
use std::thread;
use std::time::Duration;
use tessera::journal::{
    Command, Commit, Error, Identity, PostgresJournal, SqlParam, Transition, WorkflowJournal,
};
use tessera::observe::Classification;

const IDENTITY: Identity<'_> = Identity {
    program: "checkout/1",
    state_codec: "cart/1",
};
const START: Transition<'_> = Transition {
    workflow_id: "cart💡",
    expected_revision: 0,
    event_id: "start",
    event: b"\x00\xff",
    state: b"open\x00\xff",
    commands: &[Command {
        operation_id: "notify",
        payload: b"",
    }],
};
const NEXT: Transition<'_> = Transition {
    expected_revision: 1,
    event_id: "checkout",
    event: b"ready",
    state: b"closed",
    commands: &[Command {
        operation_id: "pay",
        payload: b"\x00\xff",
    }],
    ..START
};

#[test]
#[ignore = "requires private PostgreSQL server binaries; see the guide"]
fn concurrent_writers_snapshot_and_schema_isolation() {
    let cluster = Cluster::start();
    let conninfo = cluster.conninfo();
    assert!(matches!(
        PostgresJournal::open(&conninfo, "orders", IDENTITY),
        Err(Error::Incompatible(_))
    ));
    let mut writer = PostgresJournal::create(&conninfo, "orders", IDENTITY).unwrap();
    assert!(PostgresJournal::create(&conninfo, "orders", IDENTITY).is_err());
    let wrong = Identity {
        state_codec: "cart/2",
        ..IDENTITY
    };
    assert!(matches!(
        PostgresJournal::open(&conninfo, "orders", wrong),
        Err(Error::Incompatible(_))
    ));
    let mut other = PostgresJournal::create(&conninfo, "other_orders", IDENTITY).unwrap();

    let (staged_tx, staged_rx) = mpsc::channel();
    let (read_tx, read_rx) = mpsc::channel();
    let (committed_tx, committed_rx) = mpsc::channel();
    thread::scope(|scope| {
        let conninfo = &conninfo;
        scope.spawn(move || {
            let mut reader = PostgresJournal::open(conninfo, "orders", IDENTITY).unwrap();
            reader
                .read_transaction(move |tx| {
                    staged_rx.recv_timeout(Duration::from_secs(3)).unwrap();
                    assert!(tx.recover()?.workflows.is_empty());
                    assert!(tx.recover()?.intents.is_empty());
                    read_tx.send(()).unwrap();
                    committed_rx.recv_timeout(Duration::from_secs(3)).unwrap();
                    assert!(tx.recover()?.workflows.is_empty());
                    assert!(tx.recover()?.intents.is_empty());
                    Ok(())
                })
                .unwrap();
        });
        writer
            .write_transaction(|tx| {
                assert_eq!(
                    tx.stage(START, Classification::Public)?,
                    Commit::Applied { revision: 1 }
                );
                staged_tx.send(()).unwrap();
                read_rx.recv_timeout(Duration::from_secs(3)).unwrap();
                assert_eq!(other.commit(START)?, Commit::Applied { revision: 1 });
                Ok(())
            })
            .unwrap();
        committed_tx.send(()).unwrap();
    });
    let mut reader = PostgresJournal::open(&conninfo, "orders", IDENTITY).unwrap();
    assert_eq!(reader.recover().unwrap().workflows[0].state, START.state);
    assert_eq!(
        reader.recover().unwrap().intents[0].payload,
        START.commands[0].payload
    );

    let race = |first, second| {
        thread::scope(|scope| {
            let ready = Arc::new(Barrier::new(3));
            let launch = |transition| {
                let ready = Arc::clone(&ready);
                let conninfo = &conninfo;
                scope.spawn(move || {
                    let journal = PostgresJournal::open(conninfo, "orders", IDENTITY);
                    ready.wait();
                    journal.unwrap().commit(transition)
                })
            };
            let a = launch(first);
            let b = launch(second);
            ready.wait();
            [a.join().unwrap(), b.join().unwrap()]
        })
    };
    let competing = Transition {
        event_id: "cancel",
        ..NEXT
    };
    let results = race(NEXT, competing);
    assert_eq!(
        results
            .iter()
            .filter(|out| matches!(out, Ok(Commit::Applied { revision: 2 })))
            .count(),
        1
    );
    assert_eq!(
        results
            .iter()
            .filter(|out| matches!(out, Err(Error::StaleRevision { actual: 2 })))
            .count(),
        1
    );
    let finish = Transition {
        expected_revision: 2,
        event_id: "finish",
        commands: &[],
        ..NEXT
    };
    let finish_retry = Transition {
        state: b"ignored",
        ..finish
    };
    let results = race(finish, finish_retry);
    assert_eq!(
        results
            .iter()
            .filter(|out| matches!(out, Ok(Commit::Applied { revision: 3 })))
            .count(),
        1
    );
    assert_eq!(
        results
            .iter()
            .filter(|out| matches!(out, Ok(Commit::AlreadyApplied { revision: 3 })))
            .count(),
        1
    );
    assert_eq!(reader.recover().unwrap().intents.len(), 2);
    let isolated = other.recover().unwrap();
    assert_eq!(isolated.workflows[0].revision, 1);
    assert_eq!(isolated.intents.len(), 1);
}

#[test]
#[ignore = "requires private PostgreSQL server binaries; see the guide"]
fn atomic_extension_and_crash_restart() {
    let cluster = Cluster::start();
    let conninfo = cluster.conninfo();
    let mut journal = PostgresJournal::create(&conninfo, "orders", IDENTITY).unwrap();
    journal
        .write_transaction(|tx| {
            tx.query(
                "CREATE TABLE dispatch (key text PRIMARY KEY, token bigint)",
                &[],
            )?;
            tx.query(
                "INSERT INTO dispatch VALUES ($1, $2)",
                &[SqlParam::Text("notify'; --"), SqlParam::I64(1)],
            )?;
            tx.stage(START, Classification::Public)
        })
        .unwrap();
    let before = journal.recover().unwrap();

    let duplicate = Transition {
        commands: START.commands,
        ..NEXT
    };
    assert!(matches!(
        journal.write_transaction(|tx| {
            tx.query("UPDATE dispatch SET token = 2", &[])?;
            assert!(matches!(
                tx.stage(duplicate, Classification::Public),
                Err(Error::OperationConflict)
            ));
            Ok(())
        }),
        Err(Error::InvalidInput(_))
    ));
    assert_eq!(journal.recover().unwrap(), before);
    assert_token(&mut journal, "1");

    let lost = journal.write_transaction(|tx| {
        tx.query("UPDATE dispatch SET token = 3", &[])?;
        tx.stage(NEXT, Classification::Public)?;
        cluster.restart_immediate();
        Ok(())
    });
    assert!(matches!(lost, Err(Error::Postgres { .. })));
    assert!(matches!(journal.recover(), Err(Error::ReopenRequired)));
    let mut journal = PostgresJournal::open(&conninfo, "orders", IDENTITY).unwrap();
    assert_eq!(journal.recover().unwrap(), before);
    assert_eq!(
        journal
            .consumed_revision(START.workflow_id, NEXT.event_id, NEXT.event)
            .unwrap(),
        None
    );
    assert_token(&mut journal, "1");
    assert_eq!(
        journal.commit(NEXT).unwrap(),
        Commit::Applied { revision: 2 }
    );
}

fn assert_token(journal: &mut PostgresJournal, expected: &str) {
    journal
        .read_transaction(|tx| {
            let rows = tx.query(
                "SELECT token FROM dispatch WHERE key = $1",
                &[SqlParam::Text("notify'; --")],
            )?;
            assert_eq!(rows.text(0, 0)?, Some(expected));
            Ok(())
        })
        .unwrap();
}

#[test]
#[ignore = "requires private PostgreSQL server binaries; see the guide"]
fn rejects_over_limit_transition_and_bounds_server_transactions() {
    let cluster = Cluster::start();
    let conninfo = cluster.conninfo();
    let mut journal = PostgresJournal::create(&conninfo, "orders", IDENTITY).unwrap();
    let mut competing = PostgresJournal::open(&conninfo, "orders", IDENTITY).unwrap();
    let at_limit = vec![0xff; PostgresJournal::MAX_PAYLOAD_BYTES];
    let id = "x".repeat(PostgresJournal::MAX_ID_BYTES);
    let commands: Vec<_> = (0..=PostgresJournal::MAX_COMMANDS)
        .map(|index| index.to_string())
        .collect();
    let commands: Vec<_> = commands
        .iter()
        .map(|id| Command {
            operation_id: id,
            payload: b"",
        })
        .collect();
    let large = Transition {
        workflow_id: &id,
        state: &at_limit,
        event: b"",
        commands: &commands[..PostgresJournal::MAX_COMMANDS],
        ..START
    };
    for input in [
        Transition {
            event: b"one too many",
            ..large
        },
        Transition {
            commands: &commands,
            ..large
        },
        Transition {
            workflow_id: &format!("{id}z"),
            ..large
        },
    ] {
        assert!(matches!(journal.commit(input), Err(Error::InvalidInput(_))));
    }
    assert!(journal.recover().unwrap().workflows.is_empty());
    assert_eq!(
        journal.commit(large).unwrap(),
        Commit::Applied { revision: 1 }
    );
    assert_eq!(journal.state(&id).unwrap().unwrap().state, at_limit);

    journal.write_transaction(|tx| {
        let rows = tx.query(
            "SELECT current_setting('lock_timeout'), current_setting('statement_timeout'),
                    current_setting('idle_in_transaction_session_timeout'), current_setting('transaction_timeout'),
                    current_setting('synchronous_commit'), current_setting('fsync'),
                    current_setting('full_page_writes')",
            &[],
        )?;
        for (col, expected) in ["2s", "5s", "5s", "15s", "on", "on", "on"].iter().enumerate() {
            assert_eq!(rows.text(0, col)?, Some(*expected));
        }
        assert!(has_sqlstate(competing.commit(START), "55P03"));
        assert!(matches!(competing.recover(), Err(Error::ReopenRequired)));
        Ok(())
    }).unwrap();

    let mut journal = PostgresJournal::open(&conninfo, "orders", IDENTITY).unwrap();
    let timed_out = journal.write_transaction(|tx| {
        tx.stage(START, Classification::Public)?;
        tx.query("SELECT pg_sleep(10)", &[])?;
        Ok(())
    });
    assert!(has_sqlstate(timed_out, "57014"));
    let mut journal = PostgresJournal::open(&conninfo, "orders", IDENTITY).unwrap();
    assert!(journal.state(START.workflow_id).unwrap().is_none());
    let mut successful_sleeps = 0;
    let timed_out = journal.write_transaction(|tx| {
        tx.stage(START, Classification::Public)?;
        for _ in 0..4 {
            tx.query("SELECT pg_sleep(4)", &[])?;
            successful_sleeps += 1;
        }
        Ok(())
    });
    assert!(matches!(timed_out, Err(Error::Postgres { .. })));
    assert_eq!(
        successful_sleeps, 3,
        "individual statements fit but total time exceeded the transaction deadline"
    );
    let mut journal = PostgresJournal::open(&conninfo, "orders", IDENTITY).unwrap();
    assert!(journal.state(START.workflow_id).unwrap().is_none());
}

fn has_sqlstate<T>(result: Result<T, Error>, expected: &str) -> bool {
    matches!(result, Err(Error::Postgres { sqlstate: Some(code) }) if code == expected)
}

#[test]
#[ignore = "requires private PostgreSQL server binaries; see the guide"]
fn lease_contenders_and_database_guard_are_isolated() {
    let cluster = Cluster::start();
    let conninfo = cluster.conninfo();
    let mut journal = PostgresJournal::create(&conninfo, "orders", IDENTITY).unwrap();
    let mut separate = PostgresJournal::create(&conninfo, "another_orders", IDENTITY).unwrap();
    let ttl = Duration::from_secs(60);
    for invalid in [Duration::ZERO, Duration::from_secs(86_401)] {
        assert!(matches!(
            journal.acquire_lease(START.workflow_id, "first", invalid),
            Err(Error::InvalidInput(_))
        ));
    }

    let ready = Barrier::new(3);
    let acquire = |worker| {
        let mut connection = PostgresJournal::open(&conninfo, "orders", IDENTITY).unwrap();
        ready.wait();
        connection
            .acquire_lease(START.workflow_id, worker, ttl)
            .unwrap()
    };
    let lease = thread::scope(|scope| {
        let a = scope.spawn(move || acquire("first"));
        let b = scope.spawn(move || acquire("second"));
        ready.wait();
        match (a.join().unwrap(), b.join().unwrap()) {
            (Some(lease), None) | (None, Some(lease)) => lease,
            result => panic!("expected one lease winner, got {result:?}"),
        }
    });
    assert_eq!(lease.epoch(), 1);
    assert_eq!(lease.workflow_id(), START.workflow_id);
    assert!(
        journal
            .acquire_lease(START.workflow_id, lease.worker_id(), ttl)
            .unwrap()
            .is_none()
    );
    journal.renew_lease(&lease, ttl).unwrap();
    let other_lease = separate
        .acquire_lease(START.workflow_id, lease.worker_id(), ttl)
        .unwrap()
        .unwrap();
    assert_eq!(other_lease.epoch(), lease.epoch());
    assert!(matches!(
        separate.renew_lease(&lease, ttl),
        Err(Error::LeaseLost)
    ));
    assert!(matches!(journal.commit(START), Err(Error::LeaseRequired)));

    let mut reader = PostgresJournal::open(&conninfo, "orders", IDENTITY).unwrap();
    reader
        .read_transaction(|snapshot| {
            assert!(snapshot.recover()?.workflows.is_empty());
            journal.write_fenced_transaction(&lease, |tx| {
                assert_eq!(
                    tx.stage(START, Classification::Public)?,
                    Commit::Applied { revision: 1 }
                );
                assert_eq!(tx.recover()?.intents.len(), 1);
                assert!(snapshot.recover()?.intents.is_empty());
                Ok(())
            })?;
            assert!(snapshot.recover()?.workflows.is_empty());
            Ok(())
        })
        .unwrap();
    assert_eq!(reader.recover().unwrap().intents.len(), 1);
    assert!(matches!(journal.commit(START), Err(Error::LeaseRequired)));
    assert!(matches!(
        journal.write_fenced_transaction(&lease, |tx| {
            tx.stage(
                Transition {
                    workflow_id: "other",
                    ..NEXT
                },
                Classification::Public,
            )
        }),
        Err(Error::InvalidInput(_))
    ));

    // A separate plain SQL transaction cannot reuse the previously authorized
    // transaction ID. Probe all three tables, including a direct UPDATE.
    for sql in [
        "UPDATE workflow SET state = ''::bytea WHERE workflow_id = $1",
        "DELETE FROM consumed_event WHERE workflow_id = $1",
        "DELETE FROM command WHERE workflow_id = $1",
    ] {
        let mut plain = PostgresJournal::open(&conninfo, "orders", IDENTITY).unwrap();
        assert!(has_sqlstate(
            plain.write_transaction(|tx| tx.query(sql, &[SqlParam::Text(START.workflow_id)])),
            "23514"
        ));
    }
    assert_eq!(
        reader.state(START.workflow_id).unwrap().unwrap().state,
        START.state
    );
    assert!(reader.state("other").unwrap().is_none());
    assert!(separate.state(START.workflow_id).unwrap().is_none());
    assert_eq!(
        journal
            .commit(Transition {
                workflow_id: "unleased",
                ..START
            })
            .unwrap(),
        Commit::Applied { revision: 1 }
    );
}

#[test]
#[ignore = "requires private PostgreSQL server binaries; see the guide"]
fn legacy_schema_installs_guards_without_losing_workflow_history() {
    let cluster = Cluster::start();
    let conninfo = cluster.conninfo();
    let mut original = PostgresJournal::create(&conninfo, "orders", IDENTITY).unwrap();
    original
        .write_transaction(|tx| {
            // Reconstruct the pre-lease schema.
            tx.query("DROP FUNCTION guard_workflow_lease() CASCADE", &[])?;
            tx.query("DROP TABLE workflow_lease", &[])?;
            tx.query("CREATE TABLE workflow_lease (host_data text)", &[])?;
            Ok(())
        })
        .unwrap();
    assert_eq!(
        original.commit(START).unwrap(),
        Commit::Applied { revision: 1 }
    );
    // A legacy extension with the same name is not mistaken for lease
    // authority. It must be moved before that journal opts into leases.
    original
        .write_transaction(|tx| {
            tx.query("ALTER TABLE workflow_lease RENAME TO host_leases", &[])?;
            Ok(())
        })
        .unwrap();
    let mut new_client = PostgresJournal::open(&conninfo, "orders", IDENTITY).unwrap();
    let lease = new_client
        .acquire_lease(START.workflow_id, "upgraded", Duration::from_secs(60))
        .unwrap()
        .unwrap();
    assert_eq!(lease.epoch(), 1);
    assert!(matches!(original.commit(NEXT), Err(Error::LeaseRequired)));
    assert_eq!(
        new_client
            .write_fenced_transaction(&lease, |tx| tx.stage(NEXT, Classification::Public))
            .unwrap(),
        Commit::Applied { revision: 2 }
    );
    assert_eq!(original.recover().unwrap().intents.len(), 2);
}

#[test]
#[ignore = "requires private PostgreSQL server binaries; see the guide"]
fn lease_expiring_inside_completion_rolls_back_every_write() {
    let cluster = Cluster::start();
    let conninfo = cluster.conninfo();
    let mut journal = PostgresJournal::create(&conninfo, "orders", IDENTITY).unwrap();
    journal
        .write_transaction(|tx| {
            tx.query("CREATE TABLE receipt (id text PRIMARY KEY)", &[])?;
            Ok(())
        })
        .unwrap();
    let old = journal
        .acquire_lease(START.workflow_id, "old", Duration::from_secs(2))
        .unwrap()
        .unwrap();
    let late = journal.write_fenced_transaction(&old, |tx| {
        tx.query("INSERT INTO receipt VALUES ('late')", &[])?;
        assert_eq!(
            tx.stage(START, Classification::Public)?,
            Commit::Applied { revision: 1 }
        );
        tx.query(
            "SELECT pg_sleep_until(expires_at + interval '10 milliseconds')
               FROM workflow_lease WHERE workflow_id = $1",
            &[SqlParam::Text(START.workflow_id)],
        )?;
        Ok(())
    });
    assert!(matches!(late, Err(Error::LeaseLost)));
    assert!(journal.recover().unwrap().workflows.is_empty());
    assert!(journal.recover().unwrap().intents.is_empty());
    assert!(
        journal
            .consumed_revision(START.workflow_id, START.event_id, START.event)
            .unwrap()
            .is_none()
    );
    journal
        .read_transaction(|tx| {
            assert!(tx.query("SELECT id FROM receipt", &[])?.is_empty());
            Ok(())
        })
        .unwrap();
    let ttl = Duration::from_secs(60);
    assert!(matches!(
        journal.renew_lease(&old, ttl),
        Err(Error::LeaseLost)
    ));
    assert!(matches!(journal.commit(START), Err(Error::LeaseRequired)));
    cluster.restart_immediate();
    let mut replacement = PostgresJournal::open(&conninfo, "orders", IDENTITY).unwrap();
    let new = replacement
        .acquire_lease(START.workflow_id, "replacement", ttl)
        .unwrap()
        .unwrap();
    assert_eq!(new.epoch(), old.epoch() + 1);
    assert!(matches!(
        replacement.write_fenced_transaction(&old, |_| panic!("stale callback ran")),
        Err::<(), _>(Error::LeaseLost)
    ));
    replacement
        .write_fenced_transaction(&new, |tx| {
            tx.query("INSERT INTO receipt VALUES ('current')", &[])?;
            tx.stage(START, Classification::Public)
        })
        .unwrap();
    assert_eq!(replacement.recover().unwrap().intents.len(), 1);
    replacement
        .read_transaction(|tx| {
            assert_eq!(
                tx.query("SELECT id FROM receipt", &[])?.text(0, 0)?,
                Some("current")
            );
            Ok(())
        })
        .unwrap();
}

fn wait_for_server_expiry(journal: &mut PostgresJournal) {
    journal
        .read_transaction(|tx| {
            tx.query(
                "SELECT pg_sleep_until(expires_at + interval '10 milliseconds')
                   FROM workflow_lease WHERE workflow_id = $1",
                &[SqlParam::Text(START.workflow_id)],
            )?;
            Ok(())
        })
        .unwrap();
}

#[test]
#[ignore = "child of lease_survives_worker_process_replacement"]
fn lease_worker_process() {
    let Some(conninfo) = std::env::var_os("TESSERA_TEST_LEASE_CHILD_CONNINFO") else {
        return;
    };
    let mut journal =
        PostgresJournal::open(conninfo.to_str().unwrap(), "orders", IDENTITY).unwrap();
    journal
        .acquire_lease(START.workflow_id, "old process", Duration::from_secs(4))
        .unwrap()
        .unwrap();
    std::fs::write(
        std::env::var_os("TESSERA_TEST_LEASE_CHILD_READY").unwrap(),
        b"committed",
    )
    .unwrap();
    assert_eq!(
        std::io::copy(&mut std::io::stdin(), &mut std::io::sink()).unwrap(),
        0
    );
}

#[test]
#[ignore = "requires private PostgreSQL server binaries; see the guide"]
fn lease_survives_worker_process_replacement() {
    use std::process::{Command as ProcessCommand, Stdio};
    use std::time::Instant;

    let cluster = Cluster::start();
    let conninfo = cluster.conninfo();
    let mut journal = PostgresJournal::create(&conninfo, "orders", IDENTITY).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let ready = dir.path().join("committed");
    let mut child = ProcessCommand::new(std::env::current_exe().unwrap())
        .args(["--ignored", "--exact", "lease_worker_process"])
        .env("TESSERA_TEST_LEASE_CHILD_CONNINFO", &conninfo)
        .env("TESSERA_TEST_LEASE_CHILD_READY", &ready)
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    while !ready.exists() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(10));
    }
    child.kill().unwrap();
    assert!(!child.wait().unwrap().success());
    assert!(ready.exists(), "worker never committed its lease");
    let ttl = Duration::from_secs(60);
    assert!(
        journal
            .acquire_lease(START.workflow_id, "new process", ttl)
            .unwrap()
            .is_none()
    );
    wait_for_server_expiry(&mut journal);
    let replacement = journal
        .acquire_lease(START.workflow_id, "new process", ttl)
        .unwrap()
        .unwrap();
    assert_eq!(replacement.epoch(), 2);
}

#[test]
#[cfg(feature = "durable-sqlite")]
#[ignore = "requires private PostgreSQL server binaries; see the guide"]
fn partition_loses_renewal_reply_and_replacement_recovers_provider_receipt() {
    use fenced_provider::{Outcome, Payments};
    use std::io::{Read, Write};
    use std::net::Shutdown;
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Instant;

    let cluster = Cluster::start();
    let conninfo = cluster.conninfo();
    let mut replacement = PostgresJournal::create(&conninfo, "orders", IDENTITY).unwrap();
    let home = std::env::var_os("HOME").unwrap();
    let proxy = tempfile::Builder::new()
        .prefix(".pgp-")
        .tempdir_in(home)
        .unwrap();
    let listener = UnixListener::bind(proxy.path().join(".s.PGSQL.5432")).unwrap();
    let proxy_path = proxy
        .path()
        .to_str()
        .unwrap()
        .replace('\\', "\\\\")
        .replace('\'', "\\'");
    let proxy_conninfo = format!(
        "host='{proxy_path}' port=5432 dbname=postgres user=tessera_test sslmode=disable gssencmode=disable"
    );
    let server_socket = cluster.socket_dir().join(".s.PGSQL.5432");
    let (connected_tx, connected_rx) = mpsc::channel();
    let suppress_replies = Arc::new(AtomicBool::new(false));
    let suppress = Arc::clone(&suppress_replies);
    let bridge = thread::spawn(move || {
        let (mut client, _) = listener.accept().unwrap();
        let mut server = UnixStream::connect(server_socket).unwrap();
        connected_tx
            .send([client.try_clone().unwrap(), server.try_clone().unwrap()])
            .unwrap();
        let mut request_in = client.try_clone().unwrap();
        let mut request_out = server.try_clone().unwrap();
        let requests = thread::spawn(move || std::io::copy(&mut request_in, &mut request_out));
        let mut header = [0; 5];
        while server.read_exact(&mut header).is_ok() {
            let length = u32::from_be_bytes(header[1..].try_into().unwrap()) as usize;
            let mut payload = vec![0; length - 4];
            server.read_exact(&mut payload).unwrap();
            if suppress.load(Ordering::Acquire) && header[0] == b'C' && payload == b"COMMIT\0" {
                // Keep the frontend socket open until the controller cuts
                // both links. No acknowledgement can reach the worker.
                break;
            }
            if client
                .write_all(&header)
                .and_then(|_| client.write_all(&payload))
                .is_err()
            {
                break;
            }
        }
        requests.join().unwrap().ok();
    });
    let workflow = START.workflow_id;
    let (lease_tx, lease_rx) = mpsc::channel();
    let (renew_tx, renew_rx) = mpsc::channel();
    let renewal = thread::spawn(move || {
        let mut old_connection =
            PostgresJournal::open(&proxy_conninfo, "orders", IDENTITY).unwrap();
        let lease = old_connection
            .acquire_lease(workflow, "partitioned", Duration::from_secs(2))
            .unwrap()
            .unwrap();
        old_connection
            .write_fenced_transaction(&lease, |tx| {
                tx.stage(
                    Transition {
                        commands: &[Command {
                            operation_id: "bill",
                            payload: b"25",
                        }],
                        ..START
                    },
                    Classification::Public,
                )
            })
            .unwrap();
        lease_tx.send(lease.clone()).unwrap();
        renew_rx.recv().unwrap();
        let out = old_connection.renew_lease(&lease, Duration::from_secs(4));
        let poisoned = matches!(old_connection.recover(), Err(Error::ReopenRequired));
        (out, poisoned)
    });
    let sockets = connected_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    let old = lease_rx.recv_timeout(Duration::from_secs(2)).unwrap();

    let dir = tempfile::tempdir().unwrap();
    let provider_path = dir.path().join("provider.sqlite");
    let mut stale_provider = Payments::open(&provider_path).unwrap();
    assert!(stale_provider.install(workflow, old.epoch()).unwrap());
    assert_eq!(
        stale_provider
            .charge(workflow, old.epoch(), "bill", 25)
            .unwrap(),
        Outcome::Charged(1)
    );

    let expiry = |journal: &mut PostgresJournal| {
        journal
            .read_transaction(|tx| {
                let rows = tx.query(
                    "SELECT expires_at::text FROM workflow_lease WHERE workflow_id = $1",
                    &[SqlParam::Text(workflow)],
                )?;
                Ok(rows.text(0, 0)?.unwrap().to_owned())
            })
            .unwrap()
    };
    let original_expiry = expiry(&mut replacement);
    suppress_replies.store(true, Ordering::Release);
    renew_tx.send(()).unwrap();
    // Observe the committed renewal on a separate connection before
    // disconnecting the worker that never received its COMMIT response.
    let deadline = Instant::now() + Duration::from_secs(3);
    while expiry(&mut replacement) == original_expiry && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(10));
    }
    for stream in sockets {
        let _ = stream.shutdown(Shutdown::Both);
    }
    bridge.join().unwrap();
    let (outcome, poisoned) = renewal.join().unwrap();
    assert!(matches!(outcome, Err(Error::Postgres { .. })));
    assert_ne!(
        expiry(&mut replacement),
        original_expiry,
        "server never committed the renewal"
    );
    assert!(poisoned);
    let ttl = Duration::from_secs(60);
    assert!(
        replacement
            .acquire_lease(workflow, "replacement", ttl)
            .unwrap()
            .is_none()
    );
    wait_for_server_expiry(&mut replacement);
    let new = replacement
        .acquire_lease(workflow, "replacement", ttl)
        .unwrap()
        .unwrap();
    assert_eq!(new.epoch(), old.epoch() + 1);
    assert!(matches!(
        replacement.renew_lease(&old, ttl),
        Err(Error::LeaseLost)
    ));
    assert!(matches!(
        replacement.write_fenced_transaction(&old, |_| panic!("stale callback ran")),
        Err::<(), _>(Error::LeaseLost)
    ));

    let mut provider = Payments::open(&provider_path).unwrap();
    assert_eq!(
        provider.charge(workflow, new.epoch(), "bill", 25).unwrap(),
        Outcome::Fenced
    );
    assert!(provider.install(workflow, new.epoch()).unwrap());
    assert!(!stale_provider.install(workflow, old.epoch()).unwrap());
    assert_eq!(
        stale_provider
            .charge(workflow, old.epoch(), "late", 10)
            .unwrap(),
        Outcome::Fenced
    );
    assert_eq!(
        provider.charge(workflow, new.epoch(), "bill", 25).unwrap(),
        Outcome::Duplicate(1)
    );
    assert_eq!(provider.total().unwrap(), 25);
    assert_eq!(
        replacement
            .write_fenced_transaction(&new, |tx| {
                assert_eq!(tx.recover()?.intents[0].operation_id, "bill");
                tx.stage(
                    Transition {
                        commands: &[],
                        ..NEXT
                    },
                    Classification::Public,
                )
            })
            .unwrap(),
        Commit::Applied { revision: 2 }
    );
}
