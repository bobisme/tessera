#![cfg(feature = "durable-sqlite")]

#[path = "support/builds.rs"]
mod builds;

use std::{path::Path, process::Command};
use tessera::{
    journal::{self, Commit, Identity},
    workflow_events::{Disposition, Error, Input, Phase, Receipt, Save, Store, WaitSpec, Wake},
};

const IDENTITY: Identity<'static> = Identity {
    program: "fulfillment-fixture",
    state_codec: "fulfillment-fixture/1",
};
const ORDER: &str = "order";
const DAY: i64 = 86_400_000_000_000;

fn save(revision: i64, event: &str, now: i64) -> Save<'_> {
    Save {
        workflow_id: ORDER,
        expected_revision: revision,
        event_id: event,
        now_unix_ns: now,
        frame: b"public fulfillment checkpoint",
        commands: &[],
    }
}

fn wait(deadline: Option<i64>) -> Option<WaitSpec> {
    Some(WaitSpec {
        signal: Some("approve".into()),
        deadline_unix_ns: deadline,
    })
}

fn signal(wait_revision: i64) -> Input {
    Input::Signal {
        wait_revision,
        name: "approve".into(),
        payload: b"accepted".to_vec(),
    }
}

fn cancel() -> Input {
    Input::Cancel {
        reason: "customer request".into(),
    }
}

#[test]
fn downtime_and_clock_changes_resume_the_checkpoint_once() {
    let directory = tempfile::tempdir().unwrap();
    let db = directory.path().join("order.db");
    let mut store = Store::create(&db, IDENTITY).unwrap();
    let commands = [
        journal::Command {
            operation_id: "reserve",
            payload: b"inventory",
        },
        journal::Command {
            operation_id: "notify",
            payload: b"awaiting approval",
        },
    ];
    assert_eq!(
        store
            .checkpoint(
                Save {
                    commands: &commands,
                    ..save(0, "start", 3 * DAY)
                },
                Some(WaitSpec {
                    signal: None,
                    deadline_unix_ns: Some(5 * DAY)
                }),
            )
            .unwrap(),
        Commit::Applied { revision: 1 }
    );
    assert!(store.advance(ORDER, 4 * DAY).unwrap().is_none());
    assert!(store.advance(ORDER, 2 * DAY).unwrap().is_none());
    assert_eq!(
        store.state(ORDER).unwrap().unwrap().observed_unix_ns,
        3 * DAY
    );
    drop(store);

    // The first poll after several days down finds the persisted deadline due.
    let mut store = Store::open(&db, IDENTITY).unwrap();
    assert!(store.advance(ORDER, 5 * DAY - 1).unwrap().is_none());
    assert_eq!(
        store.advance(ORDER, 9 * DAY).unwrap(),
        Some(Commit::Applied { revision: 2 })
    );
    drop(store);

    let mut store = Store::open(&db, IDENTITY).unwrap();
    let recovered = store.recover().unwrap();
    let state = &recovered.workflows[0];
    assert_eq!(state.frame, save(0, "start", 0).frame);
    assert_eq!(
        state.phase,
        Phase::Ready {
            wait_revision: 1,
            wake: Wake::Deadline {
                deadline_unix_ns: 5 * DAY
            }
        }
    );
    assert_eq!(
        recovered
            .intents
            .iter()
            .map(|intent| intent.operation_id.as_str())
            .collect::<Vec<_>>(),
        ["reserve", "notify"]
    );
    assert!(store.advance(ORDER, DAY).unwrap().is_none());
    assert_eq!(
        store
            .deliver(ORDER, "cancel after timer", 9 * DAY, cancel())
            .unwrap()
            .disposition,
        Disposition::TooLate
    );
    assert_eq!(
        store.finish(save(3, "finish", DAY)).unwrap(),
        Commit::Applied { revision: 4 }
    );
    assert_eq!(
        store.finish(save(3, "finish", 15 * DAY)).unwrap(),
        Commit::AlreadyApplied { revision: 4 }
    );
    let state = store.state(ORDER).unwrap().unwrap();
    assert_eq!(state.phase, Phase::Finished);
    assert_eq!(state.observed_unix_ns, 9 * DAY);
}

