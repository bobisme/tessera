#[cfg(target_os = "linux")]
use tessera::modules::{DirectoryProvider, StreamProvider};
use tessera::{
    FailureClass,
    modules::{
        Capability, EffectBindings, EffectGrants, EffectProvider, Project, ProviderContract,
        ProviderError, ProviderRecovery, ProviderRequirements, ProviderSignature,
    },
    replay::{self, Eligibility, Scenario},
    simulation::{Budgets, Config, ProviderVersion, Stop, World},
};

const BATCH: &str = "tests/fixtures/provider-contracts/batch.tes";
const STRICT: ProviderRequirements = ProviderRequirements {
    recovery: None,
    preflight_grants: true,
};

fn batch_grants() -> EffectGrants {
    EffectGrants::default().read("input").stdout()
}

#[test]
#[cfg(target_os = "linux")]
fn live_provider_checks_recovery_before_writing_then_runs_a_typed_callback() {
    let project = Project::load(BATCH).unwrap();
    let linked = project.link_entry(Some("main"), false).unwrap();
    let plan = linked.ordered_plan().unwrap().unwrap();
    let grants = batch_grants();
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("input"), "live text").unwrap();
    let mut output = Vec::new();
    let provider = || DirectoryProvider::open_root(root.path()).unwrap();
    {
        let mut stream = StreamProvider::new(Some(&mut output)).with_read_directory(provider());
        let mut bindings = EffectBindings::new(&mut stream, &grants, &grants, &grants)
            .with_requirements(ProviderRequirements {
                recovery: Some(ProviderRecovery::ModelReplay),
                ..STRICT
            });
        let failure = plan.run("invalid input", false, &mut bindings).unwrap_err();
        assert!(
            failure.message.contains("provider recovery mismatch"),
            "{failure}"
        );
    }
    assert!(output.is_empty());
    {
        let mut stream = StreamProvider::new(Some(&mut output)).with_read_directory(provider());
        let mut bindings =
            EffectBindings::new(&mut stream, &grants, &grants, &grants).with_requirements(STRICT);
        let result = plan
            .run(r#"[["input","input"]]"#, false, &mut bindings)
            .unwrap();
        assert_eq!(result.0, r#"⟨result: ["live text", "live text"]⟩"#);
    }
    assert_eq!(output, b"begin\n");
}

#[derive(Default)]
struct WrongSignature {
    prints: usize,
}

impl EffectProvider for WrongSignature {
    fn supports(&self, capability: Capability) -> bool {
        matches!(capability, Capability::Stdout | Capability::ReadText)
    }

    fn provider_contract(&self, signature: ProviderSignature) -> Option<ProviderContract> {
        Some(ProviderContract::new(
            ProviderSignature::V1(signature.capability()),
            ProviderRecovery::NonRecoverable,
        ))
    }

    fn print(&mut self, _: &str) -> Result<(), ProviderError> {
        self.prints += 1;
        Ok(())
    }
}

#[test]
fn incompatible_signature_in_a_callback_rejects_even_an_empty_map_before_any_effect() {
    let project = Project::load(BATCH).unwrap();
    let linked = project.link_entry(Some("main"), false).unwrap();
    let plan = linked.ordered_plan().unwrap().unwrap();
    let grants = batch_grants();
    let mut provider = WrongSignature::default();
    let mut bindings = EffectBindings::new(&mut provider, &grants, &grants, &grants);
    let failure = plan.run("[[]]", false, &mut bindings).unwrap_err();
    assert!(
        failure.message.contains("provider signature mismatch"),
        "{failure}"
    );
    assert!(failure.message.contains("BoundedReadV1"), "{failure}");
    assert!(
        failure.declaration.is_some() || failure.call.is_some(),
        "{failure}"
    );
    assert_eq!(provider.prints, 0);
}

fn world() -> World {
    let mut config = Config::new(
        31,
        Budgets {
            fuel: 100,
            events: 10,
            horizon: 100_000,
        },
    );
    config
        .providers
        .extend([ProviderVersion::TextFilesV1, ProviderVersion::StdoutV1]);
    config.files.extend([
        ("input".into(), "simulated text".into()),
        ("other".into(), "trap".into()),
    ]);
    World::new(config)
}

#[test]
fn simulation_checks_grant_intersection_and_literal_keys_before_any_effect() {
    let project = Project::load(BATCH).unwrap();
    let linked = project.link_entry(Some("main"), false).unwrap();
    let plan = linked.ordered_plan().unwrap().unwrap();
    let grants = batch_grants();
    let different = EffectGrants::default().read("other").stdout();
    let requirements = ProviderRequirements {
        recovery: Some(ProviderRecovery::ModelReplay),
        ..STRICT
    };
    for ceilings in [
        [&different, &grants, &grants],
        [&grants, &different, &grants],
        [&grants, &grants, &different],
    ] {
        let mut world = world();
        let Stop::Failed(failure) = world
            .run_with_requirements(&plan, r#"[["input"]]"#, false, ceilings, requirements)
            .unwrap_err()
        else {
            panic!("expected grant rejection")
        };
        assert!(
            failure.message.contains("provider grant mismatch"),
            "{failure}"
        );
        assert!(world.stdout().is_empty());
    }
    let mut dynamic = world();
    let Stop::Failed(failure) = dynamic
        .run_with_requirements(&plan, r#"[["other"]]"#, false, [&grants; 3], requirements)
        .unwrap_err()
    else {
        panic!("expected dispatch to reject an unauthorized dynamic key")
    };
    assert_eq!(failure.class, FailureClass::HostOperation);
    assert_eq!(dynamic.stdout(), "begin\n");

    let linked = project.link_entry(Some("literal"), false).unwrap();
    let plan = linked.ordered_plan().unwrap().unwrap();
    let mut world = world();
    let Stop::Failed(failure) = world
        .run_with_requirements(&plan, "", false, [&different; 3], requirements)
        .unwrap_err()
    else {
        panic!("expected literal grant rejection")
    };
    assert!(
        failure.message.contains("provider grant mismatch"),
        "{failure}"
    );
    assert!(world.stdout().is_empty());

    let checked = ProviderRequirements {
        recovery: Some(ProviderRecovery::CheckedReplay),
        ..STRICT
    };
    let Stop::Failed(failure) = world
        .run_with_requirements(&plan, "", false, [&grants; 3], checked)
        .unwrap_err()
    else {
        panic!("expected recovery rejection")
    };
    assert!(
        failure.message.contains("provider recovery mismatch"),
        "{failure}"
    );
    assert!(world.stdout().is_empty());

    let result = world
        .run_with_requirements(&plan, "", false, [&grants; 3], requirements)
        .unwrap();
    assert_eq!(result.0, r#"⟨result: "simulated text"⟩"#);
    assert_eq!(world.stdout(), "begin\n");
}

#[test]
fn strict_task_grants_check_the_deferred_body_before_spawning() {
    let project = Project::load("tests/fixtures/provider-contracts/tasks.tes").unwrap();
    let grants = EffectGrants::default().stdout();
    let mut world = world();
    for name in ["reject", "rejectNested"] {
        let linked = project.link_entry(Some(name), false).unwrap();
        let plan = linked.ordered_plan().unwrap().unwrap();
        let Stop::Failed(failure) = world
            .run_with_requirements(&plan, "", false, [&grants; 3], STRICT)
            .unwrap_err()
        else {
            panic!("expected task grant rejection")
        };
        assert_eq!(failure.class, FailureClass::HostAbort);
        assert!(failure.message.contains("task delegation"), "{failure}");
        assert!(world.stdout().is_empty());
    }

    let linked = project.link_entry(Some("grant"), false).unwrap();
    let plan = linked.ordered_plan().unwrap().unwrap();
    world
        .run_with_requirements(&plan, "", false, [&grants; 3], STRICT)
        .unwrap();
    assert_eq!(world.stdout(), "child\n");
}

#[test]
fn transcript_replay_binds_the_bounded_higher_order_operation() {
    let mut fixture: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/replay/text-files.json")).unwrap();
    fixture["inputs"]["source"] = include_str!("fixtures/provider-contracts/batch.tes").into();
    fixture["inputs"]["input"] = r#"[["data","data"]]"#.into();
    let scenario: Scenario = serde_json::from_value(fixture.clone()).unwrap();
    let recording = replay::record(scenario).unwrap();
    // print, two bounded reads, and return.
    assert_eq!(replay::check(&recording), Ok(4));

    fixture["models"] = serde_json::json!(["stdout/1"]);
    let scenario: Scenario = serde_json::from_value(fixture).unwrap();
    assert!(matches!(
        replay::record(scenario),
        Err(Eligibility::Incompatible)
    ));
}
