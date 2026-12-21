use std::path::PathBuf;
use tessera::{
    ExecutionFailure, FailureClass,
    modules::{
        Capability, EffectBindings, EffectGrants, EffectProvider, Instant, Project, ProviderError,
        Timestamp, VirtualClock, VirtualProvider,
    },
    simulation::{
        self, Budgets, Config, Operation, ProviderVersion, SleepRequest, Stop, TaskId, Timer,
        World, scheduler::SpawnPath,
    },
};

fn fixture(name: &str) -> tessera::modules::Linked {
    Project::load(PathBuf::from("tests/fixtures/tasks").join(name))
        .unwrap()
        .link()
        .unwrap()
}

fn config(seed: u64) -> Config {
    let mut config = Config::new(
        seed,
        Budgets {
            fuel: 1_000,
            events: 100,
            horizon: 20,
        },
    );
    config.providers.extend([
        ProviderVersion::VirtualMonotonicV1,
        ProviderVersion::StdoutV1,
    ]);
    config
}

fn sequential_fixture(name: &str, entry: &str) -> tessera::modules::Linked {
    let source = std::fs::read_to_string(PathBuf::from("tests/fixtures/tasks").join(name)).unwrap();
    let (prefix, _) = source.rsplit_once("\nmain(").unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("main.tes");
    std::fs::write(&path, format!("{prefix}\n{entry}\n")).unwrap();
    Project::load(path).unwrap().link().unwrap()
}

#[test]
fn nested_concurrent_map_limits_active_children_and_replays_out_of_order_completion() {
    let linked = fixture("concurrent-map.tes");
    let plan = simulation::compile(&linked).unwrap();
    let grants = EffectGrants::default().timer().stdout();
    let run = |world: &mut World, inspect| {
        world.run(&plan, "[[6,2,1]]", inspect, &grants, &grants, &grants)
    };
    let mut world = World::new(config(11));
    let inspected = run(&mut world, true).unwrap().0;
    assert!(
        inspected.ends_with("⟨result: ([60, 20, 10], \"right\")⟩"),
        "{inspected}"
    );
    assert!(
        inspected.contains("task frame (child scope wait)"),
        "{inspected}"
    );
    let output = world.stdout();
    assert_eq!(
        output
            .lines()
            .filter(|line| line.starts_with("start"))
            .count(),
        3
    );
    assert!(
        output.find("done 2").unwrap() < output.find("start 1").unwrap(),
        "{output}"
    );
    assert!(
        output.find("done 1").unwrap() < output.find("done 6").unwrap(),
        "{output}"
    );
    assert_eq!(world.now(), 6);
    let mut replay = World::new_replay(config(99), world.task_choices().to_vec());
    assert_eq!(run(&mut replay, true).unwrap().0, inspected);
    assert_eq!(replay.transitions(), world.transitions());
}

#[test]
fn group_deadline_cancels_nested_children_and_releases_their_resources() {
    let linked = fixture("concurrent-deadline.tes");
    let plan = simulation::compile(&linked).unwrap();
    let mut config = config(4);
    config.providers.insert(ProviderVersion::ReadFilesV1);
    config.files.insert("input".into(), "abc".into());
    let mut world = World::new(config);
    let grants = EffectGrants::default()
        .timer()
        .monotonic_clock()
        .stdout()
        .read("input");
    let (value, _) = world
        .run(&plan, "", false, &grants, &grants, &grants)
        .unwrap();
    assert_eq!(value, "⟨result: None⟩");
    assert_eq!(world.now(), 5);
    assert_eq!(world.released_files(), 1);
    assert_eq!(world.stdout(), "");
    assert!(world.advance_to_next_timer().unwrap().is_empty());
}

#[test]
fn cancelling_an_explicit_child_also_joins_its_nested_group() {
    let linked = sequential_fixture(
        "concurrent-deadline.tes",
        r#"run(unit) ←
  deadline ← clock.after(clock.monotonicNow(), clock.nanoseconds(5))
  child ← task.spawn(nested, ["fs.readFile", "io.stdout", "time.timer"])
  task.joinUntil(child, deadline).value

main() : () → Option Unit ← task.scope(run)"#,
    );
    let plan = simulation::compile(&linked).unwrap();
    let mut config = config(4);
    config.providers.insert(ProviderVersion::ReadFilesV1);
    config.files.insert("input".into(), "abc".into());
    let mut world = World::new(config);
    let grants = EffectGrants::default()
        .timer()
        .monotonic_clock()
        .stdout()
        .read("input");
    let (value, _) = world
        .run(&plan, "", false, &grants, &grants, &grants)
        .unwrap();
    assert_eq!(value, "⟨result: None⟩");
    assert_eq!(world.now(), 5);
    assert_eq!(world.released_files(), 1);
    assert_eq!(world.stdout(), "");
    assert!(world.advance_to_next_timer().unwrap().is_empty());
}

