use std::{num::NonZeroU32, path::Path};
use tessera::{
    FailureClass,
    modules::{EffectGrants, Linked, Project},
    random::{Key, RandomError},
    simulation::{self, Budgets, ChoiceStream, Config, Limit, ProviderVersion, Stop, World},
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
