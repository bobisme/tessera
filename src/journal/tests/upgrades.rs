use super::*;

const TARGET: Identity<'_> = Identity {
    program: "fulfillment-fixture-v2",
    state_codec: "order-state-v2",
};
const CHECKPOINT: Checkpoint<'_> = Checkpoint {
    workflow_id: INITIAL.workflow_id,
    expected_revision: 2,
    settled_operations: &["reserve"],
};

fn check_settled(view: &RecoveryView<'_>) -> Result<(), Error> {
    let completion = view
        .consumed_event(INITIAL.workflow_id, NEXT.event_id)?
        .ok_or_else(|| Error::Validation("missing reservation completion".into()))?;
    if completion.revision != 2 || completion.event != NEXT.event {
        return Err(Error::Validation("invalid reservation completion".into()));
    }
    let recovered = view.recover()?;
    let retired = view.retired_intents()?;
    if !recovered.intents.iter().any(|intent| {
        intent.operation_id == "reserve" && intent.payload == INITIAL.commands[0].payload
    }) && !retired.iter().any(|intent| {
        intent.operation_id == "reserve" && intent.matches_payload(INITIAL.commands[0].payload)
    }) {
        return Err(Error::Validation(
            "missing reservation intent evidence".into(),
        ));
    }
    Ok(())
}

#[test]
fn pinned_identity_changes_only_with_validated_migration() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("orders.db");
    let mut journal = Journal::create(&path, IDENTITY).unwrap();
    journal.commit(INITIAL).unwrap();
    journal.commit(NEXT).unwrap();
    journal
        .commit(Transition {
            workflow_id: "order-2",
            ..INITIAL
        })
        .unwrap();
    journal.compact(&[CHECKPOINT], check_settled).unwrap();
    let before = journal.recover().unwrap();
    drop(journal);
    assert!(matches!(
        Journal::open(&path, TARGET),
        Err(Error::Incompatible(_))
    ));

    let journal = Journal::open(&path, IDENTITY).unwrap();
    let result = journal.migrate(
        TARGET,
        check_settled,
        |head| Ok(head.state.clone()),
        |_| Err(Error::Validation("unsafe target codec".into())),
    );
    assert!(matches!(result, Err(Error::Validation(_))));
    let mut journal = Journal::open(&path, IDENTITY).unwrap();
    assert_eq!(journal.recover().unwrap(), before);
    let result = journal.migrate(
        TARGET,
        check_settled,
        |head| {
            if head.workflow_id == "order-2" {
                return Err(Error::Validation("incompatible second head".into()));
            }
            Ok(b"partially migrated".to_vec())
        },
        |_| panic!("target validator ran after failed transform"),
    );
    assert!(matches!(result, Err(Error::Validation(_))));
    let mut journal = Journal::open(&path, IDENTITY).unwrap();
    assert_eq!(journal.recover().unwrap(), before);
    journal
        .migrate(
            TARGET,
            check_settled,
            |head| Ok([b"v2:", head.state.as_slice()].concat()),
            |view| {
                check_settled(view)?;
                assert!(
                    view.recover()?
                        .workflows
                        .iter()
                        .all(|head| head.state.starts_with(b"v2:"))
                );
                Ok(())
            },
        )
        .unwrap();

    assert!(matches!(
        Journal::open(&path, IDENTITY),
        Err(Error::Incompatible(_))
    ));
    let mut journal = Journal::open(&path, TARGET).unwrap();
    let after = journal.recover().unwrap();
    assert_eq!(after.intents, before.intents);
    assert_eq!(after.workflows[0].revision, 2);
    assert_eq!(after.workflows[0].state, b"v2:shipping");
    assert_eq!(after.workflows[1].state, b"v2:authorized");
    assert_eq!(
        journal.commit(INITIAL).unwrap(),
        Commit::AlreadyApplied { revision: 1 }
    );
    journal.inspect(check_settled).unwrap();
}

#[test]
fn compaction_preserves_pending_commands_and_exact_deduplication() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("orders.db");
    let mut journal = Journal::create(&path, IDENTITY).unwrap();
    journal.commit(INITIAL).unwrap();
    assert!(matches!(
        journal.compact(
            &[Checkpoint {
                expected_revision: 1,
                ..CHECKPOINT
            }],
            |_| Ok(())
        ),
        Err(Error::InvalidInput(_))
    ));
    journal.commit(NEXT).unwrap();
    assert!(matches!(
        journal.compact(
            &[Checkpoint {
                expected_revision: 1,
                ..CHECKPOINT
            }],
            check_settled
        ),
        Err(Error::StaleRevision { actual: 2 })
    ));
    let before = journal.recover().unwrap();
    assert!(matches!(
        journal.compact(&[CHECKPOINT], |view| {
            if !view.retired_intents()?.is_empty() {
                return Err(Error::Validation("checkpoint cannot recover".into()));
            }
            check_settled(view)
        }),
        Err(Error::Validation(_))
    ));
    assert_eq!(journal.recover().unwrap(), before);
    assert_eq!(
        upgrade::format(&journal.connection).unwrap(),
        FORMAT_VERSION
    );
    journal.compact(&[CHECKPOINT], check_settled).unwrap();
    journal.compact(&[CHECKPOINT], check_settled).unwrap();
    drop(journal);

    let mut journal = Journal::open(&path, IDENTITY).unwrap();
    assert_eq!(journal.recover().unwrap().intents, before.intents[1..]);
    journal.inspect(check_settled).unwrap();
    assert_eq!(
        journal
            .consumed_revision(INITIAL.workflow_id, INITIAL.event_id, INITIAL.event)
            .unwrap(),
        Some(1)
    );
    assert!(matches!(
        journal.consumed_revision(INITIAL.workflow_id, INITIAL.event_id, b"changed"),
        Err(Error::EventConflict)
    ));
    assert!(matches!(
        journal.commit(Transition {
            expected_revision: 2,
            event_id: "third",
            commands: &INITIAL.commands[..1],
            ..NEXT
        }),
        Err(Error::OperationConflict)
    ));
    drop(journal);

    Connection::open(&path)
        .unwrap()
        .execute(
            "UPDATE command SET payload = X'00' WHERE operation_id = 'reserve'",
            [],
        )
        .unwrap();
    assert!(matches!(
        Journal::open(path, IDENTITY),
        Err(Error::Corrupt("invalid checkpoint retirement"))
    ));
}