#[test]
fn checked_failure_cancels_siblings_and_does_not_start_more_map_items() {
    let linked = fixture("concurrent-failure.tes");
    let plan = simulation::compile(&linked).unwrap();
    let grants = EffectGrants::default().timer().stdout();
    let run = |world: &mut World| world.run(&plan, "[[6,2,1]]", false, &grants, &grants, &grants);
    let mut world = World::new(config(11));
    let Err(Stop::Failed(failure)) = run(&mut world) else {
        panic!("expected checked child failure");
    };
    assert_eq!(failure.class, FailureClass::Arithmetic);
    assert!(failure.message.contains("task root/1"), "{failure}");
    assert!(failure.declaration.is_some());
    assert!(!world.stdout().contains("start 1"), "{}", world.stdout());
    assert_eq!(world.now(), 2);
    assert!(world.advance_to_next_timer().unwrap().is_empty());
    let mut replay = World::new_replay(config(99), world.task_choices().to_vec());
    assert_eq!(run(&mut replay), Err(Stop::Failed(failure)));
    assert_eq!(replay.transitions(), world.transitions());
}

#[test]
fn nested_map_sleeps_keep_iteration_state_without_replaying_callback_prefixes() {
    let linked = fixture("resumable-map.tes");
    let direct = sequential_fixture(
        "resumable-map.tes",
        "main() : () → Option (Seq Int) ← Some(worker(()))",
    );
    let plan = direct.ordered_plan().unwrap().unwrap();
    let grants = EffectGrants::default().timer().stdout();
    let mut sequential =
        VirtualProvider::default().with_clock(VirtualClock::new(Timestamp::from_unix_nanos(0)));
    let expected = plan
        .reference(
            "",
            false,
            &mut EffectBindings::new(&mut sequential, &grants, &grants, &grants),
        )
        .unwrap();
    assert_eq!(expected.0, "⟨result: Some([11, 12])⟩");
    assert_eq!(
        sequential.stdout(),
        "before 1\nafter 1\nbefore 2\nafter 2\n"
    );

    let simulated = simulation::compile(&linked).unwrap();
    let run =
        |world: &mut World, inspect| world.run(&simulated, "", inspect, &grants, &grants, &grants);
    let mut world = World::new(config(11));
    assert_eq!(run(&mut world, false), Ok(expected.clone()));
    assert_eq!(world.stdout(), sequential.stdout());
    assert_eq!(world.now(), 10);
    let mut replay = World::new_replay(config(99), world.task_choices().to_vec());
    assert_eq!(run(&mut replay, false), Ok(expected));
    assert_eq!(replay.transitions(), world.transitions());

    let inspected = run(&mut World::new(config(11)), true).unwrap().0;
    let frames: Vec<_> = inspected
        .lines()
        .filter(|line| line.contains("task frame (timer wait)"))
        .collect();
    assert_eq!(frames.len(), 2, "{inspected}");
    assert!(frames[0].contains(": Vec Int 2"), "{inspected}");
    assert!(!frames[1].contains(": Vec Int 2"), "{inspected}");
    assert!(
        frames.iter().all(|line| line.contains(": Int")),
        "{inspected}"
    );
    assert!(
        frames.iter().all(|line| !line.contains(": String")),
        "{inspected}"
    );
}

#[test]
fn a_nested_receive_retries_only_the_blocked_operation() {
    let linked = fixture("resumable-receive.tes");
    let plan = simulation::compile(&linked).unwrap();
    let mut world = World::new(config(22));
    let grants = EffectGrants::default().stdout();
    let (output, _) = world
        .run(&plan, "", false, &grants, &grants, &grants)
        .unwrap();
    assert_eq!(output, "⟨result: Some(27)⟩");
    assert_eq!(world.stdout(), "receiving\nsending\n");
}

