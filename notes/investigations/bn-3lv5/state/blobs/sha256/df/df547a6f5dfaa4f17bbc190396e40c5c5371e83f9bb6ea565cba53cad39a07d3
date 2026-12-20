//! Single-thread timing and loss controls for the same scheduler workload.
use std::{
    hint::black_box,
    num::{NonZeroU64, NonZeroUsize},
    time::Instant,
};
use tessera::{
    observe::{CapturePolicy, Classification, Grant::Metadata, effects::EffectTrace},
    simulation::{
        Budgets, Config, TaskId,
        network::{DeliveryOutcome, NodeId},
        scheduler::{Admission, Instruction, Packet, ReplayEvent, Scheduler, Turn, Wait},
    },
};

const MODES: [&str; 4] = ["baseline", "trace", "record", "replay"];
const WARMUP: usize = 4;
const SAMPLES: usize = 24;
const WAIT: Wait = Wait::External(7);

fn config(rounds: usize) -> Config {
    Config::new(
        99,
        Budgets {
            fuel: rounds + 1,
            events: rounds * 8 + 1,
            horizon: rounds as u64,
        },
    )
}

fn trace(capacity: usize) -> EffectTrace {
    EffectTrace::new(
        CapturePolicy::new(Metadata, Metadata, Metadata, Metadata),
        Classification::Public,
        capacity,
        NonZeroU64::MIN,
    )
    .unwrap()
}

fn drive(scheduler: &mut Scheduler, rounds: usize) -> tessera::simulation::Outcome<Turn> {
    for round in 0..rounds {
        scheduler
            .turn(|_, world| {
                assert_eq!(world.now(), round as u64);
                Ok(Instruction::Block(WAIT))
            })
            .unwrap();
        let timer = scheduler
            .schedule_delivery(TaskId::ROOT, 1, Wait::External(9))
            .unwrap();
        let message = scheduler
            .send_message(
                NodeId(0),
                NodeId(2),
                Packet {
                    body: vec![42],
                    wake: WAIT,
                },
                &[1, 1],
            )
            .unwrap();
        scheduler.lose_delivery(message, 0).unwrap();
        let Turn::Admitted(batch) = scheduler.turn(|_, _| unreachable!()).unwrap() else {
            panic!("expected mixed admission");
        };
        assert!(matches!(&batch[..], [
            Admission::Timer(admitted),
            Admission::Network(first),
            Admission::Network(second),
        ] if *admitted == timer && first.message == message && second.message == message
            && first.outcome == DeliveryOutcome::Lost
            && matches!(&second.outcome, DeliveryOutcome::Delivered(packet) if packet.body == [42])));
        black_box(batch);
    }
    scheduler
        .turn(|_, world| {
            assert_eq!(world.now(), rounds as u64);
            Ok(Instruction::Complete)
        })
        .unwrap();
    scheduler.turn(|_, _| unreachable!())
}

fn bench(rounds: usize) {
    let quantum = NonZeroUsize::MIN;
    let mut full = Scheduler::record(config(rounds), quantum);
    assert_eq!(drive(&mut full, rounds), Ok(Turn::Complete));
    let events = full.recorded_events().unwrap();
    assert_eq!(events.len(), rounds * 5 + 2);

    let mut times: [Vec<u128>; 4] = std::array::from_fn(|_| Vec::new());
    for iteration in 0..(WARMUP + SAMPLES) {
        for offset in 0..MODES.len() {
            let mode = (iteration + offset) % MODES.len();
            let mut scheduler = match mode {
                0 => Scheduler::new(config(rounds), quantum),
                1 => Scheduler::new_observed(config(rounds), quantum, trace(rounds * 2)),
                2 => Scheduler::record(config(rounds), quantum),
                3 => Scheduler::replay_events(config(rounds), quantum, events.to_vec()),
                _ => unreachable!(),
            };
            let start = Instant::now();
            assert_eq!(drive(&mut scheduler, rounds), Ok(Turn::Complete));
            let elapsed = start.elapsed().as_nanos();
            if iteration >= WARMUP {
                times[mode].push(elapsed);
            }
            if let Some(ordinary) = scheduler.world().effect_trace() {
                assert_eq!(ordinary.pending().len(), rounds * 2);
                assert_eq!(ordinary.health(), Default::default());
            }
            assert_eq!(scheduler.choices(), full.choices());
            if mode == 2 {
                assert_eq!(scheduler.recorded_events().unwrap(), events);
            }
        }
    }
    for (mode, samples) in MODES.into_iter().zip(&mut times) {
        samples.sort_unstable();
        let median = (samples[SAMPLES / 2 - 1] + samples[SAMPLES / 2]) / 2;
        println!("rounds={rounds} mode={mode} median_ns={median} sorted_samples_ns={samples:?}");
    }

    let mut both = Scheduler::record_observed(config(rounds), quantum, trace(8));
    assert_eq!(drive(&mut both, rounds), Ok(Turn::Complete));
    let ordinary = both.world().effect_trace().unwrap();
    let retained = ordinary.pending().len();
    let drops = ordinary.health().capacity_drops;
    assert_eq!((retained, drops), (8, (rounds * 2 - 8) as u64));
    let combined_events = both.recorded_events().unwrap();
    assert_eq!(combined_events, events);
    let mut replay = Scheduler::replay_events(config(rounds), quantum, combined_events.to_vec());
    assert_eq!(drive(&mut replay, rounds), Ok(Turn::Complete));
    let mut prefix = combined_events.to_vec();
    assert!(matches!(prefix.pop(), Some(ReplayEvent::Finish { .. })));
    let mut replay = Scheduler::replay_events(config(rounds), quantum, prefix);
    // Recreate the same calculation; only the last turn should fail.
    assert!(matches!(
        drive(&mut replay, rounds),
        Err(tessera::simulation::Stop::Failed(error)) if error.message.contains("found Finish")
    ));
    println!(
        "rounds={rounds} trace_retained={retained} trace_capacity_drops={drops} replay_retained={} replay_missing=0 full_replay=complete missing_finish=rejected modeled_losses={rounds}",
        events.len()
    );
}

fn main() {
    println!("seed=99 warmup={WARMUP} samples={SAMPLES} quantum=1 single_thread=true");
    for rounds in [64, 512] {
        bench(rounds);
    }
}
