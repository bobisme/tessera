#![cfg(feature = "durable-sqlite")]

use serde_json::json;
use tessera::{
    activity_audit::{ActivityTrace, SiteKey, query},
    workflow_activities::{
        Activities, Outcome, RecoveryPolicy, Request, Resolution, RetryPolicy, Status,
    },
    workflow_audit::{Access, EventKind, EventRef, Grants, Phase, Refusal, Selector, SourceSite},
};

const PROGRAM: &str = "fulfillment/1";
const WORKFLOW: &str = "order-42";
const SOURCE: &str = "fulfill(order) ← billing.charge(order.total)?\n";
const CALL: &str = "billing.charge(order.total)";

fn site(key: SiteKey<'_>) -> Option<SourceSite> {
    assert_eq!(key.program, PROGRAM);
    assert_eq!(key.step, "charge");
    assert!(!key.compensation);
    let start = SOURCE.find(CALL).unwrap();
    SourceSite::new("fulfill.tes", SOURCE, start..start + CALL.len())
}

fn request() -> Request {
    Request {
        activity: "billing".into(),
        payload: json!({"fixture_order": "request-body"}),
        recovery: RecoveryPolicy::ReconcileOnly,
        retry: RetryPolicy {
            max_attempts: 2,
            initial_delay_ms: 10,
            max_delay_ms: 20,
        },
    }
}

fn attempt_refs(events: &[EventRef]) -> Vec<(i64, &str, Phase)> {
    events
        .iter()
        .filter_map(|event| match &event.kind {
            EventKind::Intent { .. } => None,
            EventKind::Attempt { attempt_id, phase } => {
                Some((event.revision, attempt_id.as_str(), *phase))
            }
        })
        .collect()
}

#[test]
fn real_activity_journal_correlates_attempts_after_reopen_and_trace_loss() {
    let temp = tempfile::tempdir().unwrap();
    let access = Access::new(
        WORKFLOW,
        Grants {
            journal: true,
            trace: true,
            replay: false,
        },
    );
    let mut baseline = None;
    for capacity in [16, 1] {
        let path = temp.path().join(format!("activities-{capacity}.sqlite"));
        let mut activities = Activities::create(&path, PROGRAM).unwrap();
        let operation = activities.start(WORKFLOW, "charge", request()).unwrap();
        let id = &operation.id;
        let selector = |attempt_id| Selector {
            workflow_id: WORKFLOW,
            operation_id: id,
            attempt_id,
        };
        let mut trace = ActivityTrace::new(WORKFLOW, id, capacity);
        trace.observe(&mut activities, &access).unwrap();
        let first = activities.begin(id, 100).unwrap().unwrap();
        trace.observe(&mut activities, &access).unwrap();
        let unknown = Outcome::Unknown("first-reply-lost".into());
        let pending = activities.record(&first, 101, unknown.clone()).unwrap();
        trace.observe(&mut activities, &access).unwrap();
        assert_eq!(activities.record(&first, 102, unknown).unwrap(), pending);
        trace.observe(&mut activities, &access).unwrap();

        drop(activities);
        let mut activities = Activities::open(&path, PROGRAM).unwrap();
        assert_eq!(
            activities.recover().unwrap(),
            std::slice::from_ref(&pending)
        );
        let pending_view = query(
            &mut activities,
            &access,
            selector(Some("1")),
            site,
            Some(&trace),
        )
        .unwrap();
        assert_eq!(
            attempt_refs(&pending_view.journal),
            [(2, "1", Phase::Started), (3, "1", Phase::Observed)]
        );
        let without_trace =
            query(&mut activities, &access, selector(Some("1")), site, None).unwrap();
        assert_eq!(without_trace.journal, pending_view.journal);
        assert_eq!(without_trace.trace.unwrap_err(), Refusal::Missing);

        let resolved = activities
            .reconcile(
                id,
                pending.revision,
                103,
                Resolution::NotApplied("provider-absence-evidence".into()),
            )
            .unwrap();
        trace.observe(&mut activities, &access).unwrap();
        let Status::Waiting { retry_at_ms } = resolved.status else {
            panic!("expected an eligible retry");
        };
        let second = activities.begin(id, retry_at_ms).unwrap().unwrap();
        trace.observe(&mut activities, &access).unwrap();
        assert_eq!(second.operation_id, first.operation_id);
        assert_eq!((first.number, second.number), (1, 2));
        let finished = activities
            .record(
                &second,
                retry_at_ms + 1,
                Outcome::Succeeded(json!("provider-receipt")),
            )
            .unwrap();
        trace.observe(&mut activities, &access).unwrap();
        assert_eq!(
            activities.recover().unwrap(),
            std::slice::from_ref(&finished)
        );
        let all = query(&mut activities, &access, selector(None), site, Some(&trace)).unwrap();
        assert_eq!(all.source.resolve(SOURCE), Some(CALL));
        assert_eq!(all.journal[0].kind, EventKind::Intent { ordinal: 0 });
        assert_eq!(
            attempt_refs(&all.journal),
            [
                (2, "1", Phase::Started),
                (3, "1", Phase::Observed),
                (4, "1", Phase::Reconciled),
                (5, "2", Phase::Started),
                (6, "2", Phase::Observed),
            ]
        );
        let second_only = query(
            &mut activities,
            &access,
            selector(Some("2")),
            site,
            Some(&trace),
        )
        .unwrap();
        assert_eq!(second_only.journal[0], all.journal[0]);
        assert_eq!(
            attempt_refs(&second_only.journal),
            [(5, "2", Phase::Started), (6, "2", Phase::Observed)]
        );
        let serialized = serde_json::to_string(&all).unwrap();
        for body in [
            "request-body",
            "first-reply-lost",
            "provider-absence-evidence",
            "provider-receipt",
        ] {
            assert!(!serialized.contains(body));
        }
        let diagnostics = all.trace.unwrap();
        if capacity == 1 {
            assert_eq!(diagnostics.events, all.journal[..1]);
            assert_eq!(diagnostics.dropped, 5);
        } else {
            assert_eq!(diagnostics.events, all.journal);
            assert_eq!(diagnostics.dropped, 0);
        }
        trace.discard();
        let discarded = query(&mut activities, &access, selector(None), site, Some(&trace))
            .unwrap()
            .trace
            .unwrap();
        assert!(discarded.events.is_empty());
        assert_eq!(discarded.dropped, 6);
        let recovery = (finished, all.journal);
        if let Some(baseline) = &baseline {
            assert_eq!(baseline, &recovery);
        } else {
            baseline = Some(recovery);
        }
    }
}

