use std::num::NonZeroUsize;

use tessera::simulation::{
    Budgets, Config, Limit, Stop, TaskId, Timer, World,
    scheduler::{Boundary, Choice, Instruction, Scheduler, Task, Turn, Wait},
};

const BUDGETS: Budgets = Budgets {
    fuel: 30,
    events: 30,
    horizon: 10,
};

fn quantum() -> NonZeroUsize {
    NonZeroUsize::new(3).unwrap()
}

fn equal_tick_choices() -> Vec<Choice> {
    serde_json::from_str(include_str!(
        "fixtures/simulation/scheduler-equal-tick.json"
    ))
    .unwrap()
}

#[test]
fn replay_delivers_equal_tick_sleepers_before_dispatch() {
    let fixture = equal_tick_choices();
    let mut scheduler = Scheduler::replay(Config::new(99, BUDGETS), quantum(), fixture.clone());
    let mut steps = [
        (TaskId::ROOT, 0, Instruction::Spawn),
        (TaskId::ROOT, 0, Instruction::Sleep(10)),
        (TaskId(1), 0, Instruction::Sleep(10)),
        (TaskId(1), 10, Instruction::Complete),
        (TaskId::ROOT, 10, Instruction::Complete),
    ]
    .into_iter();
    let mut step = |task: &Task, world: &World| {
        let (id, tick, action) = steps.next().expect("unexpected dispatch");
        assert_eq!((task.id, world.now()), (id, tick));
        Ok(action)
    };
    for _ in 0..3 {
        assert!(matches!(
            scheduler.turn(&mut step).unwrap(),
            Turn::Ran { .. }
        ));
    }
    let delivery = scheduler
        .schedule_delivery(TaskId::ROOT, 10, Wait::External(0))
        .unwrap();
    assert_eq!(
        scheduler.turn(&mut step),
        Ok(Turn::Delivered(vec![
            Timer {
                tick: 10,
                source: 0,
                ordinal: 0,
                task: TaskId::ROOT,
            },
            delivery,
            Timer {
                tick: 10,
                source: 1,
                ordinal: 0,
                task: TaskId(1),
            },
        ]))
    );
    for _ in 0..2 {
        assert!(matches!(
            scheduler.turn(&mut step).unwrap(),
            Turn::Ran { .. }
        ));
    }
    assert_eq!(scheduler.turn(&mut step), Ok(Turn::Complete));
    assert_eq!(scheduler.choices(), fixture);
    assert_eq!(steps.next(), None);
}

#[test]
fn replay_rejects_the_first_runnable_set_mismatch_without_dispatching() {
    let mut replay = Scheduler::replay(Config::new(0, BUDGETS), quantum(), equal_tick_choices());
    replay.turn(|_, _| Ok(Instruction::Yield)).unwrap();
    let Err(Stop::Failed(error)) = replay.turn(|_, _| panic!("unexpected dispatch")) else {
        panic!("expected runnable set divergence");
    };
    assert_eq!(
        error.message,
        "scheduler replay diverged at choice 1: expected runnable [Path([]), Path([0])], found [Path([])]"
    );
    assert_eq!(replay.choices().len(), 1);
}

#[test]
fn replay_rejects_missing_unused_and_invalid_choices() {
    let fixture = equal_tick_choices();
    let mut invalid = fixture[..1].to_vec();
    invalid[0].chosen = fixture[1].runnable[1].clone();
    for (choices, expected) in [
        (Vec::new(), "missing choice"),
        (invalid, "recorded choice is not runnable"),
    ] {
        let mut replay = Scheduler::replay(Config::new(0, BUDGETS), quantum(), choices);
        let Err(Stop::Failed(error)) = replay.turn(|_, _| panic!("unexpected dispatch")) else {
            panic!("expected replay divergence");
        };
        assert!(error.message.ends_with(expected), "{error}");
        assert!(replay.choices().is_empty());
    }
    let mut extra = Scheduler::replay(Config::new(0, BUDGETS), quantum(), fixture);
    extra.turn(|_, _| Ok(Instruction::Complete)).unwrap();
    let Err(Stop::Failed(error)) = extra.turn(|_, _| panic!("unexpected dispatch")) else {
        panic!("expected unused choices to be rejected");
    };
    assert!(error.message.ends_with("quiescence with unused choices"));
}

