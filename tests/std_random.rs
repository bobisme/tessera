use std::{fs, path::Path, process::Command};
use tessera::{
    ExecutionFailure, FailureClass,
    modules::{Capability, EffectBindings, EffectGrants, EffectProvider, Project, VirtualProvider},
    random::{Distribution, Key, RandomError, SimulationStreams},
};

const PURE: &str = include_str!("fixtures/std-random.tes");
const SEED: &str = include_str!("fixtures/std-random-system.tes");

fn cli(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_tessera"))
        .args(args)
        .output()
        .unwrap()
}

fn write_input(root: &Path, body: &str, input: &str) -> (String, String) {
    let source = root.join("main.tes");
    let arguments = root.join("input.json");
    fs::write(&source, body).unwrap();
    fs::write(&arguments, input).unwrap();
    (
        source.to_str().unwrap().into(),
        arguments.to_str().unwrap().into(),
    )
}

#[test]
fn edition_imports_replay_the_numerical_fixture() {
    let dir = tempfile::tempdir().unwrap();
    let (source, input) = write_input(dir.path(), PURE, "123");
    let output = cli(&["run", &source, &input]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let output = String::from_utf8(output.stdout).unwrap();
    let unit = f64::from_bits(0x3fdc_56bb_463c_abc2);
    let expected = format!(
        "⟨same: true, samples: [-7, 16, 7, 16], distinctText: -7, unit: {unit}, split: true, saved: \"{{\\\"generator\\\":\\\"philox4x32-10/1\\\",\\\"seed\\\":123,\\\"path\\\":[{{\\\"text\\\":\\\"batch\\\"}},{{\\\"int\\\":1}}]}}\"⟩\n"
    );
    assert_eq!(output, expected);
    let project = Project::load(&source).unwrap();
    assert!(project.link().unwrap().ordered_plan().unwrap().is_none());

    fs::write(&source, "pub use std.random (*)\n").unwrap();
    let output = cli(&["exports", &source, "--json"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let exports: Vec<serde_json::Value> = serde_json::from_slice(&output.stdout).unwrap();
    let names: Vec<_> = exports
        .iter()
        .map(|row| row["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "Key",
            "RandomError",
            "derive",
            "key",
            "restoreKey",
            "saveKey",
            "seedKey",
            "split",
            "systemSeed",
            "uniformInt",
            "uniformIntAt",
            "uniformReal",
            "uniformRealAt",
        ]
    );
    for export in exports {
        assert_eq!(export["edition"], "1");
        assert_eq!(
            export["origin"]["module"],
            concat!("tessera-std:/", env!("CARGO_PKG_VERSION"), "/1/random.tes")
        );
        if export["kind"] == "definition" {
            let expected = if export["name"] == "systemSeed" {
                serde_json::json!(["random.system"])
            } else {
                serde_json::json!([])
            };
            assert_eq!(export["effects"]["inferred"], expected, "{export}");
        }
    }
}

#[test]
fn imported_system_seed_is_typed_ordered_and_separately_granted() {
    let dir = tempfile::tempdir().unwrap();
    let (source, _) = write_input(dir.path(), SEED, "false");
    let linked = Project::load(&source).unwrap().link().unwrap();
    let plan = linked.ordered_plan().unwrap().unwrap();
    assert!(plan.explain().contains("systemSeed [random.system]"));
    let granted = EffectGrants::default().random_system();
    let denied = EffectGrants::default();
    let mut no_seeds = VirtualProvider::default();
    let mut bindings = EffectBindings::new(&mut no_seeds, &granted, &granted, &granted);
    let error = plan.run("false", false, &mut bindings).unwrap_err();
    assert_eq!(error.class, FailureClass::MissingProvider);
    assert_eq!(error.operation.as_deref(), Some("random.system"));

    let streams = SimulationStreams::new(&Key::new(17));
    let mut world = VirtualProvider::default().with_seed_provider(streams.seed_provider());
    for (operator, package, delegated) in [
        (&denied, &granted, &granted),
        (&granted, &denied, &granted),
        (&granted, &granted, &denied),
    ] {
        let mut bindings = EffectBindings::new(&mut world, operator, package, delegated);
        let (output, _) = plan.run("true", false, &mut bindings).unwrap();
        assert_eq!(output, "⟨result: -101⟩");
    }
    let mut bindings = EffectBindings::new(&mut world, &granted, &granted, &granted);
    let (output, _) = plan.run("false", false, &mut bindings).unwrap();
    assert_eq!(output, "⟨result: -100⟩");
    let expected = Key::new(7622422471571923477)
        .prepare(Distribution::UniformI64 {
            lower: -10,
            upper: 20,
        })
        .unwrap()
        .at(0)
        .unwrap();
    let (output, _) = plan.run("true", false, &mut bindings).unwrap();
    assert_eq!(output, format!("⟨result: {expected}⟩"));

    let mut replay = streams.seed_provider();
    let mut bindings = EffectBindings::new(&mut replay, &granted, &granted, &granted);
    assert_eq!(
        plan.reference("true", false, &mut bindings).unwrap().0,
        output
    );
}

#[test]
fn system_seed_errors_are_values_and_cli_requires_explicit_binding() {
    struct FailedSeed;
    impl EffectProvider for FailedSeed {
        fn supports(&self, capability: Capability) -> bool {
            capability == Capability::RandomSystem
        }

        fn system_seed(&mut self) -> Result<Result<u64, RandomError>, ExecutionFailure> {
            Ok(Err(RandomError::Unavailable))
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let (source, input) = write_input(
        dir.path(),
        "use std.random (Key, RandomError, systemSeed)\nmain() : () → Result Key RandomError ← systemSeed()\n",
        "",
    );
    let linked = Project::load(&source).unwrap().link().unwrap();
    let plan = linked.ordered_plan().unwrap().unwrap();
    let grants = EffectGrants::default().random_system();
    let mut provider = FailedSeed;
    let mut bindings = EffectBindings::new(&mut provider, &grants, &grants, &grants);
    assert_eq!(
        plan.run("", false, &mut bindings).unwrap().0,
        "⟨result: Err(Unavailable)⟩"
    );
    let failure = plan.run_entry("", false, &mut bindings).unwrap_err();
    assert_eq!(failure.class, FailureClass::HostOperation);
    let missing = cli(&["run", &source, "missing-input", "--json"]);
    let error: serde_json::Value = serde_json::from_slice(&missing.stderr).unwrap();
    assert_eq!(error["class"], "missing_provider");
    assert_eq!(error["operation"], "random.system");

    let output = cli(&["run", &source, &input, "--random-system", "--json"]);
    assert!(output.status.success(), "{:?}", output.stderr);
    let stdout = String::from_utf8(output.stdout).unwrap();
    let key = stdout
        .trim()
        .strip_prefix("⟨result: Ok(")
        .unwrap()
        .strip_suffix(")⟩")
        .unwrap();
    assert!(serde_json::from_str::<Key>(key).is_ok());

    fs::create_dir(dir.path().join("src")).unwrap();
    fs::copy(&source, dir.path().join("src/main.tes")).unwrap();
    fs::write(
        dir.path().join("tessera.toml"),
        "[package]\nname = 'sample'\nversion = '1.0.0'\n[grants]\nstdout = true\n",
    )
    .unwrap();
    let denied = cli(&[
        "run",
        dir.path().to_str().unwrap(),
        &input,
        "--random-system",
        "--json",
    ]);
    let error: serde_json::Value = serde_json::from_slice(&denied.stderr).unwrap();
    assert!(!denied.status.success());
    assert_eq!(error["message"], "entry returned Err(Denied)");
}

#[test]
fn exhaustive_matches_bind_payloads_from_seed_and_fallible_file_providers() {
    let dir = tempfile::tempdir().unwrap();
    let (source, _) = write_input(
        dir.path(),
        "\
use std.random (systemSeed, uniformIntAt)
use std.fs (tryReadText, tryWriteText)
main(path) : String → Int ←
  match systemSeed()
    Ok(key) →
      match tryReadText(path)
        Ok(text) →
          match tryWriteText(\"output\", text)
            Ok(()) → uniformIntAt(key, 8, 9, 0) + length(text)
            Err(_) → -3
        Err(_) → -2
    Err(_) → -1
",
        "",
    );
    let linked = Project::load(&source).unwrap().link().unwrap();
    let plan = linked.ordered_plan().unwrap().unwrap();
    let streams = SimulationStreams::new(&Key::new(17));
    let run = |grants: &EffectGrants| {
        let mut world = VirtualProvider::default()
            .with_file("present", "λ")
            .with_seed_provider(streams.seed_provider());
        let mut bindings = EffectBindings::new(&mut world, grants, grants, grants);
        let output = plan.run(r#"["present"]"#, false, &mut bindings).unwrap().0;
        (output, world.file("output").map(str::to_owned))
    };
    let grants = EffectGrants::default().read("present");
    assert_eq!(run(&grants), ("⟨result: -1⟩".into(), None));
    let grants = grants.random_system();
    assert_eq!(run(&grants), ("⟨result: -3⟩".into(), None));
    assert_eq!(
        run(&grants.clone().write("output")),
        ("⟨result: 9⟩".into(), Some("λ".into()))
    );
    assert_eq!(
        run(&EffectGrants::default().random_system()),
        ("⟨result: -2⟩".into(), None)
    );
}

#[test]
fn effect_bound_and_non_numerical_arguments_are_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let (source, input) = write_input(dir.path(), &SEED.replace("\n    random.system", ""), "true");
    let error = Project::load(&source).err().unwrap();
    assert!(
        error.contains("does not include 'random.system'"),
        "{error}"
    );
    for (expression, result, class, operation, expected) in [
        (
            "random.uniformReal(123)",
            "Real",
            "diagnostic",
            None,
            "expects Key",
        ),
        (
            "random.uniformInt(random.key(1), 4, 4)",
            "Int",
            "precondition",
            Some("randomInt"),
            "lower < upper",
        ),
        (
            "random.uniformIntAt(random.key(1), 0, 2, -1)",
            "Int",
            "precondition",
            Some("randomInt"),
            "index must be nonnegative",
        ),
        (
            "random.uniformReal(random.restoreKey(\"{\\\"generator\\\":\\\"new/1\\\",\\\"seed\\\":1,\\\"path\\\":[]}\"))",
            "Real",
            "precondition",
            Some("randomRestoreKey"),
            "invalid or unsupported versioned random key",
        ),
    ] {
        fs::write(
            &source,
            format!("use std.random as random\nmain(x) : Bool → {result} ← {expression}\n"),
        )
        .unwrap();
        let output = cli(&["run", &source, &input, "--json"]);
        let error: serde_json::Value = serde_json::from_slice(&output.stderr).unwrap();
        assert!(!output.status.success(), "{error}");
        assert_eq!(error["class"], class, "{error}");
        if let Some(operation) = operation {
            assert_eq!(error["operation"], operation, "{error}");
        }
        assert!(
            error["message"].as_str().unwrap().contains(expected),
            "{error}"
        );
    }

    fs::write(
        &source,
        "use std.random (key, systemSeed)\nmain(x) : Bool → Bool ← isOk(systemSeed(key(1)))\n",
    )
    .unwrap();
    assert!(
        Project::load(&source)
            .unwrap()
            .link()
            .unwrap()
            .ordered_plan()
            .is_err()
    );

    // The numerical key cannot be passed to a secure provider: edition 1
    // neither resolves the secure namespace nor accepts its grant.
    fs::write(
        &source,
        "use std.random (key)\nuse std.crypto (secureBytes)\nmain(x) : Bool → Bytes ← secureBytes(key(1))\n",
    )
    .unwrap();
    let error = Project::load(&source).err().unwrap();
    assert!(error.contains("crypto"), "{error}");
    assert!(toml::from_str::<EffectGrants>("crypto_entropy = true").is_err());
}
