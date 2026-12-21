#![cfg(feature = "durable-sqlite")]

use serde_json::{Value, json};
use tessera::{
    journal::{Command, Commit, Identity, Journal, Transition},
    workflow_audit::{
        Access, AttemptEvent, EventKind, Grants, MAX_REPLAY_BYTES, Operation, Phase, Refusal,
        Replay, ReplayRecorder, Selector, SourceSite, Trace, query,
    },
};

const IDENTITY: Identity<'_> = Identity {
    program: "fulfillment-fixture/1",
    state_codec: "fixture-state/1",
};
const SOURCE: &str = "fulfill(order) ← billing.charge(order.total)?\n";
const CALL: &str = "billing.charge(order.total)";
const WORKFLOW: &str = "order-42";
const OPERATION: &str = "charge";
const ACCESS: Grants = Grants {
    journal: true,
    replay: true,
    trace: true,
};

fn selector(attempt_id: Option<&str>) -> Selector<'_> {
    Selector {
        workflow_id: WORKFLOW,
        operation_id: OPERATION,
        attempt_id,
    }
}

fn submit(
    journal: &mut Journal,
    workflow_id: &str,
    transcript: &mut ReplayRecorder,
    trace: &mut Trace,
) {
    let start = SOURCE.find(CALL).unwrap();
    let payload = Operation {
        source: SourceSite::new("fulfill.tes", SOURCE, start..start + CALL.len()).unwrap(),
        request: b"private-request-data".to_vec(),
    }
    .encode()
    .unwrap();
    let commands = [
        Command {
            operation_id: OPERATION,
            payload: &payload,
        },
        Command {
            operation_id: "legacy",
            payload: b"unenveloped intent",
        },
    ];
    let transition = || Transition {
        workflow_id,
        expected_revision: 0,
        event_id: "submit",
        event: b"private-input-data",
        state: b"waiting",
        commands: &commands,
    };
    let applied = journal.commit(transition()).unwrap();
    assert_eq!(applied, Commit::Applied { revision: 1 });
    transcript.record(&transition(), applied);
    trace.record(&transition(), applied);
    let duplicate = journal.commit(transition()).unwrap();
    assert_eq!(duplicate, Commit::AlreadyApplied { revision: 1 });
    transcript.record(&transition(), duplicate);
    trace.record(&transition(), duplicate);
}