#[test]
fn seeded_choices_are_stable_and_use_spawn_paths_instead_of_task_ids() {
    let run = |seed, replay| {
        let mut scheduler = match replay {
            Some(choices) => Scheduler::replay(Config::new(seed, BUDGETS), quantum(), choices),
            None => Scheduler::new(Config::new(seed, BUDGETS), quantum()),
        };
        let mut nested_spawned = false;
        let mut saw_spawn_order = false;
        let mut root_children = 0;
        for _ in 0..30 {
            let turn = scheduler
                .turn(|task, _| {
                    Ok(match task.path.ordinals() {
                        [] if root_children < 2 => {
                            root_children += 1;
                            Instruction::Spawn
                        }
                        [0] if root_children == 2 && !nested_spawned => {
                            nested_spawned = true;
                            Instruction::Spawn
                        }
                        _ => Instruction::Yield,
                    })
                })
                .unwrap();
            assert!(matches!(turn, Turn::Ran { .. }));
            let choice = scheduler.choices().last().unwrap();
            if choice.runnable.len() == 4 {
                let paths: Vec<_> = choice.runnable.iter().map(|path| path.ordinals()).collect();
                assert_eq!(paths, [&[][..], &[0], &[0, 0], &[1]]);
                saw_spawn_order = true;
            }
            if let Turn::Ran {
                boundary: Boundary::Spawned(task),
                ..
            } = turn
                && task.path.ordinals() == [0, 0]
            {
                assert_eq!(task.id, TaskId(3));
            }
        }
        assert!(saw_spawn_order);
        scheduler.choices().to_vec()
    };
    let choices = run(11, None);
    assert_eq!(run(11, None), choices);
    assert_eq!(run(99, Some(choices.clone())), choices);
    assert_ne!(run(99, None), choices);
}

#[test]
fn no_runnable_work_distinguishes_completion_deadlock_and_external_input() {
    let mut scheduler = Scheduler::new(Config::new(0, BUDGETS), quantum());
    scheduler.turn(|_, _| Ok(Instruction::Spawn)).unwrap();
    for _ in 0..2 {
        scheduler
            .turn(|task, _| Ok(Instruction::Block(Wait::Internal(1 - task.id.0))))
            .unwrap();
    }
    assert_eq!(
        scheduler.turn(|_, _| panic!("not runnable")),
        Ok(Turn::Deadlock)
    );
    assert_eq!(scheduler.world().now(), 0);

    let mut scheduler = Scheduler::new(Config::new(0, BUDGETS), quantum());
    let input = Wait::External(7);
    scheduler
        .turn(|_, _| Ok(Instruction::Block(input)))
        .unwrap();
    assert_eq!(
        scheduler.turn(|_, _| panic!("not runnable")),
        Ok(Turn::BlockedOnInput)
    );
    let wrong = scheduler
        .schedule_delivery(TaskId(8), 0, Wait::Internal(7))
        .unwrap();
    assert_eq!(
        scheduler.turn(|_, _| panic!("not runnable")),
        Ok(Turn::Delivered(vec![wrong]))
    );
    assert_eq!(
        scheduler.turn(|_, _| panic!("not runnable")),
        Ok(Turn::BlockedOnInput)
    );
    let right = scheduler.schedule_delivery(TaskId(8), 2, input).unwrap();
    assert_eq!(
        scheduler.turn(|_, _| panic!("not runnable")),
        Ok(Turn::Delivered(vec![right]))
    );
    scheduler.turn(|_, _| Ok(Instruction::Complete)).unwrap();
    assert_eq!(
        scheduler.turn(|_, _| panic!("not runnable")),
        Ok(Turn::Complete)
    );
    assert_eq!(scheduler.world().now(), 2);
}

#[test]
fn current_tick_deliveries_precede_runnable_work_but_future_deliveries_wait() {
    let mut scheduler = Scheduler::new(Config::new(0, BUDGETS), quantum());
    let later = scheduler
        .schedule_delivery(TaskId(9), 5, Wait::Internal(0))
        .unwrap();
    let now = scheduler
        .schedule_delivery(TaskId(9), 0, Wait::Internal(0))
        .unwrap();
    assert_eq!(
        scheduler.turn(|_, _| panic!("delivery first")),
        Ok(Turn::Delivered(vec![now]))
    );
    scheduler
        .turn(|_, world| {
            assert_eq!(world.now(), 0);
            Ok(Instruction::Block(Wait::Internal(0)))
        })
        .unwrap();
    assert_eq!(
        scheduler.turn(|_, _| panic!("not runnable")),
        Ok(Turn::Delivered(vec![later]))
    );
    assert_eq!(scheduler.world().now(), 5);
}

#[test]
fn operation_ends_the_turn_before_the_next_instruction() {
    let mut scheduler = Scheduler::new(
        Config::new(
            0,
            Budgets {
                events: 1,
                ..BUDGETS
            },
        ),
        quantum(),
    );
    let mut instructions = [Instruction::Continue, Instruction::Operation].into_iter();
    assert!(matches!(
        scheduler.turn(|_, _| Ok(instructions.next().expect("operation ends the turn"))),
        Ok(Turn::Ran {
            boundary: Boundary::Operation,
            ..
        })
    ));
    assert_eq!(instructions.next(), None);
    assert_eq!(
        scheduler.turn(|_, _| panic!("unadmitted dispatch")),
        Err(Stop::Inconclusive(Limit::Events { permitted: 1 }))
    );
    assert_eq!(scheduler.choices().len(), 1);
}

