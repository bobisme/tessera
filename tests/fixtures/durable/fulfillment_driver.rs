// Compiled exclusively in the release test. The parent controls delivery and
// crash points over pipes. No production launcher reads these messages.
fn exchange(request: &str) -> String {
    use std::io::Write;
    println!("{request}");
    std::io::stdout().flush().unwrap();
    let mut line = String::new();
    assert!(std::io::stdin().read_line(&mut line).unwrap() > 0);
    if line.trim() == "kill" {
        unsafe extern "C" {
            fn raise(signal: i32) -> i32;
        }
        // SAFETY: SIGKILL is a valid signal and raise takes no pointers.
        unsafe { raise(9) };
        unreachable!()
    }
    line.trim().to_owned()
}

use workflow_activities::{
    Activities, Operation, Outcome, RecoveryPolicy, Request, Resolution, RetryPolicy, Status,
};

const WORKFLOW: &str = "order-7";
// Pin the payment protocol independently so a frame schema upgrade cannot
// create a second idempotency key for a charge already accepted by the peer.
const ACTIVITY_PROTOCOL: &str = "fulfill/order-activities/1";

fn activity_commit<T>(step: &str, event: &str, commit: impl FnOnce() -> T) -> T {
    exchange(&format!("before activity {step} {event}"));
    let result = commit();
    exchange(&format!("after activity {step} {event}"));
    result
}

fn intent(activities: &mut Activities, step: &str, compensates: Option<&str>) -> Operation {
    if let Some(operation) = activities.recover().unwrap().into_iter().find(|operation| {
        operation.workflow_id == WORKFLOW
            && operation.step == step
            && operation.compensates.as_deref() == compensates
    }) {
        return operation;
    }
    let request = Request {
        activity: step.into(),
        payload: serde_json::json!({"order": WORKFLOW}),
        recovery: if step == "charge" {
            RecoveryPolicy::SameKey
        } else {
            RecoveryPolicy::ReconcileOnly
        },
        retry: RetryPolicy {
            max_attempts: 5,
            initial_delay_ms: 10,
            max_delay_ms: 50,
        },
    };
    activity_commit(step, "intent", || match compensates {
        Some(parent) => activities.compensate(parent, step, request).unwrap(),
        None => activities.start(WORKFLOW, step, request).unwrap(),
    })
}

fn drive(activities: &mut Activities, mut operation: Operation) -> Operation {
    let step = operation.step.clone();
    let mut now_ms = 0;
    loop {
        match operation.status {
            Status::Succeeded(_) | Status::Failed(_) => return operation,
            Status::InFlight | Status::Unknown { .. } => {
                let answer = exchange(&format!("lookup {step} {}", operation.id));
                let resolution = match answer.as_str() {
                    "unknown" => Resolution::Inconclusive("lookup unavailable".into()),
                    "absent" => Resolution::NotApplied("provider confirmed absence".into()),
                    receipt if receipt.starts_with("receipt-") => {
                        Resolution::Applied(serde_json::json!(receipt))
                    }
                    _ => panic!("invalid provider evidence"),
                };
                let inconclusive = matches!(resolution, Resolution::Inconclusive(_));
                let event = format!("reconcile/{}", operation.revision);
                operation = activity_commit(&step, &event, || {
                    activities
                        .reconcile(&operation.id, operation.revision, now_ms, resolution)
                        .unwrap()
                });
                if inconclusive {
                    if let Status::Unknown {
                        retry_at_ms: Some(deadline),
                        ..
                    } = operation.status
                        && exchange(&format!("retry clock {step}")) == "due"
                    {
                        now_ms = deadline;
                        operation = dispatch(activities, &operation, now_ms);
                    } else {
                        exchange(&format!("unresolved {step}"));
                        std::process::exit(2);
                    }
                }
            }
            Status::Ready | Status::Waiting { .. } => {
                if let Status::Waiting { retry_at_ms } = operation.status {
                    // This fixture advances its activity retry clock to the
                    // recorded deadline. Frame timer behavior is separate.
                    now_ms = retry_at_ms;
                }
                operation = dispatch(activities, &operation, now_ms);
            }
        }
    }
}