#[test]
fn an_err_after_resuming_try_fold_stays_in_the_result_channel() {
    let linked = fixture("resumable-result.tes");
    let plan = simulation::compile(&linked).unwrap();
    let mut world = World::new(config(9));
    let grants = EffectGrants::default().stdout().timer();
    let (output, _) = world
        .run(&plan, "", false, &grants, &grants, &grants)
        .unwrap();
    assert_eq!(output, "⟨result: Some(Err(\"stop\"))⟩");
    assert_eq!(world.stdout(), "checking 1\nchecking 2\n");
    assert_eq!(world.now(), 10);
}

#[test]
fn segmented_callbacks_keep_loop_progress_and_origin_witnesses_after_sleep() {
    let linked = fixture("resumable-segments.tes");
    let sequential_linked = sequential_fixture(
        "resumable-segments.tes",
        "main(histories) : Seq (Seq Int) → Option (Seq Int, Seq Int, Seq Int) ← Some(work(histories, ()))",
    );
    let direct = sequential_linked.ordered_plan().unwrap().unwrap();
    let simulated = simulation::compile(&linked).unwrap();
    let grants = EffectGrants::default().stdout().timer();
    let trace = concat!(
        "fuel 0\nmeasure 0\n",
        "fuel 2\nfuel 1\nmeasure 2\nmeasure 1\nmeasure 0\n",
        "fuel 1\nfuel 0\nmeasure 1\nmeasure 0\n",
    );
    for (histories, output, stdout, elapsed) in [
        (
            "[[],[0,2],[],[1],[]]",
            "⟨result: Some(([0, 0, 2, 2, 3, 3], [10, 10, 11], [10, 10, 10, 11, 10]))⟩",
            format!("{trace}{trace}masked\n"),
            23,
        ),
        (
            "[[],[]]",
            "⟨result: Some(([0, 0, 0], [], [10, 10]))⟩",
            "masked\n".into(),
            1,
        ),
        ("[]", "⟨result: Some(([0], [], []))⟩", "masked\n".into(), 1),
    ] {
        let mut sequential =
            VirtualProvider::default().with_clock(VirtualClock::new(Timestamp::from_unix_nanos(0)));
        let expected = direct
            .reference(
                &format!("[{histories}]"),
                false,
                &mut EffectBindings::new(&mut sequential, &grants, &grants, &grants),
            )
            .unwrap();
        assert_eq!(expected.0, output);
        assert_eq!(sequential.stdout(), stdout);

        let mut config = config(7);
        config.budgets.horizon = 30;
        let run = |world: &mut World| {
            world.run(
                &simulated,
                &format!("[{histories}]"),
                false,
                &grants,
                &grants,
                &grants,
            )
        };
        let mut world = World::new(config.clone());
        assert_eq!(run(&mut world), Ok(expected.clone()));
        assert_eq!(world.stdout(), stdout);
        assert_eq!(world.now(), elapsed);
        let mut replay = World::new_replay(config, world.task_choices().to_vec());
        assert_eq!(run(&mut replay), Ok(expected));
        assert_eq!(replay.transitions(), world.transitions());
    }
}

#[test]
fn resumed_non_decreasing_measure_fails_before_the_next_segment_item() {
    let linked = fixture("resumable-decreasing-failure.tes");
    let direct = linked.ordered_plan().unwrap().unwrap();
    let simulated = simulation::compile(&linked).unwrap();
    let input = "[[[],[0,2,3]]]";
    let grants = EffectGrants::default().stdout().timer();
    let mut sequential =
        VirtualProvider::default().with_clock(VirtualClock::new(Timestamp::from_unix_nanos(0)));
    let expected = direct
        .reference(
            input,
            false,
            &mut EffectBindings::new(&mut sequential, &grants, &grants, &grants),
        )
        .unwrap_err();
    assert_eq!(expected.class, FailureClass::Precondition);
    assert_eq!(expected.operation.as_deref(), Some("loopDecreasing"));
    assert!(
        expected
            .message
            .contains("loop measure must decrease and remain nonnegative: 2 → 2")
    );
    let mut world = World::new(config(7));
    assert_eq!(
        world.run(&simulated, input, false, &grants, &grants, &grants),
        Err(Stop::Failed(expected))
    );
    assert_eq!(world.stdout(), sequential.stdout());
    assert_eq!(world.stdout(), "measure 0\nmeasure 2\n");
    assert_eq!(world.now(), 2);
}