#[test]
fn quantum_and_budget_exhaustion_stop_at_repeatable_boundaries() {
    let run = || {
        let mut scheduler =
            Scheduler::new(Config::new(0, Budgets { fuel: 5, ..BUDGETS }), quantum());
        let mut evaluated = 0;
        let mut step = |_: &Task, _: &World| {
            evaluated += 1;
            Ok(Instruction::Continue)
        };
        assert!(matches!(
            scheduler.turn(&mut step),
            Ok(Turn::Ran {
                boundary: Boundary::QuantumExpired,
                ..
            })
        ));
        let exhausted = Err(Stop::Inconclusive(Limit::Fuel { permitted: 5 }));
        assert_eq!(scheduler.turn(&mut step), exhausted);
        assert_eq!(scheduler.turn(&mut step), exhausted);
        assert_eq!(evaluated, 5);
        scheduler.choices().to_vec()
    };
    assert_eq!(run(), run());

    let mut scheduler = Scheduler::new(
        Config::new(
            0,
            Budgets {
                events: 4,
                ..BUDGETS
            },
        ),
        quantum(),
    );
    scheduler.turn(|_, _| Ok(Instruction::Sleep(5))).unwrap();
    scheduler
        .schedule_delivery(TaskId(1), 5, Wait::Internal(0))
        .unwrap();
    assert_eq!(
        scheduler.turn(|_, _| panic!("batch must be admitted first")),
        Err(Stop::Inconclusive(Limit::Events { permitted: 4 }))
    );
    assert_eq!(scheduler.world().now(), 0);
    assert_eq!(scheduler.choices().len(), 1);

    let mut scheduler = Scheduler::new(Config::new(0, BUDGETS), quantum());
    scheduler.turn(|_, _| Ok(Instruction::Sleep(11))).unwrap();
    assert_eq!(
        scheduler.turn(|_, _| panic!("beyond horizon")),
        Err(Stop::Inconclusive(Limit::Horizon {
            next: 11,
            permitted: 10
        }))
    );
    assert_eq!(scheduler.world().now(), 0);
}

/// Two children that yield twice each beside their owner.
fn yielding(mut scheduler: Scheduler) -> Result<Vec<Choice>, Stop> {
    let mut turns = [0; 3];
    loop {
        let turn = scheduler.turn(|task, _| {
            let turn = &mut turns[task.id.0 as usize];
            *turn += 1;
            Ok(match (task.id, *turn) {
                (TaskId::ROOT, 1 | 2) => Instruction::Spawn,
                (_, 3) => Instruction::Complete,
                _ => Instruction::Yield,
            })
        })?;
        if turn == Turn::Complete {
            return Ok(scheduler.choices().to_vec());
        }
    }
}

#[test]
fn a_prefix_continues_with_the_first_runnable_path() {
    let config = || Config::new(11, BUDGETS);
    let seeded = yielding(Scheduler::new(config(), quantum())).unwrap();
    assert_eq!(seeded.len(), 9);
    for length in 0..=seeded.len() {
        let prefix = seeded[..length].to_vec();
        let run = yielding(Scheduler::replay_prefix(
            config(),
            quantum(),
            prefix.clone(),
        ))
        .unwrap();
        assert_eq!(run[..length], prefix);
        assert!(run[length..].iter().all(|c| c.chosen == c.runnable[0]));
        let replay = Scheduler::replay(Config::new(99, BUDGETS), quantum(), run.clone());
        assert_eq!(yielding(replay), Ok(run));
    }
}

#[test]
fn a_prefix_rejects_choices_that_the_run_does_not_offer() {
    let run = |prefix| {
        let scheduler = Scheduler::replay_prefix(Config::new(11, BUDGETS), quantum(), prefix);
        let Err(Stop::Failed(error)) = yielding(scheduler) else {
            panic!("expected a divergence");
        };
        error.message
    };
    let full = yielding(Scheduler::replay_prefix(
        Config::new(11, BUDGETS),
        quantum(),
        Vec::new(),
    ))
    .unwrap();
    let mut absent = full[..2].to_vec();
    // The second child, which the owner has not spawned yet.
    absent[1].chosen = full[2].runnable[2].clone();
    assert_eq!(
        run(absent),
        "scheduler replay diverged at choice 1: recorded choice is not runnable"
    );
    let mut different = full[..2].to_vec();
    different[1].runnable.pop();
    assert!(run(different).starts_with("scheduler replay diverged at choice 1: expected runnable"));
    let mut long = full.clone();
    long.push(full[0].clone());
    assert_eq!(
        run(long),
        "scheduler replay diverged at choice 9: quiescence with unused choices"
    );
}
