use std::{
    num::{NonZeroU32, NonZeroUsize},
    path::Path,
};
use tessera::{
    FailureClass,
    modules::{EffectGrants, IoError, Linked, Project},
    random::{Key, RandomError},
    simulation::{
        self, Budgets, ChoiceStream, Config, FaultRule, Limit, Operation, OperationOutcome,
        ProviderVersion, Stop, TaskId, World,
    },
};

const SECOND: i64 = 1_000_000_000;
const COPY: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/simulation/copy.tes"
);
const BUDGETS: Budgets = Budgets {
    fuel: 100,
    events: 100,
    horizon: 60 * SECOND as u64,
};

fn copy_with_models(budgets: Budgets) -> Config {
    let mut config = Config::new(11, budgets);
    config
        .providers
        .extend([ProviderVersion::TextFilesV1, ProviderVersion::StdoutV1]);
    config.files.insert("data".into(), "virtual λ".into());
    config
}

#[test]
fn unmodeled_time_effects_fail_preflight_even_in_an_untaken_branch() {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("main.tes");
    let grants = EffectGrants::default()
        .write("data")
        .monotonic_clock()
        .wall_clock()
        .timer();
    for (operation, effect) in [
        ("_ ← clock.monotonicNow()", "time.monotonic"),
        ("_ ← clock.wallNow()", "time.wall"),
        ("_ ← clock.sleep(clock.nanoseconds(0))", "time.timer"),
    ] {
        std::fs::write(
            &entry,
            format!(
                concat!(
                    "use std.fs (writeText)\nuse std.time as clock\n",
                    "readClock(unused) ←\n  {}\n  ()\n",
                    "main(enabled) : Bool → Unit ←\n",
                    "  _ ← writeText(\"data\", \"changed\")\n",
                    "  if enabled then readClock(enabled) else ()\n"
                ),
                operation
            ),
        )
        .unwrap();
        let linked = Project::load(entry.to_str().unwrap())
            .unwrap()
            .link()
            .unwrap();
        let plan = simulation::compile(&linked).unwrap();
        let mut world = World::new(copy_with_models(Budgets { fuel: 0, ..BUDGETS }));
        let Err(Stop::Failed(failure)) =
            world.run(&plan, "false", false, &grants, &grants, &grants)
        else {
            panic!("missing {effect} should fail before evaluating even one step");
        };
        assert_eq!(failure.class, FailureClass::MissingProvider);
        assert_eq!(failure.operation.as_deref(), Some(effect));
        assert_eq!(world.file("data"), Some("virtual λ"));
        assert_eq!(world.now(), 0);
    }
}

#[test]
fn virtual_rename_requires_both_grants_and_reserves_an_event_before_moving() {
    let linked = Project::load("tests/fixtures/provider-grants/rename.tes")
        .unwrap()
        .link()
        .unwrap();
    let plan = simulation::compile(&linked).unwrap();
    let grants = EffectGrants::default().write("data").write("copy");
    let source = EffectGrants::default().write("data");
    let raw = r#"["data","copy"]"#;
    let mut world = World::new(copy_with_models(Budgets {
        events: 1,
        ..BUDGETS
    }));
    assert!(
        world
            .run(&plan, raw, false, &grants, &grants, &source)
            .is_err()
    );
    assert_eq!(world.file("data"), Some("virtual λ"));
    world
        .run(&plan, raw, false, &grants, &grants, &grants)
        .unwrap();
    assert_eq!(world.file("copy"), Some("virtual λ"));
    let result = world.run(
        &plan,
        r#"["copy","data"]"#,
        false,
        &grants,
        &grants,
        &grants,
    );
    assert!(matches!(result, Err(Stop::Inconclusive(_))));
    assert_eq!(world.file("data"), None);
    assert_eq!(world.file("copy"), Some("virtual λ"));
}

#[test]
fn same_application_uses_only_explicit_world_state() {
    let linked = Project::load(COPY).unwrap().link().unwrap();
    let plan = simulation::compile(&linked).unwrap();
    let grants = EffectGrants::default()
        .read("data")
        .read(COPY)
        .write("copy")
        .stdout();
    let input = r#"[true,"data"]"#;
    let mut config = copy_with_models(BUDGETS);
    config.args.push("virtual argument".into());
    config
        .environment
        .insert("PATH".into(), "virtual path".into());
    let mut a = World::new(config);
    let mut b = World::new(copy_with_models(BUDGETS));
    assert_eq!(a.args(), &["virtual argument"]);
    assert_eq!(a.env("PATH"), Some("virtual path"));
    assert!(b.args().is_empty());
    assert_eq!(b.env("PATH"), None);

    let output = a
        .run(&plan, input, true, &grants, &grants, &grants)
        .unwrap();
    assert!(output.0.ends_with("⟨result: \"virtual λ\"⟩"), "{output:?}");
    assert_eq!(a.file("copy"), Some("virtual λ"));
    assert_eq!(a.stdout(), "virtual λ\n");
    assert_eq!(b.file("copy"), None);
    assert_eq!(b.stdout(), "");
    assert_eq!(b.now(), a.now());

    // The fixture exists on the host, and its exact key is granted, but
    // it is absent from the model. It must never be opened by the run.
    let input = serde_json::json!([true, COPY]).to_string();
    let Err(Stop::Failed(error)) = b.run(&plan, &input, false, &grants, &grants, &grants) else {
        panic!("expected a modeled missing-file failure");
    };
    assert_eq!(error.class, FailureClass::HostOperation);
    assert_eq!(error.message, "readText: NotFound");
    assert_eq!(b.file("copy"), None);
    assert_eq!(b.stdout(), "");
}