#[test]
fn tenant_scope_validates_once_before_parking_and_keeps_its_witness() {
    #[derive(Default)]
    struct Registry {
        calls: Vec<String>,
        timer: Option<Timer>,
    }

    impl EffectProvider for Registry {
        fn supports(&self, capability: Capability) -> bool {
            matches!(capability, Capability::TenantRestore | Capability::Timer)
        }

        fn schedules_tasks(&self) -> bool {
            true
        }

        fn choose_task(&mut self, runnable: Vec<SpawnPath>) -> Result<usize, ExecutionFailure> {
            assert_eq!(runnable.len(), 1);
            Ok(0)
        }

        fn validate_tenant(&mut self, id: &str) -> Result<(), ProviderError> {
            assert!(self.timer.is_none());
            self.calls.push(id.into());
            Ok(())
        }

        fn schedule_task_timer(&mut self, _: SleepRequest) -> Result<Timer, ProviderError> {
            let timer = Timer {
                tick: 1,
                source: 0,
                ordinal: 0,
                task: TaskId::ROOT,
            };
            assert!(self.timer.replace(timer).is_none());
            Ok(timer)
        }

        fn admit_task_timers(
            &mut self,
            advance: bool,
            _: Option<&Instant>,
        ) -> Result<Vec<Timer>, ExecutionFailure> {
            Ok(if advance {
                self.timer.take().into_iter().collect()
            } else {
                Vec::new()
            })
        }
    }

    let linked = fixture("resumable-tenant.tes");
    let plan = linked.ordered_plan().unwrap().unwrap();
    let grants = EffectGrants::default().timer().restore_tenant("acme");
    let mut provider = Registry::default();
    let result = plan
        .run_entry(
            "",
            false,
            &mut EffectBindings::new(&mut provider, &grants, &grants, &grants),
        )
        .unwrap();
    assert_eq!(result.0, r#"⟨result: Some(Ok("acme"))⟩"#);
    assert_eq!(provider.calls, ["acme"]);
    assert!(provider.timer.is_none());
}

#[test]
fn cancellation_drops_the_nested_frame_and_releases_its_owned_file_once() {
    let linked = fixture("resumable-cancel.tes");
    let plan = simulation::compile(&linked).unwrap();
    let mut config = config(7);
    config.providers.insert(ProviderVersion::ReadFilesV1);
    config.files.insert("input".into(), "abc".into());
    let mut world = World::new(config);
    let grants = EffectGrants::default()
        .timer()
        .monotonic_clock()
        .stdout()
        .read("input");
    let (output, _) = world
        .run(&plan, "", true, &grants, &grants, &grants)
        .unwrap();
    assert!(
        output.ends_with("⟨result: ⟨value: None ∥ timedOut: true ∥ tied: false⟩⟩"),
        "{output}"
    );
    assert!(
        output
            .lines()
            .any(|line| line.contains("task frame (timer wait)") && line.contains(": OwnedFile")),
        "{output}"
    );
    assert_eq!(world.released_files(), 1);
    assert!(world.stdout().is_empty());
    assert_eq!(world.now(), 5);
    assert!(world.advance_to_next_timer().unwrap().is_empty());
    assert!(
        world
            .transitions()
            .iter()
            .any(|event| event.operation == Operation::OpenFile("input".into()))
    );
    assert!(
        !world
            .transitions()
            .iter()
            .any(|event| event.operation == Operation::ReadFile)
    );
}

#[test]
fn failure_after_nested_sleep_matches_sequential_failure_and_stops_the_map() {
    let linked = fixture("resumable-failure.tes");
    let plan = linked.ordered_plan().unwrap().unwrap();
    let grants = EffectGrants::default().timer().stdout();
    let mut sequential =
        VirtualProvider::default().with_clock(VirtualClock::new(Timestamp::from_unix_nanos(0)));
    let expected = plan
        .reference(
            "",
            false,
            &mut EffectBindings::new(&mut sequential, &grants, &grants, &grants),
        )
        .unwrap_err();
    assert_eq!(expected.class, FailureClass::Arithmetic);
    assert!(expected.declaration.is_some());
    assert!(expected.call.is_some());
    let plan = simulation::compile(&linked).unwrap();
    let mut world = World::new(config(7));
    assert_eq!(
        world.run(&plan, "", false, &grants, &grants, &grants),
        Err(Stop::Failed(expected))
    );
    assert_eq!(world.stdout(), sequential.stdout());
    assert_eq!(world.stdout(), "before 9223372036854775807\n");
    assert_eq!(world.now(), 5);
}
