use std::num::NonZeroUsize;

use tessera::{
    FailureClass,
    modules::{EffectGrants, Project},
    simulation::{
        self, Budgets, Config, Limit, Operation, OperationOutcome, ProviderVersion,
        ReplacementFault, Stop, TaskId, World,
        files_v2::{AtomicRename, Crash, CrashInjection, CrashPoint},
        scheduler::{Choice, SpawnPath},
    },
};

const BUDGETS: Budgets = Budgets {
    fuel: 1_000,
    events: 100,
    horizon: 0,
};

fn files(seed: u64, budgets: Budgets) -> Config {
    let mut config = Config::new(seed, budgets);
    config.providers.insert(ProviderVersion::ReadFilesV1);
    config.files.insert("outer".into(), "α".into());
    config.files.insert("inner".into(), "β".into());
    config
}

#[test]
fn real_fifo_uses_deterministic_runnable_choices_and_child_effect_ids() {
    let linked = Project::load("tests/fixtures/tasks/fifo.tes")
        .unwrap()
        .link()
        .unwrap();
    let plan = simulation::compile(&linked).unwrap();
    let config = |seed| {
        let mut config = Config::new(seed, BUDGETS);
        config.providers.insert(ProviderVersion::StdoutV1);
        config
    };
    let grant = EffectGrants::default().stdout();
    let run = |world: &mut World| world.run(&plan, "", false, &grant, &grant, &grant);
    let mut world = World::new(config(19));
    let output = run(&mut world).unwrap();
    assert!(
        output
            .0
            .ends_with("Some(⟨first: Some(\"A\") ∥ second: Some(\"B\") ∥ end: None⟩)⟩"),
        "{output:?}"
    );
    assert_eq!(world.stdout().lines().count(), 3);
    let choice = world.task_choices().first().unwrap();
    assert_eq!(
        choice
            .runnable
            .iter()
            .map(|path| path.ordinals())
            .collect::<Vec<_>>(),
        [&[0], &[1]]
    );
    assert!(
        world
            .transitions()
            .iter()
            .all(|event| event.task != TaskId::ROOT)
    );
    assert_ne!(
        world.task_id(&choice.runnable[0]),
        world.task_id(&choice.runnable[1])
    );
    for mut replay in [
        World::new(config(19)),
        World::new_replay(config(99), world.task_choices().to_vec()),
    ] {
        assert_eq!(run(&mut replay).unwrap(), output);
        assert_eq!(replay.task_choices(), world.task_choices());
        assert_eq!(replay.transitions(), world.transitions());
        assert_eq!(replay.stdout(), world.stdout());
    }
    let mut corrupt = world.task_choices().to_vec();
    corrupt[0].runnable.retain(|path| path == &choice.chosen);
    let mut replay = World::new_replay(config(99), corrupt);
    let Err(Stop::Failed(error)) = run(&mut replay) else {
        panic!("expected runnable-set divergence");
    };
    assert!(
        error
            .message
            .contains("scheduler replay diverged at choice 0"),
        "{error}"
    );
    assert!(replay.transitions().is_empty());
}