#[test]
fn signal_dedup_and_old_wait_tokens_survive_restart() {
    let directory = tempfile::tempdir().unwrap();
    let db = directory.path().join("order.db");
    let mut store = Store::create(&db, IDENTITY).unwrap();
    store
        .checkpoint(save(0, "start", 0), wait(Some(100)))
        .unwrap();
    let accepted = store.deliver(ORDER, "delivery", 90, signal(1)).unwrap();
    assert_eq!(
        accepted,
        Receipt {
            commit: Commit::Applied { revision: 2 },
            disposition: Disposition::Signalled,
        }
    );
    drop(store);

    let mut store = Store::open(&db, IDENTITY).unwrap();
    let recovered = store.state(ORDER).unwrap().unwrap();
    assert_eq!(
        recovered.phase,
        Phase::Ready {
            wait_revision: 1,
            wake: Wake::Signal {
                name: "approve".into(),
                payload: b"accepted".to_vec()
            },
        }
    );
    assert!(store.advance(ORDER, 200).unwrap().is_none());
    store
        .checkpoint(save(2, "new wait", 89), wait(None))
        .unwrap();
    assert_eq!(
        store.deliver(ORDER, "delivery", 1000, signal(1)).unwrap(),
        Receipt {
            commit: Commit::AlreadyApplied { revision: 2 },
            disposition: Disposition::Signalled,
        }
    );
    assert!(matches!(
        store.deliver(ORDER, "delivery", 1000, signal(3)),
        Err(Error::Journal(journal::Error::EventConflict))
    ));
    assert_eq!(
        store
            .deliver(ORDER, "late", 89, signal(1))
            .unwrap()
            .disposition,
        Disposition::NoMatchingWait
    );
    assert_eq!(
        store
            .deliver(
                ORDER,
                "wrong name",
                89,
                Input::Signal {
                    wait_revision: 3,
                    name: "decline".into(),
                    payload: vec![],
                }
            )
            .unwrap()
            .disposition,
        Disposition::NoMatchingWait
    );
    assert_eq!(
        store
            .deliver(ORDER, "current", 89, signal(3))
            .unwrap()
            .disposition,
        Disposition::Signalled
    );
    assert_eq!(store.state(ORDER).unwrap().unwrap().observed_unix_ns, 90);
}

#[test]
fn backwards_clock_cannot_revive_a_deadline_older_than_the_checkpoint() {
    let directory = tempfile::tempdir().unwrap();
    let db = directory.path().join("order.db");
    let mut store = Store::create(&db, IDENTITY).unwrap();
    store.checkpoint(save(0, "start", 100), None).unwrap();
    store
        .checkpoint(save(1, "await", 80), wait(Some(100)))
        .unwrap();
    drop(store);

    let mut store = Store::open(&db, IDENTITY).unwrap();
    assert_eq!(
        store.deliver(ORDER, "approval", 90, signal(2)).unwrap(),
        Receipt {
            commit: Commit::Applied { revision: 3 },
            disposition: Disposition::DeadlineWon,
        }
    );
}

