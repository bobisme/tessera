#![cfg(feature = "durable-sqlite")]

use rusqlite::{Connection, OptionalExtension, params};
use serde_json::json;
use std::{
    io::Write,
    path::Path,
    process::{Command as Process, Stdio},
};
use tessera::journal;

// Use the same inclusion shape as a standalone host, without linking the
// implementation from tessera::workflow_activities.
mod workflow_activities {
    include!("../src/workflow_activities.rs");
}
use workflow_activities::*;

const PROGRAM: &str = "fulfillment-fixture/v1";

fn request(activity: &str, recovery: RecoveryPolicy) -> Request {
    Request {
        activity: activity.to_owned(),
        payload: json!({"amount": 25}),
        recovery,
        retry: RetryPolicy {
            max_attempts: 5,
            initial_delay_ms: 10,
            max_delay_ms: 25,
        },
    }
}

struct Provider(Connection);

impl Provider {
    fn create(path: &Path) -> Self {
        let provider = Self(Connection::open(path).unwrap());
        provider
            .0
            .execute_batch(
                "CREATE TABLE charge (
                receipt INTEGER PRIMARY KEY,
                operation_id TEXT NOT NULL,
                idempotency_key TEXT UNIQUE
            )",
            )
            .unwrap();
        provider
    }

    fn open(path: &Path) -> Self {
        Self(Connection::open(path).unwrap())
    }

    fn charge(&self, operation_id: &str, key: Option<&str>) -> i64 {
        self.0
            .execute(
                "INSERT INTO charge (operation_id, idempotency_key) VALUES (?, ?)
                 ON CONFLICT (idempotency_key) DO NOTHING",
                params![operation_id, key],
            )
            .unwrap();
        key.map_or_else(
            || self.0.last_insert_rowid(),
            |key| {
                self.0
                    .query_row(
                        "SELECT receipt FROM charge WHERE idempotency_key = ?",
                        [key],
                        |row| row.get(0),
                    )
                    .unwrap()
            },
        )
    }

    fn lookup(&self, key: &str) -> Option<i64> {
        self.0
            .query_row(
                "SELECT receipt FROM charge WHERE operation_id = ?",
                params![key],
                |row| row.get(0),
            )
            .optional()
            .unwrap()
    }

    fn count(&self) -> i64 {
        self.0
            .query_row("SELECT count(*) FROM charge", [], |row| row.get(0))
            .unwrap()
    }
}

#[test]
fn changed_receipt_is_rejected_even_when_the_json_still_decodes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("damaged.db");
    let mut host = Activities::create(&path, PROGRAM).unwrap();
    let op = host
        .start(
            "order",
            "bill",
            request("charge", RecoveryPolicy::ReconcileOnly),
        )
        .unwrap();
    let attempt = host.begin(&op.id, 0).unwrap().unwrap();
    host.record(&attempt, 1, Outcome::Succeeded(json!("receipt-123")))
        .unwrap();
    drop(host);
    let db = Connection::open(&path).unwrap();
    let mut bytes: Vec<u8> = db
        .query_row("SELECT state FROM workflow", [], |row| row.get(0))
        .unwrap();
    let offset = bytes.windows(11).position(|v| v == b"receipt-123").unwrap();
    bytes[offset + 10] = b'4';
    serde_json::from_slice::<Operation>(&bytes[32..]).unwrap();
    db.execute("UPDATE workflow SET state = ?1", [bytes])
        .unwrap();
    drop(db);
    assert!(matches!(
        Activities::open(path, PROGRAM),
        Err(Error::Corrupt("damaged activity head"))
    ));
}