#[test]
fn cancelled_receiver_releases_queued_file_and_sender_reads_returned_handle() {
    let linked = Project::load("tests/fixtures/simulation/task-file-handoff.tes")
        .unwrap()
        .link()
        .unwrap();
    let plan = simulation::compile(&linked).unwrap();
    let grant = EffectGrants::default().read("outer").read("inner");
    let run = |world: &mut World| world.run(&plan, "", false, &grant, &grant, &grant);
    let mut missing = files(7, BUDGETS);
    missing.providers.clear();
    let mut missing = World::new(missing);
    let Err(Stop::Failed(error)) = run(&mut missing) else {
        panic!("expected preflight to reject unmodeled file operations");
    };
    assert_eq!(error.class, FailureClass::MissingProvider);
    assert!(missing.task_choices().is_empty());

    let mut world = World::new(files(7, BUDGETS));
    let output = run(&mut world).unwrap();
    assert_eq!(output.0, "⟨result: Some(Ok(1))⟩");
    assert_eq!(world.released_files(), 2);
    assert_eq!(
        world
            .transitions()
            .iter()
            .map(|event| &event.operation)
            .collect::<Vec<_>>(),
        [
            &Operation::OpenFile("outer".into()),
            &Operation::OpenFile("inner".into()),
            &Operation::ReadFile
        ]
    );
    let mut replay = World::new_replay(files(91, BUDGETS), world.task_choices().to_vec());
    assert_eq!(run(&mut replay).unwrap(), output);
    assert_eq!(replay.transitions(), world.transitions());
    assert_eq!(replay.released_files(), 2);

    // Stop just after both opens. Even though no more dispatch can be
    // admitted, owned and queued files must still be explicitly released.
    let events = world.transitions()[1].event;
    let mut exhausted = World::new(files(7, Budgets { events, ..BUDGETS }));
    assert_eq!(
        run(&mut exhausted),
        Err(Stop::Inconclusive(Limit::Events { permitted: events }))
    );
    assert_eq!(exhausted.released_files(), 2);
}

#[test]
fn real_channel_deadlock_is_a_failure_and_preserves_replay_choices() {
    let linked = Project::load("tests/fixtures/simulation/task-deadlock.tes")
        .unwrap()
        .link()
        .unwrap();
    let plan = simulation::compile(&linked).unwrap();
    let grant = EffectGrants::default();
    let run = |world: &mut World| world.run(&plan, "", false, &grant, &grant, &grant);
    let mut world = World::new(Config::new(7, BUDGETS));
    let Err(Stop::Failed(error)) = run(&mut world) else {
        panic!("expected a checked task deadlock");
    };
    assert_eq!(error.class, FailureClass::Diagnostic);
    assert!(error.message.contains("no runnable tasks"), "{error}");
    let mut replay = World::new_replay(Config::new(91, BUDGETS), world.task_choices().to_vec());
    assert_eq!(run(&mut replay), Err(Stop::Failed(error)));
    assert_eq!(replay.task_choices(), world.task_choices());
    let mut extra = world.task_choices().to_vec();
    extra.push(extra.last().unwrap().clone());
    let Err(Stop::Failed(error)) = run(&mut World::new_replay(Config::new(91, BUDGETS), extra))
    else {
        panic!("expected an unused replay choice at deadlock");
    };
    assert_eq!(error.operation.as_deref(), Some("simulation.scheduler"));
    assert!(error.message.contains("quiescence with unused choices"));
}

#[test]
fn child_sleeps_and_owner_deadlines_share_one_replayable_monotonic_clock() {
    let linked = Project::load("tests/fixtures/simulation/task-deadlines.tes")
        .unwrap()
        .link()
        .unwrap();
    let plan = simulation::compile(&linked).unwrap();
    let config = |seed, horizon| {
        let mut config = Config::new(seed, Budgets { horizon, ..BUDGETS });
        config.providers.insert(ProviderVersion::VirtualMonotonicV1);
        config.epoch = -500;
        config
    };
    let grant = EffectGrants::default().monotonic_clock().timer();
    let run = |world: &mut World| world.run(&plan, "", false, &grant, &grant, &grant);
    let mut world = World::new(config(27, 10));
    let output = run(&mut world).unwrap();
    assert_eq!(
        output.0,
        "⟨result: ⟨hit: ⟨value: Some(5) ∥ timedOut: false ∥ tied: true⟩ ∥ missed: ⟨value: None ∥ timedOut: true ∥ tied: false⟩ ∥ late: Some(10) ∥ elapsed: 10⟩⟩"
    );
    assert_eq!(world.now(), 10);
    assert_eq!(world.wall_now(), -490);
    assert!(world.task_choices().iter().any(|choice| choice.tick == 5));
    assert!(world.task_choices().iter().any(|choice| choice.tick == 10));
    let mut replay = World::new_replay(config(37, 10), world.task_choices().to_vec());
    assert_eq!(run(&mut replay), Ok(output));
    assert_eq!(replay.transitions(), world.transitions());
    let mut limited = World::new(config(27, 8));
    assert_eq!(
        run(&mut limited),
        Err(Stop::Inconclusive(Limit::Horizon {
            next: 10,
            permitted: 8
        }))
    );
    assert_eq!(limited.now(), 7);
}