fn dispatch(activities: &mut Activities, operation: &Operation, now_ms: i64) -> Operation {
    let step = &operation.step;
    let event = format!("begin/{}", operation.attempts.len() + 1);
    let attempt = activity_commit(step, &event, || {
        activities.begin(&operation.id, now_ms).unwrap().unwrap()
    });
    exchange(&format!("before provider {step}"));
    let answer = exchange(&format!(
        "dispatch {step} {} {}",
        attempt.operation_id, attempt.number
    ));
    let outcome = match answer.as_str() {
        "rejected" => Outcome::Rejected("provider rejected".into()),
        "timeout" => Outcome::Unknown("provider reply lost".into()),
        receipt if receipt.starts_with("receipt-") => {
            Outcome::Succeeded(serde_json::json!(receipt))
        }
        _ => panic!("invalid provider reply"),
    };
    let event = format!("reply/{}", attempt.number);
    activity_commit(step, &event, || {
        activities.record(&attempt, now_ms, outcome).unwrap()
    })
}

fn compensate_charge(activities: &mut Activities) {
    let charge = intent(activities, "charge", None);
    assert!(matches!(charge.status, Status::Succeeded(_)));
    let refund = intent(activities, "refund", Some(&charge.id));
    let mut refund = drive(activities, refund);
    if matches!(refund.status, Status::Failed(_)) {
        let answer = exchange(&format!("operator refund {}", refund.id));
        if answer == "pending" {
            exchange("failed refund");
            std::process::exit(3);
        }
        let receipt = answer.strip_prefix("manual ").unwrap();
        refund = activity_commit("refund", "operator", || {
            activities
                .resolve(
                    &refund.id,
                    refund.revision,
                    "refund-case-7",
                    0,
                    Resolution::Applied(serde_json::json!(receipt)),
                    "independent provider ledger, refund-case-7",
                )
                .unwrap()
        });
    }
    let Status::Succeeded(receipt) = refund.status else {
        unreachable!()
    };
    exchange(&format!("compensated {}", receipt.as_str().unwrap()));
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    use journal::{Command, Commit, Identity, Journal, Transition};
    let mut args = std::env::args().skip(1);
    let binding = args.next().unwrap();
    let path = std::path::Path::new(binding.strip_prefix("--journal=").unwrap());
    let activity_path = path.with_extension("activities.db");
    let id = Identity {
        program: PROGRAM_IDENTITY,
        state_codec: SCHEMA_IDENTITY,
    };
    match args.next().as_deref() {
        Some("--provision") => {
            // No partial deployment is repaired implicitly. An interrupted
            // initial provision needs explicit cleanup before another attempt.
            if path.try_exists()?
                || activity_path.try_exists()?
                || path.with_extension("waits").try_exists()?
            {
                return Err("provision requires all stores to be absent".into());
            }
            Journal::create(path, id)?;
            Activities::create(&activity_path, ACTIVITY_PROTOCOL)?;
            shipment_store(path, true)?;
            exchange("provisioned");
            return Ok(());
        }
        Some("--descriptor") => {
            println!("{}", frame_upgrade::descriptor()?);
            return Ok(());
        }
        Some("--upgrade") => {
            // This release supports upgrade while a payment reply is pending.
            // Later checkpoints must finish under the original worker.
            let source = frame_upgrade::Source::parse(&std::fs::read("/data/source.json")?)?;
            let previous = Identity {
                program: &source.program,
                state_codec: source.state_codec(),
            };
            let journal = Journal::open(path, previous)?;
            let mut activities = Activities::open(&activity_path, ACTIVITY_PROTOCOL)?;
            assert_eq!(activities.recover()?.len(), 2);
            assert!(shipment_store(path, false)?.recover()?.workflows.is_empty());
            journal.migrate(
                id,
                |view| {
                    let snapshot = view.recover()?;
                    assert_eq!(snapshot.workflows.len(), 1);
                    let head = &snapshot.workflows[0];
                    assert_eq!(head.workflow_id, WORKFLOW);
                    assert_eq!(head.revision, 2);
                    assert_eq!(source.validate(&head.state).unwrap(), "charge");
                    assert_eq!(snapshot.intents.len(), 2);
                    assert_eq!(snapshot.intents[1].operation_id, "charge");
                    Ok(())
                },
                |head| {
                    source
                        .migrate(&head.state)
                        .map_err(|_| journal::Error::Corrupt("old frame"))
                },
                |view| {
                    let snapshot = view.recover()?;
                    assert_eq!(
                        validate_state(&snapshot.workflows[0].state).unwrap(),
                        "charge"
                    );
                    exchange("before upgrade commit");
                    Ok(())
                },
            )?;
            exchange("after upgrade commit");
            return Ok(());
        }
        None => {}
        Some(_) => return Err("unexpected fixture flag".into()),
    }
    let mut db = Journal::open(path, id)?;
    let mut activities = Activities::open(&activity_path, ACTIVITY_PROTOCOL)?;
    let mut waits = shipment_store(path, false)?;
    let mut revision = 0;
    let mut event = "start".to_string();
    let mut reply = "4".to_string();
    let mut now = 0u64;
    let mut step = match db.state(WORKFLOW)? {
        None => start(&reply).unwrap(),
        Some(head) => {
            revision = head.revision;
            if revision == 4 {
                exchange(&format!(
                    "complete {}",
                    String::from_utf8(head.state).unwrap()
                ));
                return Ok(());
            }
            let op = validate_state(&head.state).unwrap();
            let intent = db.recover()?.intents.pop().unwrap();
            assert_eq!(intent.operation_id, op);
            assert_eq!(intent.revision, revision);
            now = u64::from_le_bytes(intent.payload.try_into().unwrap());
            if op == "ship" {
                await_shipment(&mut waits, &head.state, now);
            }
            event = format!("{WORKFLOW}/{op}");
            let Some(receipt) = fulfill(&mut activities, &op) else {
                return Ok(());
            };
            reply = receipt;
            resume(&head.state).unwrap()
        }
    };
    loop {
        let (state, op) = match step {
            FrameStep::Park {
                state,
                delay_ns,
                operation_id,
                ..
            } => {
                now = now.checked_add(delay_ns).unwrap();
                (state, Some(operation_id))
            }
            FrameStep::Complete { output, .. } => (output.into_bytes(), None),
        };
        let due = now.to_le_bytes();
        let commands = op.map(|operation_id| Command {
            operation_id,
            payload: &due,
        });
        exchange(&format!("before commit {revision}"));
        assert_eq!(
            db.commit(Transition {
                workflow_id: WORKFLOW,
                expected_revision: revision,
                event_id: &event,
                event: reply.as_bytes(),
                state: &state,
                commands: commands.as_slice(),
            })?,
            Commit::Applied {
                revision: revision + 1
            }
        );
        revision += 1;
        exchange(&format!("after commit {revision}"));
        let Some(op) = op else {
            exchange(&format!("complete {}", String::from_utf8(state).unwrap()));
            return Ok(());
        };
        assert_eq!(now, if op == "ship" { 259_200_000_000_000 } else { 0 });
        if op == "ship" {
            await_shipment(&mut waits, &state, now);
        }
        event = format!("{WORKFLOW}/{op}");
        let Some(receipt) = fulfill(&mut activities, op) else {
            return Ok(());
        };
        reply = receipt;
        step = resume(&state).unwrap();
    }
}

fn fulfill(activities: &mut Activities, step: &str) -> Option<String> {
    let operation = intent(activities, step, None);
    match drive(activities, operation).status {
        Status::Succeeded(value) => Some(value.as_str().unwrap().into()),
        Status::Failed(_) if step == "ship" => {
            compensate_charge(activities);
            None
        }
        status => panic!("unexpected activity outcome for {step}: {status:?}"),
    }
}

fn main() -> std::process::ExitCode {
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            std::process::ExitCode::FAILURE
        }
    }
}