#[test]
fn committed_attempts_and_deduplicated_replies_survive_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("workflow.db");
    let provider_path = dir.path().join("provider.db");
    let mut host = Activities::create(&path, PROGRAM).unwrap();
    let provider = Provider::create(&provider_path);
    let req = request("billing.charge", RecoveryPolicy::SameKey);
    let operation = host.start("order-1", "payment", req.clone()).unwrap();
    assert_eq!(
        host.start("order-1", "payment", req.clone()).unwrap(),
        operation
    );
    assert!(matches!(
        host.start(
            "order-1",
            "payment",
            request("billing.refund", RecoveryPolicy::SameKey)
        ),
        Err(Error::IntentConflict),
    ));

    // Restart between the committed intent and dispatch.
    drop(host);
    let mut host = Activities::open(&path, PROGRAM).unwrap();
    assert_eq!(host.recover().unwrap(), vec![operation.clone()]);
    let attempt = host.begin(&operation.id, 100).unwrap().unwrap();
    assert_eq!(attempt.number, 1);
    assert!(host.begin(&operation.id, 100).unwrap().is_none());

    // The external commit crosses a different durability boundary. Lose the reply.
    let receipt = provider.charge(&operation.id, Some(&attempt.operation_id));
    drop(provider);
    drop(host);
    let mut host = Activities::open(&path, PROGRAM).unwrap();
    let provider = Provider::open(&provider_path);
    assert!(host.begin(&operation.id, 110).unwrap().is_none());
    let recovered = host.get(&operation.id).unwrap().unwrap();
    assert_eq!(recovered.status, Status::InFlight);
    assert_eq!(recovered.attempts[0].attempt, attempt);
    assert!(recovered.attempts[0].outcome.is_none());
    let unknown = host
        .reconcile(
            &operation.id,
            recovered.revision,
            120,
            Resolution::Inconclusive("lookup unavailable".into()),
        )
        .unwrap();
    assert_eq!(
        unknown.status,
        Status::Unknown {
            reason: "lookup unavailable".into(),
            retry_at_ms: Some(130)
        }
    );
    assert_eq!(
        host.reconcile(
            &operation.id,
            recovered.revision,
            999,
            Resolution::Inconclusive("lookup unavailable".into())
        )
        .unwrap(),
        unknown
    );
    assert!(host.begin(&operation.id, 129).unwrap().is_none());
    let retry = host.begin(&operation.id, 130).unwrap().unwrap();
    assert_eq!(retry.operation_id, attempt.operation_id);
    assert_eq!(retry.number, 2);
    assert_eq!(
        provider.charge(&operation.id, Some(&retry.operation_id)),
        receipt
    );
    assert_eq!(provider.count(), 1);
    let outcome = Outcome::Succeeded(json!(receipt));
    let committed = host.record(&retry, 131, outcome.clone()).unwrap();

    drop(host);
    let mut host = Activities::open(&path, PROGRAM).unwrap();
    assert_eq!(
        host.record(&retry, 1000, outcome.clone()).unwrap(),
        committed
    );
    assert_eq!(host.start("order-1", "payment", req).unwrap(), committed);
    assert!(host.begin(&operation.id, 1000).unwrap().is_none());
    assert!(host.record(&attempt, 1000, outcome).is_err());
    assert!(
        host.record(&retry, 1000, Outcome::Rejected("conflicting reply".into()))
            .is_err()
    );
    assert_eq!(committed.status, Status::Succeeded(json!(receipt)));
}

#[test]
fn reconciliation_finds_result_or_proves_absence_without_blind_retry() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("workflow.db");
    let mut host = Activities::create(&path, PROGRAM).unwrap();
    let provider = Provider::create(&dir.path().join("provider.db"));
    let req = request("billing.charge", RecoveryPolicy::ReconcileOnly);
    let operation = host.start("order-2", "payment", req.clone()).unwrap();
    let attempt = host.begin(&operation.id, 0).unwrap().unwrap();
    // The provider lacks idempotent dispatch but can look up a recorded charge
    // by its reference. The host may not assume a repeated charge deduplicates.
    let receipt = provider.charge(&operation.id, None);
    let unknown = host
        .record(&attempt, 1, Outcome::Unknown("timeout".into()))
        .unwrap();
    assert_eq!(
        unknown.status,
        Status::Unknown {
            reason: "timeout".into(),
            retry_at_ms: None
        }
    );
    drop(host);
    let mut host = Activities::open(&path, PROGRAM).unwrap();
    assert!(host.begin(&operation.id, 1_000_000).unwrap().is_none());
    assert!(
        host.compensate(&operation.id, "refund", req.clone())
            .is_err()
    );
    let resolved = host
        .reconcile(
            &operation.id,
            unknown.revision,
            1_000_000,
            Resolution::Applied(json!(provider.lookup(&operation.id).unwrap())),
        )
        .unwrap();
    assert_eq!(resolved.status, Status::Succeeded(json!(receipt)));
    assert_eq!(provider.count(), 1);

    // A crash after committing the attempt but before dispatch also looks
    // unresolved. Definitive provider absence makes a new attempt safe.
    let untouched = host.start("order-3", "payment", req).unwrap();
    host.begin(&untouched.id, 100).unwrap().unwrap();
    drop(host);
    let mut host = Activities::open(&path, PROGRAM).unwrap();
    let inflight = host.get(&untouched.id).unwrap().unwrap();
    assert_eq!(provider.lookup(&untouched.id), None);
    let waiting = host
        .reconcile(
            &untouched.id,
            inflight.revision,
            200,
            Resolution::NotApplied("provider fenced prior attempt".into()),
        )
        .unwrap();
    assert_eq!(waiting.status, Status::Waiting { retry_at_ms: 210 });
    assert!(host.begin(&untouched.id, 209).unwrap().is_none());
    assert_eq!(host.begin(&untouched.id, 210).unwrap().unwrap().number, 2);
    assert_eq!(provider.count(), 1);
}