#[test]
fn missing_provider_preflights_skipped_branches_before_input_or_fuel() {
    let linked = Project::load(COPY).unwrap().link().unwrap();
    let plan = simulation::compile(&linked).unwrap();
    let grants = EffectGrants::default().stdout();
    let mut config = Config::new(0, Budgets { fuel: 0, ..BUDGETS });
    config.providers.insert(ProviderVersion::StdoutV1);
    let mut world = World::new(config);
    for input in [r#"[false,"ignored"]"#, "invalid input"] {
        let Err(Stop::Failed(error)) = world.run(&plan, input, false, &grants, &grants, &grants)
        else {
            panic!("expected missing provider before dispatch");
        };
        assert_eq!(error.class, FailureClass::MissingProvider);
        assert_eq!(error.operation.as_deref(), Some("fs.read"));
    }
    assert_eq!(world.stdout(), "");
}

#[test]
fn unsupported_and_unimplemented_entries_stop_at_setup() {
    let linked = Linked::standalone(Path::new("vector.tes"), "main(x) ← x → sum\n".into());
    let Err(error) = simulation::compile(&linked) else {
        panic!("expected simulation to reject an unsupported frontend");
    };
    assert_eq!(error.class, FailureClass::UnsupportedTarget);

    let dir = tempfile::tempdir().unwrap();
    let app = dir.path().join("app.tes");
    std::fs::write(
        &app,
        "foreignClock(x) ← ?\nmain(x) : Int → Int ← foreignClock(x)\n",
    )
    .unwrap();
    let project = Project::load(app.to_str().unwrap()).unwrap();
    let Err(error) = project.link_entry_with_failure(None, false) else {
        panic!("expected an unimplemented call to fail during linking");
    };
    assert_eq!(error.class, FailureClass::MissingImplementation);
}

#[test]
fn virtual_time_jumps_to_59_then_60_and_ignores_wall_corrections() {
    let mut config = Config::new(0, BUDGETS);
    config.epoch = 100 * SECOND;
    let mut world = World::new(config);
    let deadline = world.schedule_timer(2, 60 * SECOND).unwrap();
    let early = world.schedule_timer(1, 59 * SECOND).unwrap();
    let tied = world.schedule_timer(1, 60 * SECOND).unwrap();
    let same_source = world.schedule_timer(1, 60 * SECOND).unwrap();
    assert_eq!(world.wall_now(), i128::from(100 * SECOND));
    world.correct_wall(1_000 * SECOND).unwrap();
    assert!(!world.expired(deadline.tick));
    assert_eq!(world.advance_to_next_timer().unwrap(), [early]);
    assert_eq!(world.now(), 59 * SECOND as u64);
    assert_eq!(world.wall_now(), i128::from(1_059 * SECOND));
    assert!(!world.expired(deadline.tick));
    world.correct_wall(-100 * SECOND).unwrap();
    assert_eq!(
        world.advance_to_next_timer().unwrap(),
        [tied, same_source, deadline]
    );
    assert_eq!(world.now(), 60 * SECOND as u64);
    assert_eq!(world.wall_now(), i128::from(-99 * SECOND));
    assert!(world.expired(deadline.tick));
    assert!(world.advance_to_next_timer().unwrap().is_empty());
}

#[test]
fn time_limits_do_not_advance_or_partially_admit_timers() {
    let mut world = World::new(Config::new(
        0,
        Budgets {
            events: 3,
            ..BUDGETS
        },
    ));
    world.schedule_timer(1, SECOND).unwrap();
    world.schedule_timer(2, SECOND).unwrap();
    assert_eq!(
        world.advance_to_next_timer(),
        Err(Stop::Inconclusive(Limit::Events { permitted: 3 })),
    );
    assert_eq!(world.now(), 0);
    assert_eq!(
        world.correct_wall(1),
        Err(Stop::Inconclusive(Limit::Events { permitted: 3 })),
    );
    assert_eq!(world.wall_now(), 0);

    let mut world = World::new(Config::new(
        0,
        Budgets {
            horizon: 1,
            ..BUDGETS
        },
    ));
    let Err(Stop::Failed(error)) = world.schedule_timer(1, -1) else {
        panic!("expected negative delay to fail");
    };
    assert_eq!(error.class, FailureClass::Precondition);
    let immediate = world.schedule_timer(1, 0).unwrap();
    assert_eq!(immediate.ordinal, 0);
    assert_eq!(world.advance_to_next_timer().unwrap(), [immediate]);
    world.schedule_timer(1, 2).unwrap();
    assert_eq!(
        world.advance_to_next_timer(),
        Err(Stop::Inconclusive(Limit::Horizon {
            next: 2,
            permitted: 1
        })),
    );
    assert_eq!(world.now(), 0);
}

