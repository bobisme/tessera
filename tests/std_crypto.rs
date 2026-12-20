use std::{fs, process::Command};
use tessera::{
    FailureClass,
    crypto::{EntropyError, MAX_SECURE_BYTES, OsEntropyProvider},
    modules::{EffectBindings, EffectGrants, Project, VirtualProvider},
    random::{Key, SimulationStreams},
};

const CRYPTO: &str = include_str!("fixtures/std-crypto.tes");
const STATUS: &str = "\
use std.crypto (EntropyError, entropyStatus, secureBytes)
main(n) : Int → Result Unit EntropyError ← entropyStatus(secureBytes(n))
";

#[test]
fn entropy_is_independent_of_numerical_grants_and_virtual_seeds() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("main.tes");
    fs::write(&source, STATUS).unwrap();
    let project = Project::load(&source).unwrap();
    let linked = project.link().unwrap();
    let plan = linked.ordered_plan().unwrap().unwrap();
    let explanation = plan.explain();
    assert!(
        explanation.contains("secureBytes") && explanation.contains("[crypto.entropy]"),
        "{explanation}"
    );
    let granted: EffectGrants = toml::from_str("crypto_entropy = true").unwrap();
    let numerical = EffectGrants::default().random_system();
    let streams = SimulationStreams::new(&Key::new(42));
    let mut virtual_provider =
        VirtualProvider::default().with_seed_provider(streams.seed_provider());
    let mut virtual_bindings =
        EffectBindings::new(&mut virtual_provider, &granted, &granted, &granted);
    let missing = plan.run("32", false, &mut virtual_bindings).unwrap_err();
    assert_eq!(missing.class, FailureClass::MissingProvider);
    assert_eq!(missing.operation.as_deref(), Some("crypto.entropy"));

    let mut os = OsEntropyProvider;
    for (operator, package, delegated) in [
        (&numerical, &granted, &granted),
        (&granted, &numerical, &granted),
        (&granted, &granted, &numerical),
    ] {
        let mut bindings = EffectBindings::new(&mut os, operator, package, delegated);
        assert_eq!(
            plan.run("32", false, &mut bindings).unwrap().0,
            "⟨result: Err(Denied)⟩"
        );
        assert_eq!(
            bindings.secure_bytes(-1).unwrap().unwrap_err(),
            EntropyError::Denied
        );
        assert_eq!(
            bindings.generate_signing_key().unwrap().unwrap_err(),
            EntropyError::Denied
        );
    }
    let mut bindings = EffectBindings::new(&mut os, &granted, &granted, &granted);
    assert_eq!(
        plan.run("32", false, &mut bindings).unwrap().0,
        "⟨result: Ok(())⟩"
    );
    for count in [-1, MAX_SECURE_BYTES as i64 + 1, i64::MAX] {
        assert_eq!(
            bindings.secure_bytes(count).unwrap().unwrap_err(),
            EntropyError::InvalidLength
        );
    }
    assert!(bindings.secure_bytes(0).unwrap().is_ok());
    let bytes = bindings.secure_bytes(32).unwrap().unwrap();
    assert_eq!(format!("{bytes:?}"), "<opaque SecretBytes>");
}

#[test]
fn cli_signs_and_verifies_with_opt_in_and_package_authority() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("src/main.tes");
    fs::create_dir(dir.path().join("src")).unwrap();
    fs::write(&source, CRYPTO).unwrap();
    let input = dir.path().join("input.json");
    fs::write(&input, r#"["example"]"#).unwrap();
    let run = |subcommand, path: &std::path::Path, flags: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_tessera"))
            .arg(subcommand)
            .arg(path)
            .arg(&input)
            .args(flags)
            .output()
            .unwrap()
    };
    let missing = run("run", &source, &["--random-system", "--json"]);
    assert!(missing.stdout.is_empty());
    let error: serde_json::Value = serde_json::from_slice(&missing.stderr).unwrap();
    assert_eq!(error["class"], "missing_provider", "{error}");
    assert_eq!(error["operation"], "crypto.entropy");

    let success = run("run", &source, &["--crypto-entropy"]);
    assert!(
        success.status.success(),
        "{}",
        String::from_utf8_lossy(&success.stderr)
    );
    assert_eq!(success.stdout, "⟨result: Ok(true)⟩\n".as_bytes());

    let inspect = run("inspect", &source, &["--crypto-entropy", "--json"]);
    assert!(!inspect.status.success());
    assert!(inspect.stdout.is_empty());
    let error: serde_json::Value = serde_json::from_slice(&inspect.stderr).unwrap();
    assert_eq!(error["message"], "inspection cannot disclose Secret data");

    let manifest = dir.path().join("tessera.toml");
    let package = "[package]\nname = 'signer'\nversion = '1.0.0'\n";
    fs::write(
        &manifest,
        format!("{package}[grants]\nrandom_system = true\n"),
    )
    .unwrap();
    let denied = run("run", dir.path(), &["--crypto-entropy", "--json"]);
    assert!(!denied.status.success());
    assert!(denied.stdout.is_empty());
    let error: serde_json::Value = serde_json::from_slice(&denied.stderr).unwrap();
    assert_eq!(error["class"], "host_operation");
    assert_eq!(error["message"], "entry returned Err(Denied)");

    fs::write(
        &manifest,
        format!("{package}[grants]\ncrypto_entropy = true\n"),
    )
    .unwrap();
    let granted = run("run", dir.path(), &["--crypto-entropy"]);
    assert!(
        granted.status.success(),
        "{}",
        String::from_utf8_lossy(&granted.stderr)
    );
    assert_eq!(granted.stdout, success.stdout);
}

#[test]
fn rejects_numerical_keys_and_generic_secret_disclosure() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("main.tes");
    let errors = [
        (
            "use std.random (key)\nuse std.crypto (secureBytes)\nmain() : () → Unit ← discard(secureBytes(key(1)))",
            "secureBytes",
        ),
        (
            "use std.random (key)\nuse std.crypto (signMessage)\nmain() : () → Unit ← discard(signMessage(key(1), encodeUtf8(\"m\")))",
            "signMessage",
        ),
        (
            "use std.crypto (secureBytes)\nmain() : () → String ←\n  bytes ← secureBytes(32)\n  f\"{bytes}\"",
            "interpolation cannot disclose Secret",
        ),
        (
            "use std.crypto (generateSigningKey)\nmain() : () → Bool ←\n  key ← generateSigningKey()\n  key = key",
            "equality cannot disclose Secret",
        ),
        (
            "use std.crypto (generateSigningKey)\nmain() : () → String ← serializeSorted(generateSigningKey())",
            "serializeSorted cannot disclose Secret",
        ),
    ];
    for (body, expected) in errors {
        fs::write(&source, body).unwrap();
        let error = (|| {
            let project = Project::load(&source)?;
            let linked = project.link()?;
            linked.ordered_plan().map(|_| ())
        })()
        .unwrap_err();
        assert!(error.contains(expected), "{error}");
    }
}