#[test]
fn failed_compensation_is_separate_and_operator_evidence_is_durable() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("workflow.db");
    let mut host = Activities::create(&path, PROGRAM).unwrap();
    let original = host
        .start(
            "order-4",
            "payment",
            request("billing.charge", RecoveryPolicy::SameKey),
        )
        .unwrap();
    let attempt = host.begin(&original.id, 1).unwrap().unwrap();
    let original = host
        .record(&attempt, 2, Outcome::Succeeded(json!("payment-1")))
        .unwrap();
    let req = request("billing.refund", RecoveryPolicy::ReconcileOnly);
    let refund = host
        .compensate(&original.id, "payment", req.clone())
        .unwrap();
    assert_ne!(refund.id, original.id);
    assert_eq!(refund.compensates.as_deref(), Some(original.id.as_str()));
    let attempt = host.begin(&refund.id, 3).unwrap().unwrap();
    let failed = host
        .record(&attempt, 4, Outcome::Rejected("refund blocked".into()))
        .unwrap();
    assert_eq!(failed.status, Status::Failed("refund blocked".into()));
    assert_eq!(host.get(&original.id).unwrap().unwrap(), original);
    drop(host);

    let mut host = Activities::open(&path, PROGRAM).unwrap();
    assert_eq!(
        host.compensate(&original.id, "payment", req).unwrap(),
        failed
    );
    assert!(host.begin(&refund.id, 1000).unwrap().is_none());
    let applied = Resolution::Applied(json!("manual-refund-1"));
    assert!(matches!(
        host.resolve(
            &refund.id,
            refund.revision,
            "case-1",
            10,
            applied.clone(),
            "provider statement"
        ),
        Err(Error::StaleRevision { .. })
    ));
    assert!(
        host.resolve(
            &refund.id,
            failed.revision,
            "case-1",
            10,
            applied.clone(),
            " "
        )
        .is_err()
    );
    let resolved = host
        .resolve(
            &refund.id,
            failed.revision,
            "case-1",
            10,
            applied.clone(),
            "provider statement",
        )
        .unwrap();
    drop(host);
    let mut host = Activities::open(&path, PROGRAM).unwrap();
    assert_eq!(
        host.resolve(
            &refund.id,
            failed.revision,
            "case-1",
            100,
            applied,
            "provider statement"
        )
        .unwrap(),
        resolved
    );
    assert!(
        host.resolve(
            &refund.id,
            failed.revision,
            "case-1",
            100,
            Resolution::NotApplied("different decision".into()),
            "provider statement"
        )
        .is_err()
    );
    assert_eq!(resolved.status, Status::Succeeded(json!("manual-refund-1")));
    assert_eq!(
        resolved.operator_resolutions[0].evidence,
        "provider statement"
    );
    assert_eq!(host.get(&original.id).unwrap().unwrap(), original);
}

#[test]
fn retry_budget_and_deadlines_are_bounded_and_survive_clock_changes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("workflow.db");
    let mut host = Activities::create(&path, PROGRAM).unwrap();
    let req = request("inventory.reserve", RecoveryPolicy::SameKey);
    let op = host.start("order-5", "reserve", req).unwrap();
    let mut now = 10;
    for delay in [10, 20, 25, 25] {
        let attempt = host.begin(&op.id, now).unwrap().unwrap();
        let waiting = host
            .record(&attempt, now, Outcome::Retryable("not applied".into()))
            .unwrap();
        assert_eq!(
            waiting.status,
            Status::Waiting {
                retry_at_ms: now + delay
            }
        );
        drop(host);
        host = Activities::open(&path, PROGRAM).unwrap();
        assert!(host.begin(&op.id, 0).unwrap().is_none());
        assert!(host.begin(&op.id, now + delay - 1).unwrap().is_none());
        now += delay;
    }
    let final_attempt = host.begin(&op.id, now).unwrap().unwrap();
    assert_eq!(final_attempt.number, 5);
    let unresolved = host
        .record(&final_attempt, now, Outcome::Unknown("reply lost".into()))
        .unwrap();
    assert_eq!(
        unresolved.status,
        Status::Unknown {
            reason: "reply lost".into(),
            retry_at_ms: None
        }
    );
    assert!(host.begin(&op.id, i64::MAX).unwrap().is_none());
    let closed = host
        .resolve(
            &op.id,
            unresolved.revision,
            "case-2",
            now,
            Resolution::NotApplied("confirmed absent".into()),
            "provider statement",
        )
        .unwrap();
    assert_eq!(closed.status, Status::Failed("confirmed absent".into()));
    assert!(host.begin(&op.id, i64::MAX).unwrap().is_none());

    let op = host
        .start(
            "order-6",
            "reserve",
            request("inventory.reserve", RecoveryPolicy::SameKey),
        )
        .unwrap();
    let attempt = host.begin(&op.id, i64::MAX - 1).unwrap().unwrap();
    let unresolved = host
        .record(
            &attempt,
            i64::MAX - 1,
            Outcome::Unknown("reply lost".into()),
        )
        .unwrap();
    assert_eq!(
        unresolved.status,
        Status::Unknown {
            reason: "reply lost".into(),
            retry_at_ms: None
        }
    );
    assert!(host.begin(&op.id, i64::MAX).unwrap().is_none());
}

