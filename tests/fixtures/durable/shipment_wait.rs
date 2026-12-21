fn shipment_store(
    path: &std::path::Path,
    provision: bool,
) -> Result<workflow_events::Store, workflow_events::Error> {
    let waits = path.with_extension("waits");
    let id = journal::Identity {
        program: "fulfill/carrier/1",
        state_codec: "wait/1",
    };
    if provision {
        workflow_events::Store::create(waits, id)
    } else {
        workflow_events::Store::open(waits, id)
    }
}

// Simulate a carrier hold expiring during three days of downtime. A duplicate
// signal for this wait must return its original receipt even after restart.
fn await_shipment(store: &mut workflow_events::Store, frame: &[u8], delay: u64) {
    use journal::Commit;
    use workflow_events::{Disposition, Input, Phase, Save, WaitSpec, Wake};
    let order = "order-7";
    let day = 86_400_000_000_000i64;
    let deadline = i64::try_from(delay).unwrap();
    assert_eq!(deadline, day * 3);
    if store.state(order).unwrap().is_none() {
        exchange("before checkpoint");
        store
            .checkpoint(
                Save {
                    workflow_id: order,
                    expected_revision: 0,
                    event_id: "hold",
                    now_unix_ns: 0,
                    frame,
                    commands: &[],
                },
                Some(WaitSpec {
                    signal: Some("release".into()),
                    deadline_unix_ns: Some(deadline),
                }),
            )
            .unwrap();
        exchange("after checkpoint");
    }
    let saved = store.state(order).unwrap().unwrap();
    assert_eq!(saved.frame, frame);
    assert_eq!(validate_state(&saved.frame).unwrap(), "ship");
    let signal = Input::Signal {
        wait_revision: 1,
        name: "release".into(),
        payload: vec![7],
    };
    if matches!(saved.phase, Phase::Waiting { .. }) {
        assert!(store.advance(order, day).unwrap().is_none());
        exchange("before wake");
        let wake = store
            .deliver(order, "carrier-1", deadline, signal.clone())
            .unwrap();
        assert_eq!(wake.disposition, Disposition::DeadlineWon);
        exchange("after wake");
    }
    let receipt = store
        .deliver(order, "carrier-1", deadline + day, signal)
        .unwrap();
    assert_eq!(receipt.commit, Commit::AlreadyApplied { revision: 2 });
    assert_eq!(receipt.disposition, Disposition::DeadlineWon);
    let head = store.state(order).unwrap().unwrap();
    assert_eq!(
        head.phase,
        Phase::Ready {
            wait_revision: 1,
            wake: Wake::Deadline {
                deadline_unix_ns: deadline
            },
        }
    );
    if matches!(saved.phase, Phase::Waiting { .. }) {
        exchange("after duplicate");
    }
}
