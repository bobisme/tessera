use serde::Deserialize;
use tessera::{
    ExecutionFailure, FailureClass,
    modules::{Capability, EffectBindings, EffectGrants, EffectProvider, VirtualProvider},
    random::{Distribution, Key, Label, RandomError, SimulationStreams},
};

#[derive(Default)]
struct Unavailable {
    calls: usize,
}

impl EffectProvider for Unavailable {
    fn supports(&self, capability: Capability) -> bool {
        capability == Capability::RandomSystem
    }

    fn system_seed(&mut self) -> Result<Result<u64, RandomError>, ExecutionFailure> {
        self.calls += 1;
        Ok(Err(RandomError::Unavailable))
    }
}

#[test]
fn system_seed_distinguishes_missing_support_denial_and_provider_failure() {
    let allowed = EffectGrants::default().random_system();
    let denied = EffectGrants::default().stdout().read("all").write("all");

    let mut provider = VirtualProvider::default();
    let failure = EffectBindings::new(&mut provider, &allowed, &allowed, &allowed)
        .system_seed()
        .unwrap_err();
    assert_eq!(failure.class, FailureClass::MissingProvider);
    assert_eq!(failure.operation.as_deref(), Some("random.system"));

    let mut provider = Unavailable::default();
    for (operator, package, delegated) in [
        (&denied, &allowed, &allowed),
        (&allowed, &denied, &allowed),
        (&allowed, &allowed, &denied),
    ] {
        let mut bindings = EffectBindings::new(&mut provider, operator, package, delegated);
        assert_eq!(bindings.system_seed().unwrap(), Err(RandomError::Denied));
    }
    assert_eq!(provider.calls, 0);

    let mut bindings = EffectBindings::new(&mut provider, &allowed, &allowed, &allowed);
    assert_eq!(
        bindings.system_seed().unwrap(),
        Err(RandomError::Unavailable)
    );
    assert_eq!(provider.calls, 1);
}

#[test]
fn virtual_seeds_repeat_with_a_fresh_provider_and_denials_do_not_advance_it() {
    #[derive(Deserialize)]
    struct Fixture {
        root: u64,
        seeds: Vec<u64>,
    }
    let fixture: Fixture =
        serde_json::from_str(include_str!("fixtures/random-system-v1.json")).unwrap();
    let streams = SimulationStreams::new(&Key::new(fixture.root));
    let allowed: EffectGrants = toml::from_str("random_system = true").unwrap();
    let denied = EffectGrants::default();
    let mut expected = streams.seed_provider();
    let mut provider = VirtualProvider::default().with_seed_provider(streams.seed_provider());
    assert_eq!(
        EffectBindings::new(&mut provider, &allowed, &allowed, &denied)
            .system_seed()
            .unwrap(),
        Err(RandomError::Denied)
    );
    let mut bindings = EffectBindings::new(&mut provider, &allowed, &allowed, &allowed);
    for seed in fixture.seeds {
        assert_eq!(expected.next_seed(), Ok(seed));
        assert_eq!(bindings.system_seed().unwrap(), Ok(Key::new(seed)));
    }
}

#[test]
fn extra_diagnostic_sampling_leaves_modeled_choices_identical() {
    let root = Key::new(42).derive(Label::Text("fixture".into()));
    let streams = SimulationStreams::new(&root);
    let namespace = root.derive(Label::Text("simulation/1".into()));
    for (key, label) in [
        (&streams.application, "application"),
        (&streams.scheduler, "scheduler"),
        (&streams.faults, "faults"),
        (&streams.diagnostics, "diagnostics"),
    ] {
        assert_eq!(*key, namespace.derive(Label::Text(label.into())));
    }

    let model = |diagnostics_per_step| {
        let prepare = |key: &Key, upper| {
            key.prepare(Distribution::UniformI64 { lower: 0, upper })
                .unwrap()
        };
        let application = prepare(&streams.application, 256);
        let scheduler = prepare(&streams.scheduler, 4);
        let faults = prepare(&streams.faults, 5);
        let diagnostics = prepare(&streams.diagnostics, 1024);
        let mut seeds = streams.seed_provider();
        (0..32)
            .map(|step| {
                for sample in 0..diagnostics_per_step {
                    assert!(
                        diagnostics
                            .at(step * diagnostics_per_step + sample)
                            .unwrap()
                            < 1024
                    );
                }
                (
                    scheduler.at(step).unwrap(),
                    faults.at(step).unwrap() == 0,
                    application.at(step).unwrap(),
                    seeds.next_seed().unwrap(),
                )
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(model(0), model(17));
}
