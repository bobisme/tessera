use tessera::simulation::network::{
    Delivery, DeliveryFault, DeliveryOutcome, MessageId, Network, NetworkError, NodeId,
};

const A: NodeId = NodeId(1);
const B: NodeId = NodeId(2);
const C: NodeId = NodeId(3);

#[test]
fn delayed_copies_keep_their_send_dependency_and_stable_order() {
    let mut network = Network::default();
    let from_b = network.send(B, A, "from B", &[3]).unwrap();
    let first = network.send(A, B, "from A", &[3, 1, 3]).unwrap();
    let second = network.send(A, C, "to C", &[3]).unwrap();
    assert_eq!(
        first,
        MessageId {
            source: A,
            ordinal: 1
        }
    );
    assert_eq!(
        second,
        MessageId {
            source: A,
            ordinal: 2
        }
    );
    assert_eq!(network.next_due(), Some(1));
    assert_eq!(network.step(0, DeliveryFault::Lose).unwrap(), None);

    for (tick, message, copy, destination, text) in [
        (1, first, 1, B, "from A"),
        (3, first, 0, B, "from A"),
        (3, first, 2, B, "from A"),
        (3, second, 0, C, "to C"),
        (3, from_b, 0, A, "from B"),
    ] {
        let delivery = network.step(10, DeliveryFault::None).unwrap().unwrap();
        assert_eq!(network.now(), tick);
        assert_eq!(
            (
                delivery.tick,
                delivery.message,
                delivery.copy,
                delivery.destination,
                delivery.sent_at
            ),
            (tick, message, copy, destination, 0),
        );
        let DeliveryOutcome::Delivered(payload) = delivery.outcome else {
            panic!("expected delivery for {message:?}, copy {copy}");
        };
        assert_eq!(*payload, text);
    }
    assert_eq!(network.next_due(), None);
    assert_eq!(network.step(10, DeliveryFault::None).unwrap(), None);
    assert_eq!(network.now(), 10);
}

#[test]
fn partitions_are_checked_at_delivery_and_healing_only_affects_future_attempts() {
    let mut network = Network::default();
    let outbound = network.send(A, B, "outbound", &[1, 3]).unwrap();
    let inbound = network.send(B, A, "inbound", &[1]).unwrap();
    network.partition(B, A);
    let queued_while_cut = network.send(B, A, "queued", &[3]).unwrap();
    let unaffected = network.send(A, C, "unaffected", &[2]).unwrap();

    for message in [outbound, inbound] {
        let delivery = network.step(1, DeliveryFault::None).unwrap().unwrap();
        assert_eq!(delivery.message, message);
        assert_eq!(delivery.outcome, DeliveryOutcome::Partitioned);
    }
    let delivery = network.step(2, DeliveryFault::None).unwrap().unwrap();
    assert_eq!(delivery.message, unaffected);
    assert!(matches!(delivery.outcome, DeliveryOutcome::Delivered(_)));
    network.heal(A, B);

    let delivery = network.step(3, DeliveryFault::Lose).unwrap().unwrap();
    assert_eq!((delivery.message, delivery.copy), (outbound, 1));
    assert_eq!(delivery.outcome, DeliveryOutcome::Lost);
    let delivery = network.step(3, DeliveryFault::None).unwrap().unwrap();
    assert_eq!(delivery.message, queued_while_cut);
    assert!(matches!(delivery.outcome, DeliveryOutcome::Delivered(_)));
    assert_eq!(network.step(4, DeliveryFault::None).unwrap(), None);

    let retry = network.send(A, B, "outbound", &[0]).unwrap();
    assert_ne!(retry, outbound);
    let delivery = network.step(4, DeliveryFault::None).unwrap().unwrap();
    assert_eq!(
        (delivery.message, delivery.sent_at, delivery.tick),
        (retry, 4, 4)
    );
    assert!(matches!(delivery.outcome, DeliveryOutcome::Delivered(_)));
}