#[test]
fn deadlines_win_ties_and_cancellation_has_one_serialized_winner() {
    for (now, input, expected) in [
        (100, signal(1), Disposition::DeadlineWon),
        (101, signal(1), Disposition::DeadlineWon),
        (100, cancel(), Disposition::DeadlineWon),
        (99, signal(1), Disposition::Signalled),
        (99, cancel(), Disposition::Cancelled),
    ] {
        let directory = tempfile::tempdir().unwrap();
        let db = directory.path().join("order.db");
        let mut store = Store::create(&db, IDENTITY).unwrap();
        store
            .checkpoint(save(0, "start", 80), wait(Some(100)))
            .unwrap();
        let receipt = store.deliver(ORDER, "first", now, input.clone()).unwrap();
        assert_eq!(receipt.disposition, expected);
        assert_eq!(receipt.commit, Commit::Applied { revision: 2 });
        assert!(store.advance(ORDER, 100).unwrap().is_none());
        drop(store);

        let mut store = Store::open(&db, IDENTITY).unwrap();
        let retry = store.deliver(ORDER, "first", 0, input).unwrap();
        assert_eq!(retry.disposition, expected);
        assert_eq!(retry.commit, Commit::AlreadyApplied { revision: 2 });
        let later = store
            .deliver(ORDER, "late cancellation", 101, cancel())
            .unwrap();
        assert_eq!(later.disposition, Disposition::TooLate);
        assert_eq!(
            store
                .deliver(ORDER, "late signal", 101, signal(1))
                .unwrap()
                .disposition,
            Disposition::NoMatchingWait
        );
        let state = store.state(ORDER).unwrap().unwrap();
        let phase = match expected {
            Disposition::DeadlineWon => Phase::Ready {
                wait_revision: 1,
                wake: Wake::Deadline {
                    deadline_unix_ns: 100,
                },
            },
            Disposition::Signalled => Phase::Ready {
                wait_revision: 1,
                wake: Wake::Signal {
                    name: "approve".into(),
                    payload: b"accepted".to_vec(),
                },
            },
            Disposition::Cancelled => Phase::Cancelled {
                reason: "customer request".into(),
            },
            _ => unreachable!(),
        };
        assert_eq!(state.phase, phase);
        if matches!(state.phase, Phase::Cancelled { .. }) {
            assert!(matches!(
                store.finish(save(state.revision, "finish", 101)),
                Err(Error::WrongPhase)
            ));
        }
    }
}

#[test]
fn invalid_checkpoint_and_conflicting_intents_do_not_consume_input() {
    let directory = tempfile::tempdir().unwrap();
    let db = directory.path().join("order.db");
    let mut store = Store::create(&db, IDENTITY).unwrap();
    assert!(matches!(
        store.deliver(ORDER, "missing", 0, cancel()),
        Err(Error::MissingWorkflow)
    ));
    assert!(matches!(
        store.checkpoint(
            save(0, "start", 0),
            Some(WaitSpec {
                signal: None,
                deadline_unix_ns: None
            })
        ),
        Err(Error::Invalid(_))
    ));
    let commands = [
        journal::Command {
            operation_id: "reserve",
            payload: b"first",
        },
        journal::Command {
            operation_id: "reserve",
            payload: b"second",
        },
    ];
    assert!(matches!(
        store.checkpoint(
            Save {
                commands: &commands,
                ..save(0, "start", 0)
            },
            wait(None)
        ),
        Err(Error::Journal(journal::Error::OperationConflict))
    ));
    assert!(store.state(ORDER).unwrap().is_none());
    assert!(store.recover().unwrap().intents.is_empty());
    store.checkpoint(save(0, "start", 0), wait(None)).unwrap();
    assert!(matches!(
        store.checkpoint(save(0, "start", 0), wait(Some(100))),
        Err(Error::Journal(journal::Error::EventConflict))
    ));
    assert!(matches!(
        store.checkpoint(save(0, "other", 0), wait(None)),
        Err(Error::Journal(journal::Error::StaleRevision { actual: 1 }))
    ));
    assert!(matches!(
        store.finish(save(1, "finish", 0)),
        Err(Error::WrongPhase)
    ));
    assert!(matches!(
        store.deliver(ORDER, "invalid", 0, signal(0)),
        Err(Error::Invalid(_))
    ));
    assert_eq!(store.state(ORDER).unwrap().unwrap().revision, 1);
}

#[test]
fn refuses_incompatible_or_corrupt_checkpoint_at_startup() {
    let directory = tempfile::tempdir().unwrap();
    let db = directory.path().join("order.db");
    let mut store = Store::create(&db, IDENTITY).unwrap();
    store.checkpoint(save(0, "start", 0), wait(None)).unwrap();
    drop(store);
    assert!(matches!(
        Store::open(
            &db,
            Identity {
                state_codec: "fulfillment-fixture/2",
                ..IDENTITY
            }
        ),
        Err(Error::Journal(journal::Error::Incompatible(_)))
    ));
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute(
            "UPDATE workflow SET state = substr(state, 1, length(state)-1)",
            [],
        )
        .unwrap();
    assert!(matches!(Store::open(&db, IDENTITY), Err(Error::Corrupt(_))));
}