#[test]
fn source_linked_replay_survives_diagnostic_loss_across_recovery() {
    let temp = tempfile::tempdir().unwrap();
    let mut recovered = Vec::new();
    // Identical runs, except the second run has a permanently full trace.
    for capacity in [16, 1] {
        let path = temp.path().join(format!("live-{capacity}.sqlite"));
        let mut journal = Journal::create(&path, IDENTITY).unwrap();
        let mut transcript = ReplayRecorder::new(WORKFLOW, IDENTITY).unwrap();
        let mut trace = Trace::new(WORKFLOW, capacity);
        submit(&mut journal, WORKFLOW, &mut transcript, &mut trace);
        submit(&mut journal, "other-order", &mut transcript, &mut trace);

        let attempts = [
            ("try-1", Phase::Started, "charging"),
            ("try-1", Phase::Observed, "unknown"),
            ("try-1", Phase::Reconciled, "absent"),
            ("try-2", Phase::Started, "charging"),
            ("try-2", Phase::Observed, "charged"),
        ];
        for (index, (attempt_id, phase, state)) in attempts.into_iter().enumerate() {
            let attempt = AttemptEvent {
                operation_id: OPERATION.into(),
                attempt_id: attempt_id.into(),
                phase,
                data: state.as_bytes().to_vec(),
            };
            let id = attempt.event_id();
            let event = attempt.encode().unwrap();
            let transition = || Transition {
                workflow_id: WORKFLOW,
                expected_revision: index as i64 + 1,
                event_id: &id,
                event: &event,
                state: state.as_bytes(),
                commands: &[],
            };
            let commit = journal.commit(transition()).unwrap();
            transcript.record(&transition(), commit);
            trace.record(&transition(), commit);

            if state == "unknown" {
                drop(journal);
                journal = Journal::open(&path, IDENTITY).unwrap();
                let recovery = journal.recover().unwrap();
                let head = recovery
                    .workflows
                    .iter()
                    .find(|row| row.workflow_id == WORKFLOW)
                    .unwrap();
                assert_eq!(head.state, b"unknown");
                assert_eq!(head.revision, 3);
            }
        }

        let bytes = transcript.finish(&mut journal).unwrap().encode().unwrap();
        let replay = Replay::decode(&bytes).unwrap();
        let access = Access::new(WORKFLOW, ACCESS);
        let full = query(
            &mut journal,
            &access,
            selector(None),
            Some(&replay),
            Some(&trace),
        )
        .unwrap();
        assert_eq!(full.source.file(), "fulfill.tes");
        assert_eq!(full.source.resolve(SOURCE), Some(CALL));
        assert_eq!(full.source.resolve(&format!("{SOURCE} # edit")), None);
        assert_eq!(full.journal.len(), 6);
        assert_eq!(full.replay.as_ref().unwrap(), &full.journal);
        let metadata = serde_json::to_string(&full).unwrap();
        assert!(!metadata.contains("private-"));
        assert!(!metadata.contains("charged"));
        let only_second = query(
            &mut journal,
            &access,
            selector(Some("try-2")),
            Some(&replay),
            Some(&trace),
        )
        .unwrap();
        assert_eq!(only_second.journal.len(), 3);
        assert_eq!(only_second.replay.as_ref().unwrap(), &only_second.journal);
        assert_eq!(
            only_second.journal[1].kind,
            EventKind::Attempt {
                attempt_id: "try-2".into(),
                phase: Phase::Started
            }
        );
        assert_eq!(only_second.journal[2].revision, 6);
        assert_eq!(
            query(&mut journal, &access, selector(Some("missing")), None, None).unwrap_err(),
            Refusal::Missing
        );
        let diagnostics = full.trace.unwrap();
        if capacity == 1 {
            assert_eq!(diagnostics.dropped, 5);
            assert_eq!(diagnostics.events, full.journal[..1]);
        } else {
            assert_eq!(diagnostics.dropped, 0);
            assert_eq!(diagnostics.events, full.journal);
        }

        let mut isolated = replay
            .reproduce(
                &access,
                IDENTITY,
                temp.path().join(format!("isolated-{capacity}.sqlite")),
            )
            .unwrap();
        let mut durable = journal.recover().unwrap();
        durable.workflows.retain(|row| row.workflow_id == WORKFLOW);
        durable.intents.retain(|row| row.workflow_id == WORKFLOW);
        assert_eq!(isolated.recover().unwrap(), durable);
        assert_eq!(
            isolated
                .consumed_revision(WORKFLOW, "submit", b"private-input-data")
                .unwrap(),
            Some(1)
        );
        recovered.push((durable, bytes));
    }
    assert_eq!(recovered[0], recovered[1]);
}

#[test]
fn authorization_precedes_existence_and_channels_are_independent() {
    let temp = tempfile::tempdir().unwrap();
    let mut journal = Journal::create(temp.path().join("live.sqlite"), IDENTITY).unwrap();
    let mut recorder = ReplayRecorder::new(WORKFLOW, IDENTITY).unwrap();
    let mut trace = Trace::new(WORKFLOW, 8);
    submit(&mut journal, WORKFLOW, &mut recorder, &mut trace);
    let replay = recorder.finish(&mut journal).unwrap();
    for scope in ["other-order", WORKFLOW] {
        let access = Access::new(
            scope,
            Grants {
                journal: scope != WORKFLOW,
                ..ACCESS
            },
        );
        assert_eq!(
            query(
                &mut journal,
                &access,
                selector(None),
                Some(&replay),
                Some(&trace)
            )
            .unwrap_err(),
            Refusal::Denied
        );
        assert_eq!(
            query(&mut journal, &access, selector(Some("missing")), None, None).unwrap_err(),
            Refusal::Denied
        );
    }
    let restricted = Access::new(
        WORKFLOW,
        Grants {
            journal: true,
            ..Grants::default()
        },
    );
    let view = query(
        &mut journal,
        &restricted,
        selector(None),
        Some(&replay),
        Some(&trace),
    )
    .unwrap();
    assert_eq!(view.journal.len(), 1);
    assert_eq!(view.replay, Err(Refusal::Denied));
    assert_eq!(view.trace.unwrap_err(), Refusal::Denied);
    assert_eq!(
        query(
            &mut journal,
            &restricted,
            Selector {
                operation_id: "legacy",
                ..selector(None)
            },
            None,
            None,
        )
        .unwrap_err(),
        Refusal::Unlinked
    );
    let destination = temp.path().join("denied.sqlite");
    assert!(matches!(
        replay.reproduce(&restricted, IDENTITY, &destination),
        Err(Refusal::Denied)
    ));
    assert!(!destination.exists());
}