#[test]
fn rejected_operations_leave_clock_queue_and_send_identity_intact() {
    let mut network = Network::default();
    let tick = u64::MAX - 1;
    assert_eq!(network.step(tick, DeliveryFault::None).unwrap(), None);
    assert_eq!(network.send(A, B, (), &[]), Err(NetworkError::NoCopies));
    assert_eq!(
        network.send(A, B, (), &[0, 2]),
        Err(NetworkError::ClockOverflow)
    );
    assert_eq!(network.next_due(), None);
    let message = network.send(A, B, (), &[1]).unwrap();
    assert_eq!(message.ordinal, 1);
    assert_eq!(
        network.step(tick - 1, DeliveryFault::Lose),
        Err(NetworkError::ClockRewind {
            now: tick,
            requested: tick - 1
        })
    );
    assert_eq!(network.now(), tick);
    assert_eq!(network.next_due(), Some(u64::MAX));
    let delivery = network
        .step(u64::MAX, DeliveryFault::None)
        .unwrap()
        .unwrap();
    assert_eq!(delivery.tick, u64::MAX);
    assert_eq!(delivery.message, message);
    assert!(matches!(delivery.outcome, DeliveryOutcome::Delivered(_)));
}

#[derive(Default)]
struct Replicas([u64; 3]);

impl Replicas {
    fn apply(&mut self, delivery: &Delivery<u64>) {
        let before = self.0;
        if let DeliveryOutcome::Delivered(version) = &delivery.outcome {
            let replica = match delivery.destination {
                A => &mut self.0[0],
                B => &mut self.0[1],
                C => &mut self.0[2],
                node => panic!("unknown replica {node:?}"),
            };
            *replica = (*replica).max(**version);
        }
        for (old, new) in before.into_iter().zip(self.0) {
            assert!(new >= old, "version regressed after {delivery:?}");
        }
    }
}

/// A finite history: write to A and B, drop C's copy at the partition,
/// then leave the older duplicate to arrive after C's retry.
fn partitioned_write() -> (Network<u64>, Replicas) {
    let mut network = Network::default();
    let mut replicas = Replicas::default();
    network.send(A, C, 1, &[0, 6]).unwrap();
    replicas.apply(&network.step(0, DeliveryFault::None).unwrap().unwrap());
    assert_eq!(replicas.0, [0, 0, 1]);

    network.partition(A, C);
    network.send(A, A, 2, &[1]).unwrap();
    network.send(A, B, 2, &[1]).unwrap();
    network.send(A, C, 2, &[1]).unwrap();
    for expected_destination in [A, B, C] {
        let delivery = network.step(1, DeliveryFault::None).unwrap().unwrap();
        assert_eq!(delivery.destination, expected_destination);
        if expected_destination == C {
            assert_eq!(delivery.outcome, DeliveryOutcome::Partitioned);
        }
        replicas.apply(&delivery);
    }
    assert_eq!(replicas.0, [2, 2, 1]);
    (network, replicas)
}

#[test]
fn replicas_converge_within_the_declared_drain_bound_after_heal_and_retry() {
    const DRAIN_DEADLINE: u64 = 6;
    const DRAIN_ATTEMPTS: usize = 2;
    let (mut network, mut replicas) = partitioned_write();
    network.heal(A, C);
    let retry = network.send(A, C, 2, &[3]).unwrap();

    assert_eq!(network.step(3, DeliveryFault::None).unwrap(), None);
    assert_eq!(replicas.0, [2, 2, 1]);
    for (tick, version) in [(4, 2), (6, 1)].into_iter().take(DRAIN_ATTEMPTS) {
        let delivery = network
            .step(DRAIN_DEADLINE, DeliveryFault::None)
            .unwrap()
            .expect("each pending copy must be serviced within the drain bound");
        assert_eq!(delivery.tick, tick);
        assert_eq!(delivery.outcome, DeliveryOutcome::Delivered(version.into()));
        if version == 2 {
            assert_eq!(delivery.message, retry);
        }
        replicas.apply(&delivery);
        assert_eq!(replicas.0, [2, 2, 2]);
    }
    assert_eq!(network.next_due(), None, "drain attempt bound exhausted");
}

#[test]
fn a_drained_permanent_partition_does_not_establish_liveness() {
    let (mut network, mut replicas) = partitioned_write();
    let retry = network.send(A, C, 2, &[3]).unwrap();
    for tick in [4, 6] {
        let delivery = network.step(6, DeliveryFault::None).unwrap().unwrap();
        assert_eq!(delivery.tick, tick);
        assert_eq!(delivery.outcome, DeliveryOutcome::Partitioned);
        if tick == 4 {
            assert_eq!(delivery.message, retry);
        }
        replicas.apply(&delivery);
        assert_eq!(replicas.0, [2, 2, 1]);
    }
    assert_eq!(network.next_due(), None);
}