#[test]
fn entry_budgets_stop_before_dispatch_and_pure_work_consumes_fuel() {
    let linked = Project::load(COPY).unwrap().link().unwrap();
    let plan = simulation::compile(&linked).unwrap();
    let grants = EffectGrants::default().read("data").write("copy").stdout();
    let input = r#"[true,"data"]"#;
    let mut short = World::new(copy_with_models(Budgets {
        events: 2,
        ..BUDGETS
    }));
    assert_eq!(
        short.run(&plan, input, false, &grants, &grants, &grants),
        Err(Stop::Inconclusive(Limit::Events { permitted: 2 })),
    );
    assert_eq!(short.file("copy"), Some("virtual λ"));
    assert_eq!(short.stdout(), "");
    assert_eq!(short.transitions().len(), 2);
    let mut exact = World::new(copy_with_models(Budgets {
        events: 3,
        ..BUDGETS
    }));
    exact
        .run(&plan, input, true, &grants, &grants, &grants)
        .unwrap();
    assert_eq!(exact.stdout(), "virtual λ\n");

    let linked = Linked::standalone(
        Path::new("pure.tes"),
        "main : Int → Real\nmain(x) ← 1 / x\n".into(),
    );
    let plan = simulation::compile(&linked).unwrap();
    let empty = EffectGrants::default();
    let mut world = World::new(Config::new(
        0,
        Budgets {
            fuel: 1,
            events: 0,
            ..BUDGETS
        },
    ));
    assert_eq!(
        world.run(&plan, "0", false, &empty, &empty, &empty),
        Err(Stop::Inconclusive(Limit::Fuel { permitted: 1 })),
    );
    let mut world = World::new(Config::new(
        0,
        Budgets {
            events: 0,
            ..BUDGETS
        },
    ));
    let Err(Stop::Failed(error)) = world.run(&plan, "0", false, &empty, &empty, &empty) else {
        panic!("expected checked arithmetic failure once fuel allows evaluation");
    };
    assert_eq!(error.class, FailureClass::Arithmetic);
}

#[test]
fn indexed_choices_replay_and_are_independent_of_other_streams() {
    let choices = |seed, interleave| {
        let mut world = World::new(Config::new(seed, BUDGETS));
        let range = NonZeroU32::new(1_000).unwrap();
        (0..16)
            .map(|i| {
                if interleave {
                    world.choose(ChoiceStream::Faults, 2 * i, range).unwrap();
                    world.choose(ChoiceStream::Application, i, range).unwrap();
                }
                world.choose(ChoiceStream::Scheduler, i, range).unwrap()
            })
            .collect::<Vec<_>>()
    };
    let expected = choices(91, false);
    assert_eq!(choices(91, true), expected);
    assert_ne!(choices(92, false), expected);
}

#[test]
fn system_seed_requires_an_explicit_model_and_all_grants() {
    let allowed = EffectGrants::default().random_system();
    let denied = EffectGrants::default();
    let budgets = Budgets {
        events: 1,
        ..BUDGETS
    };
    let mut world = World::new(Config::new(17, budgets));
    let Err(Stop::Failed(error)) = world.system_seed(&allowed, &allowed, &allowed) else {
        panic!("expected missing simulation seed provider");
    };
    assert_eq!(error.class, FailureClass::MissingProvider);
    assert_eq!(error.operation.as_deref(), Some("random.system"));

    let mut config = Config::new(17, budgets);
    config.providers.insert(ProviderVersion::RandomSystemV1);
    let mut world = World::new(config);
    for (operator, package, delegated) in [
        (&denied, &allowed, &allowed),
        (&allowed, &denied, &allowed),
        (&allowed, &allowed, &denied),
    ] {
        assert_eq!(
            world.system_seed(operator, package, delegated),
            Ok(Err(RandomError::Denied))
        );
    }
    // First seed from the published random-system-v1 fixture. Denials
    // exhaust neither the event budget nor the seed sequence.
    assert_eq!(
        world.system_seed(&allowed, &allowed, &allowed),
        Ok(Ok(Key::new(7_622_422_471_571_923_477))),
    );
    assert_eq!(
        world.system_seed(&allowed, &allowed, &allowed),
        Err(Stop::Inconclusive(Limit::Events { permitted: 1 })),
    );
    assert_eq!(world.transitions().len(), 1);
    assert_eq!(world.transitions()[0].operation, Operation::SystemSeed);
    assert_eq!(world.transitions()[0].outcome, OperationOutcome::Ok);
}