#[cfg(target_os = "linux")]
#[test]
fn delivery_child() {
    use std::io::{self, Read, Write};

    let Some(db) = std::env::var_os("TESSERA_TEST_WORKFLOW_EVENTS_DB") else {
        return;
    };
    let mut store = Store::open(db, IDENTITY).unwrap();
    assert_eq!(
        store
            .deliver(ORDER, "approval", 1, signal(1))
            .unwrap()
            .disposition,
        Disposition::Signalled
    );
    println!("acknowledged");
    io::stdout().flush().unwrap();
    let _ = io::stdin().read(&mut [0u8]).unwrap();
}

#[cfg(target_os = "linux")]
#[test]
fn acknowledged_input_survives_process_kill() {
    use std::{
        io::{BufRead, BufReader},
        process::Stdio,
    };

    let directory = tempfile::tempdir().unwrap();
    let db = directory.path().join("order.db");
    let mut store = Store::create(&db, IDENTITY).unwrap();
    store.checkpoint(save(0, "start", 0), wait(None)).unwrap();
    drop(store);

    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "delivery_child", "--nocapture"])
        .env("TESSERA_TEST_WORKFLOW_EVENTS_DB", &db)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let acknowledged = BufReader::new(child.stdout.take().unwrap())
        .lines()
        .any(|line| line.unwrap() == "acknowledged");
    child.kill().unwrap();
    assert!(!child.wait().unwrap().success());
    assert!(acknowledged);

    let mut store = Store::open(&db, IDENTITY).unwrap();
    assert_eq!(
        store.deliver(ORDER, "approval", DAY, signal(1)).unwrap(),
        Receipt {
            commit: Commit::AlreadyApplied { revision: 2 },
            disposition: Disposition::Signalled,
        }
    );
    assert!(matches!(
        store.state(ORDER).unwrap().unwrap().phase,
        Phase::Ready { wake: Wake::Signal { payload, .. }, .. } if payload == b"accepted"
    ));
}

#[test]
fn tessera_wait_descriptors_and_invalid_argument() {
    let cli = env!("CARGO_BIN_EXE_tessera");
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/durable");
    let fixture = fixtures.join("workflow-waits.tes");
    let directory = tempfile::tempdir().unwrap();
    let input = directory.path().join("deadline.txt");
    std::fs::write(&input, "100\n").unwrap();
    let output = Command::new(cli)
        .arg("run")
        .arg(&fixture)
        .arg(&input)
        .output()
        .unwrap();
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(stdout.contains("signal: Some(\"approve\")"), "{stdout}");
    assert!(stdout.contains("deadlineUnixNs: Some(100)"), "{stdout}");
    assert!(stdout.contains("tied: true"), "{stdout}");
    assert!(stdout.contains("early: false"), "{stdout}");

    for backend in builds::backends() {
        let binary = directory.path().join(backend);
        let built = Command::new(cli)
            .args(["build", "--backend", backend, "--target", "cpu"])
            .arg(&fixture)
            .arg("-o")
            .arg(&binary)
            .output()
            .unwrap();
        assert!(
            built.status.success(),
            "{}",
            String::from_utf8_lossy(&built.stderr)
        );
        let native = Command::new(binary)
            .stdin(std::fs::File::open(&input).unwrap())
            .output()
            .unwrap();
        assert!(native.status.success());
        assert_eq!(native.stdout, stdout.as_bytes());
    }

    let output = Command::new(cli)
        .arg("run")
        .arg(fixtures.join("workflow-waits-invalid.tes"))
        .arg(&input)
        .output()
        .unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(
        stderr.contains("Int") && stderr.contains("String"),
        "{stderr}"
    );
}