#[test]
fn operator_resolution_is_linked_without_releasing_evidence() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("activities.sqlite");
    let mut activities = Activities::create(&path, PROGRAM).unwrap();
    let operation = activities.start(WORKFLOW, "charge", request()).unwrap();
    let id = &operation.id;
    activities.begin(id, 100).unwrap().unwrap();
    drop(activities);

    let mut activities = Activities::open(&path, PROGRAM).unwrap();
    activities
        .resolve(
            id,
            2,
            "operator-action",
            101,
            Resolution::Applied(json!("manual-receipt")),
            "operator-private-judgment",
        )
        .unwrap();
    let view = query(
        &mut activities,
        &Access::new(
            WORKFLOW,
            Grants {
                journal: true,
                ..Grants::default()
            },
        ),
        Selector {
            workflow_id: WORKFLOW,
            operation_id: id,
            attempt_id: Some("1"),
        },
        site,
        None,
    )
    .unwrap();
    assert_eq!(
        attempt_refs(&view.journal),
        [(2, "1", Phase::Started), (3, "1", Phase::Reconciled)]
    );
    let json = serde_json::to_string(&view).unwrap();
    assert!(!json.contains("operator-action"));
    assert!(!json.contains("operator-private-judgment"));
    assert!(!json.contains("manual-receipt"));
}

#[test]
fn activity_audit_denies_before_resolution_and_scopes_the_real_workflow() {
    let temp = tempfile::tempdir().unwrap();
    let mut activities =
        Activities::create(temp.path().join("activities.sqlite"), PROGRAM).unwrap();
    let operation = activities.start(WORKFLOW, "charge", request()).unwrap();
    let selector = |workflow_id, operation_id, attempt_id| Selector {
        workflow_id,
        operation_id,
        attempt_id,
    };
    let journal_only = Grants {
        journal: true,
        ..Grants::default()
    };
    let denied = Access::new(WORKFLOW, Grants::default());
    let wrong_workflow = Access::new("other-order", journal_only);
    for access in [&denied, &wrong_workflow] {
        for id in [&operation.id, "missing"] {
            assert_eq!(
                query(
                    &mut activities,
                    access,
                    selector(WORKFLOW, id, None),
                    |_| panic!("unauthorized query must not resolve source"),
                    None,
                )
                .unwrap_err(),
                Refusal::Denied
            );
        }
    }
    assert_eq!(
        query(
            &mut activities,
            &wrong_workflow,
            selector("other-order", &operation.id, None),
            |_| panic!("another workflow's operation must not resolve source"),
            None,
        )
        .unwrap_err(),
        Refusal::Missing
    );

    let journal_only = Access::new(WORKFLOW, journal_only);
    let mut trace = ActivityTrace::new(WORKFLOW, &operation.id, 4);
    assert_eq!(
        trace.observe(&mut activities, &journal_only),
        Err(Refusal::Denied)
    );
    let view = query(
        &mut activities,
        &journal_only,
        selector(WORKFLOW, &operation.id, None),
        site,
        Some(&trace),
    )
    .unwrap();
    assert_eq!(view.trace.unwrap_err(), Refusal::Denied);
    assert_eq!(
        query(
            &mut activities,
            &journal_only,
            selector(WORKFLOW, &operation.id, None),
            |_| None,
            None,
        )
        .unwrap_err(),
        Refusal::Unlinked
    );
    assert_eq!(
        query(
            &mut activities,
            &journal_only,
            selector(WORKFLOW, &operation.id, Some("404")),
            |_| panic!("an absent attempt must not resolve source"),
            None,
        )
        .unwrap_err(),
        Refusal::Missing
    );
}
