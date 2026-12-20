use std::num::NonZeroUsize;
use tessera::simulation::{
    Budgets, Config, Limit, Stop,
    network::{DeliveryOutcome, NodeId},
    scheduler::{Admission, Instruction, Packet, Scheduler, Turn, Wait},
};

const WAIT: Wait = Wait::External(7);

fn setup(events: usize, horizon: u64) -> Scheduler {
    Scheduler::new(
        Config::new(
            91,
            Budgets {
                fuel: 10,
                events,
                horizon,
            },
        ),
        NonZeroUsize::MIN,
    )
}

fn packet() -> Packet {
    Packet {
        body: vec![42],
        wake: WAIT,
    }
}

#[test]
fn mixed_batches_advance_one_clock_and_wake_only_on_delivery() {
    let mut scheduler = setup(20, 10);
    scheduler.turn(|_, _| Ok(Instruction::Block(WAIT))).unwrap();
    let first = scheduler
        .send_message(NodeId(0), NodeId(3), packet(), &[3, 8])
        .unwrap();
    scheduler.lose_delivery(first, 0).unwrap();
    scheduler.partition(NodeId(0), NodeId(3)).unwrap();
    let Turn::Admitted(first_batch) = scheduler.turn(|_, _| panic!("blocked")).unwrap() else {
        panic!("expected partitioned delivery");
    };
    assert_eq!(scheduler.world().now(), 3);
    assert!(
        matches!(&first_batch[..], [Admission::Network(delivery)] if delivery.outcome == DeliveryOutcome::Partitioned)
    );

    scheduler.heal(NodeId(0), NodeId(3)).unwrap();
    let timer = scheduler
        .schedule_delivery(tessera::simulation::TaskId::ROOT, 5, Wait::External(99))
        .unwrap();
    let retry = scheduler
        .send_message(NodeId(1), NodeId(3), packet(), &[5])
        .unwrap();
    let Turn::Admitted(batch) = scheduler
        .turn(|_, _| panic!("admit before running"))
        .unwrap()
    else {
        panic!("expected mixed admission");
    };
    assert!(matches!(&batch[..], [
        Admission::Timer(admitted),
        Admission::Network(duplicate),
        Admission::Network(new_send),
    ] if *admitted == timer
        && duplicate.message == first && duplicate.copy == 1
        && new_send.message == retry && new_send.sent_at == 3
        && matches!(&new_send.outcome, DeliveryOutcome::Delivered(packet) if packet.body == [42])));
    scheduler
        .turn(|_, world| {
            assert_eq!(world.now(), 8);
            Ok(Instruction::Complete)
        })
        .unwrap();
    assert_eq!(
        scheduler.turn(|_, _| panic!("finished")),
        Ok(Turn::Complete)
    );
}

#[test]
fn mixed_batch_budget_rejection_is_atomic() {
    for (events, horizon, limit) in [
        (3, 10, Limit::Events { permitted: 3 }),
        (
            10,
            2,
            Limit::Horizon {
                next: 3,
                permitted: 2,
            },
        ),
    ] {
        let mut scheduler = setup(events, horizon);
        scheduler.turn(|_, _| Ok(Instruction::Sleep(3))).unwrap();
        scheduler
            .send_message(NodeId(0), NodeId(3), packet(), &[3])
            .unwrap();
        assert_eq!(
            scheduler.turn(|_, _| panic!("budget exhausted")),
            Err(Stop::Inconclusive(limit))
        );
        assert_eq!(scheduler.world().now(), 0);
    }
}