#[test]
fn incomplete_or_damaged_replay_is_refused_without_creating_storage() {
    let temp = tempfile::tempdir().unwrap();
    let mut journal = Journal::create(temp.path().join("live.sqlite"), IDENTITY).unwrap();
    let mut complete = ReplayRecorder::new(WORKFLOW, IDENTITY).unwrap();
    let missed = ReplayRecorder::new(WORKFLOW, IDENTITY).unwrap();
    let mut trace = Trace::new(WORKFLOW, 0);
    submit(&mut journal, WORKFLOW, &mut complete, &mut trace);
    let access = Access::new(WORKFLOW, ACCESS);
    let incomplete = missed.finish(&mut journal).unwrap();
    let destination = temp.path().join("refused.sqlite");
    assert!(matches!(
        incomplete.reproduce(&access, IDENTITY, &destination),
        Err(Refusal::Incomplete)
    ));
    assert_eq!(
        query(
            &mut journal,
            &access,
            selector(None),
            Some(&incomplete),
            Some(&trace)
        )
        .unwrap()
        .replay,
        Err(Refusal::Incomplete)
    );
    assert!(!destination.exists());

    let complete = complete.finish(&mut journal).unwrap();
    let bytes = complete.encode().unwrap();
    let mut deleted: Value = serde_json::from_slice(&bytes).unwrap();
    deleted["records"] = json!([]);
    let deleted = Replay::decode(&serde_json::to_vec(&deleted).unwrap()).unwrap();
    assert!(matches!(
        deleted.reproduce(&access, IDENTITY, &destination),
        Err(Refusal::Invalid)
    ));
    assert!(!destination.exists());
    assert!(matches!(
        Replay::decode(&bytes[..bytes.len() - 1]),
        Err(Refusal::Incomplete)
    ));
    assert!(matches!(
        complete.reproduce(
            &access,
            Identity {
                program: "different",
                ..IDENTITY
            },
            &destination
        ),
        Err(Refusal::Incompatible)
    ));
    assert!(!destination.exists());

    journal
        .commit(Transition {
            workflow_id: WORKFLOW,
            expected_revision: 1,
            event_id: "follow-up",
            event: b"follow-up",
            state: b"new-head",
            commands: &[],
        })
        .unwrap();
    assert_eq!(
        query(&mut journal, &access, selector(None), Some(&complete), None)
            .unwrap()
            .replay,
        Err(Refusal::Incomplete)
    );

    let mut saturated = ReplayRecorder::new("oversized", IDENTITY).unwrap();
    let state = vec![1; MAX_REPLAY_BYTES];
    let change = || Transition {
        workflow_id: "oversized",
        expected_revision: 0,
        event_id: "huge",
        event: b"huge",
        state: &state,
        commands: &[],
    };
    let applied = journal.commit(change()).unwrap();
    saturated.record(&change(), applied);
    let saturated = saturated.finish(&mut journal).unwrap();
    assert!(saturated.encode().unwrap().len() < MAX_REPLAY_BYTES);
    let access = Access::new("oversized", ACCESS);
    assert!(matches!(
        saturated.reproduce(&access, IDENTITY, &destination),
        Err(Refusal::Incomplete)
    ));
    assert!(!destination.exists());
    assert_eq!(journal.state("oversized").unwrap().unwrap().state, state);
}