#[test]
fn language_system_seed_uses_only_the_explicit_virtual_model() {
    let fixture = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/simulation/system-seed.tes"
    );
    let linked = Project::load(fixture).unwrap().link().unwrap();
    let plan = simulation::compile(&linked).unwrap();
    let allowed = EffectGrants::default().random_system();
    let unrelated = EffectGrants::default().stdout().read("data");
    let config = |enable_seed| {
        let mut config = copy_with_models(Budgets {
            events: 1,
            ..BUDGETS
        });
        config.seed = 17;
        if enable_seed {
            config.providers.insert(ProviderVersion::RandomSystemV1);
        }
        config
    };
    let mut missing = World::new(config(false));
    let Err(Stop::Failed(error)) = missing.run(&plan, "", false, &allowed, &allowed, &allowed)
    else {
        panic!("expected missing simulation seed provider");
    };
    assert_eq!(error.class, FailureClass::MissingProvider);
    assert_eq!(error.operation.as_deref(), Some("random.system"));

    let mut world = World::new(config(true));
    for (operator, package, delegated) in [
        (&unrelated, &allowed, &allowed),
        (&allowed, &unrelated, &allowed),
        (&allowed, &allowed, &unrelated),
    ] {
        let Err(Stop::Failed(error)) = world.run(&plan, "", false, operator, package, delegated)
        else {
            panic!("expected a returned Err(Denied)");
        };
        assert_eq!(error.class, FailureClass::HostOperation);
        assert_eq!(error.message, "entry returned Err(Denied)");
    }
    assert!(missing.transitions().is_empty());
    assert!(world.transitions().is_empty());

    let (output, _) = world
        .run(&plan, "", false, &allowed, &allowed, &allowed)
        .unwrap();
    assert_eq!(
        output,
        "⟨result: Ok({\"generator\":\"philox4x32-10/1\",\"seed\":7622422471571923477,\"path\":[]})⟩"
    );
    let mut replay = World::new(config(true));
    assert_eq!(
        replay
            .run(&plan, "", false, &allowed, &allowed, &allowed)
            .unwrap()
            .0,
        output
    );
    assert_eq!(
        world.run(&plan, "", false, &allowed, &allowed, &allowed),
        Err(Stop::Inconclusive(Limit::Events { permitted: 1 }))
    );
    assert_eq!(world.transitions().len(), 1);
    assert_eq!(world.transitions()[0].operation, Operation::SystemSeed);
    assert_eq!(world.transitions()[0].outcome, OperationOutcome::Ok);
}

#[test]
fn diagnostic_sampling_does_not_change_choices_seeds_or_event_limits() {
    let allowed = EffectGrants::default().random_system();
    let range = NonZeroU32::new(1_000).unwrap();
    let modeled_choices = |samples_per_step| {
        let mut config = Config::new(
            17,
            Budgets {
                events: 16,
                ..BUDGETS
            },
        );
        config.providers.insert(ProviderVersion::RandomSystemV1);
        let mut world = World::new(config);
        let outputs: Vec<_> = (0..4)
            .map(|step| {
                for sample in 0..samples_per_step {
                    assert!(
                        world
                            .diagnostic_choice(step * samples_per_step + sample, range)
                            .unwrap()
                            < range.get()
                    );
                }
                (
                    world.choose(ChoiceStream::Scheduler, step, range).unwrap(),
                    world.choose(ChoiceStream::Faults, step, range).unwrap(),
                    world
                        .choose(ChoiceStream::Application, step, range)
                        .unwrap(),
                    world
                        .system_seed(&allowed, &allowed, &allowed)
                        .unwrap()
                        .unwrap(),
                )
            })
            .collect();
        assert_eq!(
            world.choose(ChoiceStream::Scheduler, 4, range),
            Err(Stop::Inconclusive(Limit::Events { permitted: 16 })),
        );
        outputs
    };
    assert_eq!(modeled_choices(0), modeled_choices(32));
}

#[test]
fn folded_branches_charge_the_same_source_fuel_with_or_without_inspection() {
    let fixture = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/simulation/folded.tes"
    );
    let linked = Project::load(fixture).unwrap().link().unwrap();
    let plan = simulation::compile(&linked).unwrap();
    assert!(plan.explain().contains("folded if to 42"));
    let grant = EffectGrants::default().stdout();
    let run = |fuel, inspect| {
        let mut config = Config::new(0, Budgets { fuel, ..BUDGETS });
        config.providers.insert(ProviderVersion::StdoutV1);
        let mut world = World::new(config);
        let outcome = world
            .run(&plan, r#"["after"]"#, inspect, &grant, &grant, &grant)
            .map(|(output, _)| {
                assert!(output.ends_with("⟨result: 42⟩"));
            });
        (outcome, world.stdout().to_owned())
    };
    assert_eq!(
        run(0, false),
        (
            Err(Stop::Inconclusive(Limit::Fuel { permitted: 0 })),
            String::new()
        )
    );
    for fuel in 0..=20 {
        assert_eq!(run(fuel, false), run(fuel, true), "fuel = {fuel}");
    }
    assert_eq!(run(20, false), (Ok(()), "after\n".into()));
}

