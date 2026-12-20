use std::num::NonZeroUsize;
use tessera::simulation::{
    Budgets, Config, Outcome, Stop, TaskId,
    network::NodeId,
    scheduler::{Instruction, Packet, ReplayEvent, Scheduler, Turn, Wait},
};

const WAIT: Wait = Wait::External(7);

fn config(seed: u64) -> Config {
    Config::new(
        seed,
        Budgets {
            fuel: 10,
            events: 20,
            horizon: 10,
        },
    )
}

fn fixture() -> Vec<ReplayEvent> {
    serde_json::from_str(include_str!(
        "fixtures/simulation/scheduler-network-replay.json"
    ))
    .unwrap()
}

fn replay(events: Vec<ReplayEvent>) -> Scheduler {
    Scheduler::replay_events(config(99), NonZeroUsize::MIN, events)
}

fn begin(scheduler: &mut Scheduler, delay: u64) -> Outcome<()> {
    scheduler.turn(|_, _| Ok(Instruction::Block(WAIT)))?;
    assert_eq!(
        scheduler.turn(|_, _| panic!("waiting"))?,
        Turn::BlockedOnInput
    );
    let message = scheduler.send_message(
        NodeId(0),
        NodeId(2),
        Packet {
            body: vec![42],
            wake: WAIT,
        },
        &[delay, delay],
    )?;
    scheduler.lose_delivery(message, 0)?;
    scheduler.schedule_delivery(TaskId::ROOT, 3, Wait::External(9))?;
    Ok(())
}

fn finish(scheduler: &mut Scheduler) -> Outcome<Turn> {
    assert!(matches!(
        scheduler.turn(|_, _| panic!("admit before dispatch"))?,
        Turn::Admitted(_)
    ));
    scheduler.turn(|_, world| {
        assert_eq!(world.now(), 3);
        Ok(Instruction::Complete)
    })?;
    scheduler.turn(|_, _| panic!("finished"))
}

fn divergence<T: std::fmt::Debug>(result: Outcome<T>, index: usize, detail: &str) {
    let Err(Stop::Failed(error)) = result else {
        panic!("expected divergence at event {index}, found {result:?}");
    };
    assert!(
        error
            .message
            .contains(&format!("diverged at event {index}:")),
        "{error:?}"
    );
    assert!(error.message.contains(detail), "{error:?}");
}

#[test]
fn records_and_replays_the_mixed_fixture() {
    let mut recording = Scheduler::record(config(12), NonZeroUsize::MIN);
    begin(&mut recording, 3).unwrap();
    assert_eq!(finish(&mut recording), Ok(Turn::Complete));
    assert_eq!(recording.recorded_events().unwrap(), fixture());
    let mut replay = replay(fixture());
    begin(&mut replay, 3).unwrap();
    assert_eq!(finish(&mut replay), Ok(Turn::Complete));
    assert_eq!(replay.turn(|_, _| panic!("finished")), Ok(Turn::Complete));
}

#[test]
fn rejects_changed_send_at_the_request() {
    let mut replay = replay(fixture());
    divergence(begin(&mut replay, 4), 1, "delays");
    assert_eq!(replay.world().now(), 0);
    assert!(replay.turn(|_, _| panic!("stopped")).is_err());
}

#[test]
fn rejects_reordered_ties_or_wrong_causes_before_admission() {
    for reorder in [true, false] {
        let mut events = fixture();
        let ReplayEvent::Admit { arrivals, .. } = &mut events[4] else {
            unreachable!()
        };
        if reorder {
            arrivals.swap(0, 2);
        } else {
            let tessera::simulation::scheduler::Arrival::Network { message, .. } = &mut arrivals[2]
            else {
                unreachable!()
            };
            message.ordinal += 1;
        }
        let mut replay = replay(events);
        begin(&mut replay, 3).unwrap();
        divergence(replay.turn(|_, _| panic!("must not dispatch")), 4, "Admit");
        assert_eq!(replay.world().now(), 0);
    }
}

#[test]
fn rejects_missing_tasks_before_dispatch() {
    let mut recording = Scheduler::record(config(0), NonZeroUsize::MIN);
    recording.turn(|_, _| Ok(Instruction::Spawn)).unwrap();
    recording.turn(|_, _| Ok(Instruction::Yield)).unwrap();
    let mut replay = replay(recording.recorded_events().unwrap().to_vec());
    replay.turn(|_, _| Ok(Instruction::Yield)).unwrap();
    divergence(
        replay.turn(|_, _| panic!("must not dispatch")),
        1,
        "runnable",
    );
}

#[test]
fn rejects_missing_and_extra_terminal_records() {
    let mut truncated = fixture();
    let terminal = truncated.pop().unwrap();
    let mut missing = replay(truncated);
    begin(&mut missing, 3).unwrap();
    divergence(finish(&mut missing), 6, "Finish");

    let mut trailing = fixture();
    trailing.push(terminal);
    let mut extra = replay(trailing);
    begin(&mut extra, 3).unwrap();
    divergence(finish(&mut extra), 7, "unused events");
}