#[test]
fn join_timeout_removes_the_losing_child_timer() {
    let linked = Project::load("tests/fixtures/simulation/task-deadline-cancel.tes")
        .unwrap()
        .link()
        .unwrap();
    let plan = simulation::compile(&linked).unwrap();
    let mut config = Config::new(
        0,
        Budgets {
            horizon: 5,
            ..BUDGETS
        },
    );
    config.providers.extend([
        ProviderVersion::VirtualMonotonicV1,
        ProviderVersion::StdoutV1,
    ]);
    let mut world = World::new(config);
    let grant = EffectGrants::default().monotonic_clock().timer().stdout();
    let (output, _) = world.run(&plan, "", false, &grant, &grant, &grant).unwrap();
    assert_eq!(
        output,
        "⟨result: ⟨value: None ∥ timedOut: true ∥ tied: false⟩⟩"
    );
    assert!(world.stdout().is_empty());
    assert_eq!(world.now(), 5);
    assert!(world.advance_to_next_timer().unwrap().is_empty());
}

#[test]
fn files_v2_replacement_and_recovery_keep_child_and_process_effect_ids_distinct() {
    let linked = Project::load("tests/fixtures/simulation/task-replacement.tes")
        .unwrap()
        .link()
        .unwrap();
    let plan = simulation::compile(&linked).unwrap();
    let mut config = Config::new(
        7,
        Budgets {
            events: 200,
            horizon: 100,
            ..BUDGETS
        },
    );
    config.providers.extend([
        ProviderVersion::FilesV2,
        ProviderVersion::ProcessV1,
        ProviderVersion::ReadFilesV1,
        ProviderVersion::VirtualMonotonicV1,
    ]);
    config.atomic_rename = AtomicRename::PersistsOnDirectorySync;
    config.files.insert("source".into(), "abc".into());
    config.files.insert("checkpoint".into(), "old".into());
    let mut world = World::new(config);
    let grant = EffectGrants::default()
        .read("source")
        .write("checkpoint")
        .timer()
        .stdout();
    let run = |world: &mut World, raw| world.run(&plan, raw, false, &grant, &grant, &grant);
    assert_eq!(
        run(&mut world, "[[65]]").unwrap().0,
        "⟨result: Some(Ok(()))⟩"
    );
    let root = SpawnPath::default();
    let child = world.task_choices()[0].chosen.clone();
    let initial_child = world.task_id(&child).unwrap();
    assert_ne!(initial_child, TaskId::ROOT);
    assert_eq!(world.task_id(&root), Some(TaskId::ROOT));
    assert_eq!(world.transitions()[0].operation, Operation::Stdout);
    assert_eq!(world.transitions()[0].task, TaskId::ROOT);
    assert!(
        world.transitions()[1..]
            .iter()
            .all(|transition| transition.task == initial_child)
    );
    assert_eq!(
        world.transitions().last().unwrap().operation,
        Operation::ReplaceFileAtomic("checkpoint".into())
    );
    assert_eq!(
        world.durable_file_bytes("checkpoint"),
        Some(b"A".as_slice())
    );

    let crash = CrashInjection {
        crash: Crash::Restart,
        point: CrashPoint::AfterRename,
    };
    world
        .arm_replacement_faults([ReplacementFault {
            task: initial_child,
            destination: "checkpoint".into(),
            occurrence: NonZeroUsize::MIN,
            writes: vec![],
            crash: Some(crash),
            fail_directory_sync: false,
        }])
        .unwrap();
    world.schedule_timer(123, 30).unwrap();
    assert_eq!(run(&mut world, "[[66]]"), Err(Stop::Crashed(crash)));
    let transitions = world.transitions();
    let replacement = &transitions[transitions.len() - 2];
    assert_eq!(replacement.task, initial_child);
    assert_eq!(replacement.outcome, OperationOutcome::Crashed(crash));
    let restart = transitions.last().unwrap();
    assert_eq!(restart.operation, Operation::Restart);
    assert_eq!(restart.task, TaskId(1));
    assert_eq!(world.task_id(&root), Some(TaskId(1)));
    assert_eq!(world.task_id(&child), None);
    assert_eq!(world.released_files(), 2);
    assert!(world.advance_to_next_timer().unwrap().is_empty());
    assert_eq!(world.schedule_timer(123, 30).unwrap().ordinal, 0);
    assert_eq!(world.file_bytes("checkpoint"), Some(b"B".as_slice()));
    assert_eq!(
        world.durable_file_bytes("checkpoint"),
        Some(b"A".as_slice())
    );

    let previous_transitions = world.transitions().len();
    assert_eq!(
        run(&mut world, "[[67]]").unwrap().0,
        "⟨result: Some(Ok(()))⟩"
    );
    let next_child = world.task_id(&child).unwrap();
    assert_ne!(next_child, initial_child);
    assert_ne!(next_child, TaskId(1));
    assert_eq!(world.transitions()[previous_transitions].task, TaskId(1));
    assert_eq!(world.transitions().last().unwrap().task, next_child);
    assert_eq!(
        world.durable_file_bytes("checkpoint"),
        Some(b"C".as_slice())
    );
}