#[test]
fn tessera_policy_exercises_the_same_bounds_as_the_sqlite_host() {
    let fixture = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/workflow-activities/policy.tes"
    );
    let policy = request("shipping.dispatch", RecoveryPolicy::SameKey).retry;
    for attempt in 0..=6 {
        let result = policy
            .delay_ms(attempt)
            .map_or_else(|| "None".to_string(), |d| format!("Some({d})"));
        check_policy(fixture, "main", &attempt.to_string(), &result);
    }
    check_policy(fixture, "keyed", "2 100", "RetryAt(120)");
    check_policy(fixture, "keyed", "5 100", "NeedsResolution()");
    check_policy(
        fixture,
        "keyed",
        "1 9223372036854775806",
        "NeedsResolution()",
    );
    check_policy(fixture, "unkeyed", "1 100", "NeedsResolution()");
    check_policy(fixture, "absent", "2 100", "RetryAt(120)");
    check_policy(fixture, "absent", "5 100", "StopRetrying()");
    check_policy(fixture, "invalid", "", "false");
    check_policy(fixture, "large", "63", "Some(4611686018427387904)");
    check_policy(fixture, "large", "64", "Some(9223372036854775807)");
}

fn check_policy(fixture: &str, entry: &str, input: &str, expected: &str) {
    let mut child = Process::new(env!("CARGO_BIN_EXE_tessera"))
        .args(["run", fixture, "-", "--only", entry])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{entry}({input}): {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim(),
        format!("⟨result: {expected}⟩"),
        "{entry}({input})"
    );
}

#[test]
fn unreadable_activity_states_never_replace_recoverable_heads() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("depth.db");
    let nested =
        |depth| (0..depth).fold(json!(1), |value, _| serde_json::Value::Array(vec![value]));
    let mut host = Activities::create(&path, PROGRAM).unwrap();
    let mut req = request("charge", RecoveryPolicy::ReconcileOnly);
    req.payload = nested(125);
    let control = host.start("order", "control", req.clone()).unwrap();
    req.payload = nested(126);
    assert!(matches!(
        host.start("order", "deep", req),
        Err(Error::Codec(_))
    ));

    let op = host
        .start(
            "order",
            "bill",
            request("charge", RecoveryPolicy::ReconcileOnly),
        )
        .unwrap();
    let attempt = host.begin(&op.id, 0).unwrap().unwrap();
    let pending = host.get(&op.id).unwrap().unwrap();
    // A receipt also appears inside the attempt history, deeper than a request.
    assert!(matches!(
        host.record(&attempt, 1, Outcome::Succeeded(nested(124))),
        Err(Error::Codec(_))
    ));
    assert!(matches!(
        host.reconcile(
            &op.id,
            pending.revision,
            2,
            Resolution::Applied(nested(127))
        ),
        Err(Error::Codec(_))
    ));
    drop(host);

    let mut host = Activities::open(&path, PROGRAM).unwrap();
    assert_eq!(host.get(&control.id).unwrap(), Some(control));
    assert_eq!(host.get(&op.id).unwrap(), Some(pending));
    // The rejected reply did not consume the attempt's event ID.
    let completed = host
        .record(&attempt, 3, Outcome::Succeeded(json!(42)))
        .unwrap();
    assert_eq!(completed.status, Status::Succeeded(json!(42)));
}
