use tessera::{
    FailureClass,
    abi::providers::WallImport,
    modules::{EffectGrants, Project},
    simulation::{self, Budgets, Config, Operation, ProviderVersion, Stop, World},
};

const APP: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/abi/wall_import.tes"
);
const BUDGETS: Budgets = Budgets {
    fuel: 100,
    events: 10,
    horizon: 100,
};

fn manifest(library: blake3::Hash, simulation: &str) -> String {
    format!(
        r#"
abi_major = 1
symbol = "tessera_provider_wall_now_v1"
library_digest = "{library}"
effects = ["time.wall"]
lifetime = "call"
threading = "same_thread"
numeric = "unix_nanos_i64"
trust = "reviewed_native"
callbacks = false
simulation = "{simulation}"
"#
    )
}

#[test]
fn manifest_cannot_declare_callbacks_purity_or_an_unapproved_contract() {
    let source = manifest(blake3::hash(b"test image"), "virtual_wall_v1");
    assert!(WallImport::parse(&source).is_ok());
    for (old, new) in [
        ("abi_major = 1", "abi_major = 2"),
        ("tessera_provider_wall_now_v1", "arbitrary_symbol"),
        ("effects = [\"time.wall\"]", "effects = []"),
        ("callbacks = false", "callbacks = true"),
        ("\"call\"", "\"retained\""),
        ("same_thread", "concurrent"),
        ("unix_nanos_i64", "float"),
        ("reviewed_native", "pure"),
        ("virtual_wall_v1", "host_fallback"),
    ] {
        assert!(
            WallImport::parse(&source.replace(old, new)).is_err(),
            "{new}"
        );
    }
    assert!(WallImport::parse(&format!("{source}pure = true\n")).is_err());
}

#[test]
fn simulation_uses_only_the_declared_virtual_model_and_binds_replay_identity() {
    let project = Project::load(APP).unwrap();
    let linked = project.link().unwrap();
    let plan = simulation::compile(&linked).unwrap();
    let grants = EffectGrants::default().wall_clock();
    let context = project.source_snapshot();
    let digest = blake3::hash(b"ignored native image");
    let mut config = Config::new(42, BUDGETS);
    config.providers.insert(ProviderVersion::VirtualWallV1);
    config.wall_import = Some(WallImport::parse(&manifest(digest, "unmodeled")).unwrap());
    let mut world = World::new(config);
    assert!(world.wall_replay_key(context).is_none());
    let Err(Stop::Failed(failure)) = world.run(&plan, "", false, &grants, &grants, &grants) else {
        panic!("unmodeled imports should fail preflight");
    };
    assert_eq!(failure.class, FailureClass::MissingProvider);
    assert!(world.transitions().is_empty());

    let source = manifest(digest, "virtual_wall_v1");
    let reviewed = WallImport::parse(&source).unwrap();
    let changed =
        WallImport::parse(&manifest(blake3::hash(b"another image"), "virtual_wall_v1")).unwrap();
    assert_ne!(reviewed.build_key(), changed.build_key());
    assert_ne!(reviewed.replay_key(context), changed.replay_key(context));

    let expected_key = reviewed.replay_key(context);
    let mut config = Config::new(42, BUDGETS);
    config.wall_import = Some(reviewed);
    let mut world = World::new(config);
    assert_eq!(world.wall_replay_key(context), expected_key);
    assert_ne!(
        world.wall_replay_key(blake3::hash(b"other run")),
        expected_key
    );
    world.correct_wall(-75).unwrap();
    world.schedule_timer(0, 3).unwrap();
    world.advance_to_next_timer().unwrap();
    assert!(
        world
            .run(&plan, "", false, &grants, &grants, &EffectGrants::default())
            .is_err()
    );
    assert!(world.transitions().is_empty());
    let (result, _) = world
        .run(&plan, "", false, &grants, &grants, &grants)
        .unwrap();
    assert_eq!(result, "⟨first: -72, second: -72⟩");
    assert_eq!(
        world
            .transitions()
            .iter()
            .map(|step| &step.operation)
            .collect::<Vec<_>>(),
        [&Operation::WallNow, &Operation::WallNow]
    );
}

#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_env = "gnu",
    target_endian = "little",
    target_pointer_width = "64"
))]
#[test]
fn compiled_provider_obeys_three_party_authority_and_retains_its_effect() {
    use std::{fs, path::Path, process::Command};
    use tessera::{abi, abi::providers::NativeWallClock, modules::EffectBindings};

    let dir = tempfile::tempdir().unwrap();
    let image = dir.path().join("wall.so");
    fs::write(dir.path().join("tessera_abi.h"), abi::header().unwrap()).unwrap();
    let status = Command::new(std::env::var_os("CC").unwrap_or_else(|| "cc".into()))
        .args([
            "-std=c11",
            "-Wall",
            "-Wextra",
            "-Werror",
            "-pedantic",
            "-shared",
            "-fPIC",
            "-I",
        ])
        .arg(dir.path())
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/abi/wall_provider.c"))
        .arg("-o")
        .arg(&image)
        .status()
        .unwrap();
    assert!(status.success());

    let library_digest = blake3::hash(&fs::read(&image).unwrap());
    let reviewed = WallImport::parse(&manifest(library_digest, "virtual_wall_v1")).unwrap();
    let wrong_key = blake3::hash(b"unapproved");
    // SAFETY: only fixture code can load; this mismatched key is rejected first.
    assert!(unsafe { NativeWallClock::load(&reviewed, &image, wrong_key) }.is_err());
    // SAFETY: this test owns and compiled the fixture image. A mismatched
    // image is rejected before the native loader sees it.
    let wrong = WallImport::parse(&manifest(wrong_key, "virtual_wall_v1")).unwrap();
    assert!(unsafe { NativeWallClock::load(&wrong, &image, wrong.build_key()) }.is_err());
    // SAFETY: this test approves the exact fixture bytes it compiled and
    // keeps the library and its directory unmodified for the entire run.
    let mut provider = unsafe { NativeWallClock::load(&reviewed, &image, reviewed.build_key()) }
        .unwrap_or_else(|failure| panic!("{failure}"));
    assert_eq!(provider.build_key(), reviewed.build_key());
    // SAFETY: the same approved fixture is still immutable. The second
    // admission is rejected to preserve the library's threading contract.
    assert!(unsafe { NativeWallClock::load(&reviewed, &image, reviewed.build_key()) }.is_err());
    let linked = Project::load(APP).unwrap().link().unwrap();
    let plan = linked.ordered_plan().unwrap().unwrap();
    let allow = EffectGrants::default().wall_clock();
    let deny = EffectGrants::default();
    for [operator, package, delegated] in [
        [&deny, &allow, &allow],
        [&allow, &deny, &allow],
        [&allow, &allow, &deny],
    ] {
        let mut binding = EffectBindings::new(&mut provider, operator, package, delegated);
        let result = plan.run_entry("", false, &mut binding).unwrap_err();
        assert_eq!(result.operation.as_deref(), Some("wallNow"));
    }
    let mut binding = EffectBindings::new(&mut provider, &allow, &allow, &allow);
    let (result, _) = plan.run_entry("", false, &mut binding).unwrap();
    assert_eq!(result, "⟨first: 101, second: 102⟩");
    let error = plan.run_entry("", false, &mut binding).unwrap_err();
    assert_eq!(error.class, FailureClass::HostOperation);
    assert_eq!(error.message, "invalid native wall timestamp");
    let error = plan.run_entry("", false, &mut binding).unwrap_err();
    assert_eq!(error.class, FailureClass::HostOperation);
    assert_eq!(error.message, "invalid native status");
}