#[test]
fn every_prefix_of_a_program_run_continues_and_replays() {
    let linked = Project::load("tests/fixtures/tasks/fifo.tes")
        .unwrap()
        .link()
        .unwrap();
    let plan = simulation::compile(&linked).unwrap();
    let config = |seed| {
        let mut config = Config::new(seed, BUDGETS);
        config.providers.insert(ProviderVersion::StdoutV1);
        config
    };
    let grant = EffectGrants::default().stdout();
    let run = |world: &mut World| world.run(&plan, "", false, &grant, &grant, &grant);
    let mut seeded = World::new(config(19));
    run(&mut seeded).unwrap();
    let recorded = seeded.task_choices();

    // Every prefix, and each one with its last choice changed.
    let mut prefixes = vec![Vec::new()];
    let mut changed = 0;
    for (position, choice) in recorded.iter().enumerate() {
        for path in &choice.runnable {
            let mut prefix = recorded[..=position].to_vec();
            prefix[position].chosen = path.clone();
            changed += usize::from(*path != choice.chosen);
            prefixes.push(prefix);
        }
    }
    assert!(changed > 0);
    for prefix in prefixes {
        let mut world = World::new_prefix(config(3), prefix.clone());
        let output = run(&mut world).unwrap();
        let choices = world.task_choices();
        assert_eq!(choices[..prefix.len()], prefix);
        assert!(
            choices[prefix.len()..]
                .iter()
                .all(|choice| choice.chosen == choice.runnable[0])
        );
        let mut replay = World::new_replay(config(99), choices.to_vec());
        assert_eq!(run(&mut replay).unwrap(), output);
        assert_eq!(replay.task_choices(), choices);
        assert_eq!(replay.transitions(), world.transitions());
    }
}

#[test]
fn a_program_without_tasks_accepts_only_an_empty_prefix() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("main.tes");
    std::fs::write(&path, "main() : () → Int ← 1\n").unwrap();
    let linked = Project::load(&path).unwrap().link().unwrap();
    let plan = simulation::compile(&linked).unwrap();
    let grant = EffectGrants::default();
    let run = |prefix| {
        let mut world = World::new_prefix(Config::new(1, BUDGETS), prefix);
        let result = world.run(&plan, "", false, &grant, &grant, &grant);
        assert!(world.task_choices().is_empty());
        result
    };
    assert_eq!(run(Vec::new()).unwrap().0, "⟨result: 1⟩");
    let unused = Choice {
        index: 0,
        tick: 0,
        runnable: vec![SpawnPath::default()],
        chosen: SpawnPath::default(),
    };
    let Err(Stop::Failed(error)) = run(vec![unused]) else {
        panic!("expected an unused choice");
    };
    assert!(error.message.ends_with("quiescence with unused choices"));
}