#[test]
fn armed_faults_match_only_admitted_occurrences_and_ignore_diagnostics() {
    let linked = Project::load("tests/fixtures/simulation/faults.tes")
        .unwrap()
        .link()
        .unwrap();
    let plan = simulation::compile(&linked).unwrap();
    let grants = EffectGrants::default()
        .read("config")
        .write("config")
        .write("other");
    let denied = EffectGrants::default();
    let second = NonZeroUsize::new(2).unwrap();
    let failed_write = FaultRule {
        task: TaskId::ROOT,
        operation: Operation::WriteText("config".into()),
        occurrence: second,
        error: IoError::Unavailable,
    };
    let exercise = |inspect| {
        let mut config = Config::new(
            0,
            Budgets {
                events: 6,
                fuel: 500,
                ..BUDGETS
            },
        );
        config.providers.insert(ProviderVersion::TextFilesV1);
        let mut world = World::new(config);
        world
            .run(
                &plan,
                r#"[false,"config","version=1"]"#,
                inspect,
                &grants,
                &grants,
                &grants,
            )
            .unwrap();
        world
            .arm_faults([
                FaultRule {
                    task: TaskId(9),
                    occurrence: NonZeroUsize::MIN,
                    ..failed_write.clone()
                },
                FaultRule {
                    operation: Operation::ReadText("config".into()),
                    occurrence: NonZeroUsize::MIN,
                    error: IoError::NotFound,
                    ..failed_write.clone()
                },
                failed_write.clone(),
            ])
            .unwrap();
        world.register_invariant(
            "failed replacement preserves config",
            |world, transition| {
                if transition.operation == Operation::WriteText("config".into())
                    && transition.outcome == OperationOutcome::IoError(IoError::Unavailable)
                    && world.file("config") != Some("version=2")
                {
                    return Err("failed replacement changed the file".into());
                }
                Ok(())
            },
        );
        let run = |world: &mut World, raw, delegated| {
            world
                .run(&plan, raw, inspect, &grants, &grants, delegated)
                .unwrap()
                .0
        };
        assert!(
            run(&mut world, r#"[true,"config","never"]"#, &denied)
                .ends_with("⟨read: Err(Denied), write: Err(Denied)⟩")
        );
        assert!(
            run(&mut world, r#"[false,"other","other"]"#, &grants)
                .ends_with("⟨read: Ok(\"skipped\"), write: Ok(())⟩")
        );
        assert!(
            run(&mut world, r#"[false,"config","version=2"]"#, &grants)
                .ends_with("⟨read: Ok(\"skipped\"), write: Ok(())⟩")
        );
        // A rejected replacement cannot erase or reset the armed script.
        let Err(Stop::Failed(error)) =
            world.arm_faults([failed_write.clone(), failed_write.clone()])
        else {
            panic!("duplicate selectors should be rejected");
        };
        assert_eq!(error.class, FailureClass::Precondition);
        if inspect {
            for index in 0..50 {
                world
                    .diagnostic_choice(index, NonZeroU32::new(100).unwrap())
                    .unwrap();
            }
        }
        assert!(
            run(&mut world, r#"[true,"config","version=3"]"#, &grants)
                .ends_with("⟨read: Err(NotFound), write: Err(Unavailable)⟩")
        );
        assert_eq!(world.file("config"), Some("version=2"));
        assert!(
            run(&mut world, r#"[false,"config","version=4"]"#, &grants)
                .ends_with("⟨read: Ok(\"skipped\"), write: Ok(())⟩")
        );
        assert_eq!(world.file("config"), Some("version=4"));
        world.transitions().to_vec()
    };
    let transitions = exercise(false);
    assert_eq!(transitions, exercise(true));
    assert_eq!(transitions.len(), 6);
    for (index, transition) in transitions.iter().enumerate() {
        assert_eq!(transition.event, index + 1);
        assert_eq!(transition.task, TaskId::ROOT);
        assert_eq!(transition.tick, 0);
        let (operation, outcome, fault) = match index {
            1 => (
                Operation::WriteText("other".into()),
                OperationOutcome::Ok,
                None,
            ),
            3 => (
                Operation::ReadText("config".into()),
                OperationOutcome::IoError(IoError::NotFound),
                Some(NonZeroUsize::MIN),
            ),
            4 => (
                Operation::WriteText("config".into()),
                OperationOutcome::IoError(IoError::Unavailable),
                Some(second),
            ),
            _ => (
                Operation::WriteText("config".into()),
                OperationOutcome::Ok,
                None,
            ),
        };
        assert_eq!(
            (&transition.operation, transition.outcome, transition.fault),
            (&operation, outcome, fault)
        );
    }
}

#[test]
fn invariant_violation_stops_after_committing_the_offending_operation() {
    let linked = Project::load(COPY).unwrap().link().unwrap();
    let plan = simulation::compile(&linked).unwrap();
    let grants = EffectGrants::default().read("data").write("copy").stdout();
    let mut config = copy_with_models(BUDGETS);
    config.files.insert("copy".into(), "previous".into());
    let mut world = World::new(config);
    // Plant a known violation: the fixture replaces the protected file.
    world.register_invariant("protected file", |world, transition| {
        if world.file("copy") == Some("previous") {
            return Ok(());
        }
        assert_eq!(transition.outcome, OperationOutcome::Ok);
        assert_eq!(world.transitions().last(), Some(transition));
        Err("replacement was forbidden".into())
    });
    let Err(Stop::Failed(error)) =
        world.run(&plan, r#"[true,"data"]"#, false, &grants, &grants, &grants)
    else {
        panic!("an invariant must stop the run before stdout");
    };
    assert_eq!(error.class, FailureClass::Postcondition);
    assert_eq!(error.operation.as_deref(), Some("simulation.invariant"));
    assert_eq!(
        error.message,
        "protected file at event 2: replacement was forbidden"
    );
    assert_eq!(world.file("copy"), Some("virtual λ"));
    assert_eq!(world.stdout(), "");
    assert_eq!(world.transitions().len(), 2);
    assert_eq!(world.correct_wall(1), Err(Stop::Failed(error)));
}

#[test]
fn modeled_failures_also_run_the_invariant_before_returning_to_the_entry() {
    let linked = Project::load("tests/fixtures/simulation/faults.tes")
        .unwrap()
        .link()
        .unwrap();
    let plan = simulation::compile(&linked).unwrap();
    let grants = EffectGrants::default().read("data").write("data");
    let mut world = World::new(copy_with_models(BUDGETS));
    world
        .arm_faults([FaultRule {
            task: TaskId::ROOT,
            operation: Operation::ReadText("data".into()),
            occurrence: NonZeroUsize::MIN,
            error: IoError::Unavailable,
        }])
        .unwrap();
    world.register_invariant("reads are available", |_, transition| {
        if transition.outcome == OperationOutcome::IoError(IoError::Unavailable) {
            return Err("request was unavailable".into());
        }
        Ok(())
    });
    let Err(Stop::Failed(error)) = world.run(
        &plan,
        r#"[true,"data","replacement"]"#,
        false,
        &grants,
        &grants,
        &grants,
    ) else {
        panic!("modeled read error should violate the invariant");
    };
    assert_eq!(error.class, FailureClass::Postcondition);
    assert_eq!(world.transitions().len(), 1);
    assert_eq!(world.file("data"), Some("virtual λ"));
}

fn files_and_process(budgets: Budgets) -> Config {
    let mut config = Config::new(0, budgets);
    config
        .providers
        .extend([ProviderVersion::FilesV1, ProviderVersion::ProcessV1]);
    config
}

#[test]
fn process_input_is_granted_metered_and_not_rewound_by_restart() {
    let entry = Project::load("tests/fixtures/simulation/process-input.tes")
        .unwrap()
        .link()
        .unwrap();
    let plan = simulation::compile(&entry).unwrap();
    let mut config = files_and_process(BUDGETS);
    config.stdin = b"xyabc".to_vec();
    let mut world = World::new(config);
    let allow = EffectGrants::default().stdin();
    let deny = EffectGrants::default();
    let read = |world: &mut World, grants: &EffectGrants, input| {
        world
            .run(&plan, input, false, &allow, &allow, grants)
            .unwrap()
            .0
    };
    assert_eq!(read(&mut world, &deny, "5"), "⟨input: Err(Denied)⟩");
    assert!(world.transitions().is_empty());
    // Limit checking consumes one probe byte and leaves the tail available.
    assert_eq!(read(&mut world, &allow, "1"), "⟨input: Err(LimitExceeded)⟩");
    world.restart().unwrap();
    assert_eq!(read(&mut world, &allow, "3"), "⟨input: Ok(\"abc\")⟩");
    assert_eq!(read(&mut world, &allow, "0"), "⟨input: Ok(\"\")⟩");
    assert_eq!(
        world
            .transitions()
            .iter()
            .filter(|t| t.operation == Operation::Stdin)
            .count(),
        3
    );
}

#[test]
fn denied_reads_do_not_consume_the_next_modeled_fault() {
    let entry = Project::load("tests/fixtures/bounded-read/file.tes")
        .unwrap()
        .link()
        .unwrap();
    let plan = simulation::compile(&entry).unwrap();
    let mut config = files_and_process(BUDGETS);
    config.file_bytes.insert("data".into(), vec![0xff]);
    let mut world = World::new(config);
    world
        .arm_faults([FaultRule {
            task: TaskId::ROOT,
            operation: Operation::ReadText("data".into()),
            occurrence: 1.try_into().unwrap(),
            error: IoError::Unavailable,
        }])
        .unwrap();
    let allow = EffectGrants::default().read("data");
    let read = |world: &mut World, grants: &EffectGrants| {
        world
            .run(&plan, r#"["data", 1]"#, false, grants, &allow, &allow)
            .unwrap()
            .0
    };
    assert_eq!(
        read(&mut world, &EffectGrants::default()),
        "⟨bytes: Err(Denied), text: Err(Denied)⟩"
    );
    assert!(world.transitions().is_empty());
    assert_eq!(
        read(&mut world, &allow),
        "⟨bytes: Err(Unavailable), text: Err(InvalidUtf8(byteOffset: 0))⟩"
    );
    assert_eq!(world.transitions().len(), 2);
}

#[test]
fn f17_reproduces_all_seven_transitions_and_the_preservation_failure() {
    let path = "config.txt";
    let linked = Project::load("tests/fixtures/simulation/f17-read.tes")
        .unwrap()
        .link()
        .unwrap();
    let plan = simulation::compile(&linked).unwrap();
    let grants = EffectGrants::default().read(path).write(path);
    let read = |world: &mut World| {
        world
            .run(&plan, r#"["config.txt"]"#, false, &grants, &grants, &grants)
            .unwrap()
            .0
    };
    let mut config = files_and_process(Budgets {
        events: 7,
        ..BUDGETS
    });
    config.files.insert(path.into(), "version=1".into());
    let mut world = World::new(config);
    world
        .arm_faults([FaultRule {
            task: TaskId::ROOT,
            operation: Operation::WriteHandle(path.into()),
            occurrence: NonZeroUsize::MIN,
            error: IoError::DiskFull,
        }])
        .unwrap();

    assert_eq!(read(&mut world), r#"⟨result: "version=1"⟩"#);
    let writer = world.open_truncate(path, [&grants; 3]).unwrap().unwrap();
    assert_eq!(world.file(path), Some(""));
    let result = world.write_handle(&writer, b"version=2").unwrap();
    assert_eq!(result, Err(IoError::DiskFull));
    assert_eq!(world.file_bytes(path), Some(b"".as_slice()));
    world.acknowledge("updateConfig", result).unwrap();
    let restarted = world.restart().unwrap();
    assert_eq!(restarted, TaskId(1));
    assert_eq!(
        world.write_handle(&writer, b"stale"),
        Ok(Err(IoError::Closed))
    );
    assert_eq!(read(&mut world), r#"⟨result: ""⟩"#);
    let Err(Stop::Failed(error)) = world.expect("preserve_previous_after_disk_full", |world| {
        assert_eq!(world.acknowledgments().len(), 1);
        let ack = &world.acknowledgments()[0];
        assert_eq!(ack.label, "updateConfig");
        assert_eq!(ack.task, TaskId::ROOT);
        assert_eq!(ack.result, Err(IoError::DiskFull));
        if world.file(path) != Some("version=1") {
            return Err("previous configuration missing after restart".into());
        }
        Ok(())
    }) else {
        panic!("F17 must violate the preservation requirement");
    };
    assert_eq!(error.class, FailureClass::Postcondition);
    assert_eq!(
        error.message,
        "preserve_previous_after_disk_full at event 7: previous configuration missing after restart"
    );

    use OperationOutcome::{Aborted, IoError as Io, Ok as Applied};
    let expected = [
        (
            TaskId::ROOT,
            Operation::ReadText(path.into()),
            Applied,
            None,
        ),
        (
            TaskId::ROOT,
            Operation::OpenTruncate(path.into()),
            Applied,
            None,
        ),
        (
            TaskId::ROOT,
            Operation::WriteHandle(path.into()),
            Io(IoError::DiskFull),
            Some(NonZeroUsize::MIN),
        ),
        (
            TaskId::ROOT,
            Operation::Acknowledge,
            Io(IoError::DiskFull),
            None,
        ),
        (restarted, Operation::Restart, Applied, None),
        (restarted, Operation::ReadText(path.into()), Applied, None),
        (
            restarted,
            Operation::Check,
            Aborted(FailureClass::Postcondition),
            None,
        ),
    ];
    assert_eq!(world.transitions().len(), expected.len());
    for (index, (actual, (task, operation, outcome, fault))) in
        world.transitions().iter().zip(expected).enumerate()
    {
        assert_eq!(actual.event, index + 1);
        assert_eq!(actual.tick, 0);
        assert_eq!(
            (actual.task, &actual.operation, actual.outcome, actual.fault),
            (task, &operation, outcome, fault)
        );
    }
}

#[test]
fn isolated_writers_preserve_offsets_and_never_write_to_host() {
    let host = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(host.path(), "host state").unwrap();
    let path = host.path().to_str().unwrap();
    let grant = EffectGrants::default().write(path);
    let denied = EffectGrants::default();
    let mut a = World::new(files_and_process(BUDGETS));
    let mut b = World::new(files_and_process(BUDGETS));

    assert!(matches!(
        a.open_truncate(path, [&grant, &grant, &denied]),
        Ok(Err(IoError::Denied))
    ));
    assert_eq!(a.file(path), None);
    let handle = a.open_truncate(path, [&grant; 3]).unwrap().unwrap();
    let other = b.open_truncate(path, [&grant; 3]).unwrap().unwrap();
    assert_eq!(
        b.write_handle(&handle, b"foreign"),
        Ok(Err(IoError::Closed))
    );
    b.write_handle(&other, b"other").unwrap().unwrap();
    a.arm_faults([FaultRule {
        task: TaskId::ROOT,
        operation: Operation::WriteHandle(path.into()),
        occurrence: NonZeroUsize::new(2).unwrap(),
        error: IoError::DiskFull,
    }])
    .unwrap();
    a.write_handle(&handle, b"first").unwrap().unwrap();
    assert_eq!(a.write_handle(&handle, b"lost"), Ok(Err(IoError::DiskFull)));
    a.write_handle(&handle, b"\xff").unwrap().unwrap();
    a.close_handle(&handle).unwrap().unwrap();
    assert_eq!(a.write_handle(&handle, b"closed"), Ok(Err(IoError::Closed)));
    assert_eq!(a.file_bytes(path), Some(b"first\xff".as_slice()));
    assert_eq!(a.file(path), None);
    assert_eq!(b.file(path), Some("other"));
    assert_eq!(std::fs::read_to_string(host.path()).unwrap(), "host state");
}

#[test]
fn rejected_restart_and_open_leave_the_original_process_and_file_intact() {
    let path = "config";
    let grant = EffectGrants::default().write(path);
    let mut config = files_and_process(Budgets {
        events: 1,
        ..BUDGETS
    });
    config.files.insert(path.into(), "version=1".into());
    let mut world = World::new(config);
    world
        .arm_faults([FaultRule {
            task: TaskId::ROOT,
            operation: Operation::OpenTruncate(path.into()),
            occurrence: NonZeroUsize::MIN,
            error: IoError::DiskFull,
        }])
        .unwrap();
    assert!(matches!(
        world.open_truncate(path, [&grant; 3]),
        Ok(Err(IoError::DiskFull))
    ));
    assert_eq!(world.file(path), Some("version=1"));
    assert_eq!(
        world.restart(),
        Err(Stop::Inconclusive(Limit::Events { permitted: 1 }))
    );
    assert_eq!(world.task(), TaskId::ROOT);
    assert_eq!(world.file(path), Some("version=1"));
}

#[test]
fn virtual_rename_preserves_open_file_identity() {
    let linked = Project::load("tests/fixtures/provider-grants/rename.tes")
        .unwrap()
        .link()
        .unwrap();
    let plan = simulation::compile(&linked).unwrap();
    let grants = EffectGrants::default().write("data").write("copy");
    let mut world = World::new(files_and_process(BUDGETS));
    let source = world.open_truncate("data", [&grants; 3]).unwrap().unwrap();
    let displaced = world.open_truncate("copy", [&grants; 3]).unwrap().unwrap();
    world.write_handle(&source, b"replace").unwrap().unwrap();
    world
        .run(
            &plan,
            r#"["data","copy"]"#,
            false,
            &grants,
            &grants,
            &grants,
        )
        .unwrap();
    world.write_handle(&source, b"ment").unwrap().unwrap();
    world.write_handle(&displaced, b"old").unwrap().unwrap();
    assert_eq!(world.file("data"), None);
    assert_eq!(world.file("copy"), Some("replacement"));
    world.close_handle(&displaced).unwrap().unwrap();
    world
        .run(
            &plan,
            r#"["copy","copy"]"#,
            false,
            &grants,
            &grants,
            &grants,
        )
        .unwrap();
    world.restart().unwrap();
    assert_eq!(world.file("copy"), Some("replacement"));
}

#[test]
fn process_restart_discards_pending_timers_and_keeps_external_outputs() {
    let mut config = files_and_process(BUDGETS);
    config.files.insert("data".into(), "virtual".into());
    config.args.push("modeled".into());
    config.environment.insert("PATH".into(), "fake".into());
    let mut world = World::new(config);
    let linked = Project::load(COPY).unwrap().link().unwrap();
    let plan = simulation::compile(&linked).unwrap();
    let grants = EffectGrants::default()
        .read("data")
        .write("copy")
        .stdout()
        .stderr();
    let denied = EffectGrants::default().stdout();
    assert_eq!(
        world.print_stderr("denied", [&grants, &denied, &grants]),
        Ok(Err(IoError::Denied))
    );
    world
        .print_stderr("diagnostic", [&grants; 3])
        .unwrap()
        .unwrap();
    world
        .run(&plan, r#"[true,"data"]"#, false, &grants, &grants, &grants)
        .unwrap();
    let timer = world.schedule_timer(0, 1).unwrap();
    world.restart().unwrap();
    assert!(world.advance_to_next_timer().unwrap().is_empty());
    let after = world.schedule_timer(0, 1).unwrap();
    assert_eq!(timer.ordinal, after.ordinal);
    assert_ne!(timer, after);
    assert_eq!(world.advance_to_next_timer().unwrap(), [after]);
    assert_eq!(world.args(), &["modeled"]);
    assert_eq!(world.env("PATH"), Some("fake"));
    assert_eq!(world.file("copy"), Some("virtual"));
    assert_eq!(world.stdout(), "virtual\n");
    assert_eq!(world.stderr(), "diagnostic\n");
}