#[test]
fn upgrade_child() {
    let Some(path) = std::env::var_os("TESSERA_UPGRADE_PATH") else {
        return;
    };
    let mut journal = Journal::open(path, IDENTITY).unwrap();
    journal
        .connection
        .pragma_update(None, "cache_size", 4)
        .unwrap();
    let committed = std::env::var_os("TESSERA_UPGRADE_COMMITTED").unwrap() == "yes";
    if std::env::var_os("TESSERA_UPGRADE_MODE").unwrap() == "migrate" {
        journal
            .migrate(
                TARGET,
                |_| Ok(()),
                |_| Ok(vec![b'V'; 1024 * 1024]),
                |_| {
                    if !committed {
                        ready_and_block();
                    }
                    Ok(())
                },
            )
            .unwrap();
    } else {
        journal
            .compact(&[CHECKPOINT], |view| {
                if !committed && !view.retired_intents()?.is_empty() {
                    ready_and_block();
                }
                Ok(())
            })
            .unwrap();
    }
    if committed {
        ready_and_block();
    }
}

#[test]
fn process_kill_recovers_migration_and_checkpoint_boundaries() {
    for mode in ["migrate", "compact"] {
        for committed in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("orders.db");
            let rollback = dir.path().join("orders.db-journal");
            let mut journal = Journal::create(&path, IDENTITY).unwrap();
            journal
                .commit(Transition {
                    commands: &[Command {
                        operation_id: "reserve",
                        payload: &vec![b'X'; 1024 * 1024],
                    }],
                    ..INITIAL
                })
                .unwrap();
            journal.commit(NEXT).unwrap();
            let before = journal.recover().unwrap();
            drop(journal);

            let mut child = Process::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    concat!(module_path!(), "::upgrade_child").trim_start_matches("tessera::"),
                    "--nocapture",
                ])
                .env("TESSERA_UPGRADE_PATH", &path)
                .env("TESSERA_UPGRADE_MODE", mode)
                .env(
                    "TESSERA_UPGRADE_COMMITTED",
                    if committed { "yes" } else { "no" },
                )
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            let ready = BufReader::new(child.stdout.take().unwrap())
                .lines()
                .any(|line| line.unwrap() == "journal-child-ready");
            let rollback_written = std::fs::metadata(&rollback).is_ok_and(|meta| meta.len() > 512);
            child.kill().unwrap();
            assert!(!child.wait().unwrap().success());
            assert!(ready, "{mode} did not reach the interruption boundary");
            if !committed {
                assert!(rollback_written, "{mode} did not write rollback pages");
            }
            if mode == "migrate" && committed {
                assert!(matches!(
                    Journal::open(&path, IDENTITY),
                    Err(Error::Incompatible(_))
                ));
                let after = Journal::open(&path, TARGET).unwrap().recover().unwrap();
                assert_eq!(after.workflows[0].state, vec![b'V'; 1024 * 1024]);
                assert_eq!(after.intents, before.intents);
            } else {
                let mut journal = Journal::open(&path, IDENTITY).unwrap();
                let after = journal.recover().unwrap();
                if committed {
                    assert_eq!(after.workflows, before.workflows);
                    assert_eq!(after.intents, before.intents[1..]);
                    assert_eq!(
                        journal
                            .inspect(|view| Ok(view.retired_intents()?.len()))
                            .unwrap(),
                        1
                    );
                    let free_pages: i64 = journal
                        .connection
                        .pragma_query_value(None, "freelist_count", |row| row.get(0))
                        .unwrap();
                    assert!(free_pages > 0, "retired payload pages can be reused");
                } else {
                    assert_eq!(after, before);
                    assert_eq!(
                        upgrade::format(&journal.connection).unwrap(),
                        FORMAT_VERSION
                    );
                    assert!(matches!(
                        Journal::open(&path, TARGET),
                        Err(Error::Sqlite(_))
                    ));
                }
            }
        }
    }
}
