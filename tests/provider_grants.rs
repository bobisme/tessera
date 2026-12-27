use std::{
    fs,
    path::Path,
    process::{Command, Stdio},
};
use tessera::{
    FailureClass,
    modules::{EffectBindings, EffectGrants, Project, StreamProvider, VirtualProvider},
    observe::{
        CapturePolicy, Classification, Grant::Metadata, Mode, coverage::OrderedScalarCoverage,
    },
};

const APP: &str = include_str!("fixtures/provider-grants/app.tes");
const WORKER: &str = include_str!("fixtures/provider-grants/worker.tes");

fn write_package(root: &Path, manifest: &str, entry: &str, body: &str) {
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join("tessera.toml"), manifest).unwrap();
    fs::write(root.join("src").join(entry), body).unwrap();
}

#[test]
fn opaque_factories_keep_declared_effects_and_package_restrictions_through_aliases() {
    let dir = tempfile::tempdir().unwrap();
    let app = dir.path().join("app");
    let issuer = dir.path().join("issuer");
    write_package(
        &app,
        "[package]\nname='app'\nversion='1.0.0'\n[dependencies]\nissuer={path='../issuer'}",
        "main.tes",
        "use issuer (Ticket as Alias, issue as open)\n\
         main(path: String) → ⟨ticket: Alias ∥ admitted: Bool⟩ ← open(path)",
    );
    let manifest = "[package]\nname='issuer'\nversion='1.0.0'\n[grants]\nreads=['allowed']";
    let source = r#"use std.fs (tryReadText)
pub opaque type Receipt ← Receipt(Result String IOError)
pub issue(path: String) → ⟨ticket: Receipt ∥ admitted: Bool⟩
  effects
    fs.read
  ←
    outcome ← tryReadText(path)
    ⟨ticket: Receipt(outcome) ∥ admitted: isOk(outcome)⟩
pub type Ticket ← Receipt
"#;
    write_package(&issuer, manifest, "lib.tes", source);
    let allowed = "[issuer]\nuses = ['fs.read']\n";
    fs::write(app.join("tessera.permissions.toml"), allowed).unwrap();
    let project = Project::load(&app).unwrap();
    let linked = project.link().unwrap();
    let plan = linked.ordered_plan().unwrap().unwrap();
    let grants = EffectGrants::default().read("allowed").read("denied");
    let mut world = VirtualProvider::default()
        .with_file("allowed", "visible only inside the provider")
        .with_file("denied", "must not be admitted");
    let mut bindings = EffectBindings::new(&mut world, &grants, &grants, &grants);
    for (raw, expected) in [
        (
            r#"["allowed"]"#,
            "⟨result: ⟨ticket: <opaque Receipt> ∥ admitted: true⟩⟩",
        ),
        (
            r#"["denied"]"#,
            "⟨result: ⟨ticket: <opaque Receipt> ∥ admitted: false⟩⟩",
        ),
    ] {
        assert_eq!(plan.run(raw, false, &mut bindings).unwrap().0, expected);
        assert_eq!(
            plan.reference(raw, false, &mut bindings).unwrap().0,
            expected
        );
    }
    write_package(
        &issuer,
        manifest,
        "lib.tes",
        &source.replace("    fs.read\n", ""),
    );
    let error = Project::load(&app).unwrap_err();
    assert!(
        error.contains("effects bound") && error.contains("fs.read"),
        "{error}"
    );
}

#[test]
fn conditional_reads_distinguish_missing_support_denial_and_virtual_contents() {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("app.tes");
    fs::write(&entry, APP).unwrap();
    fs::write(dir.path().join("worker.tes"), WORKER).unwrap();
    let linked = Project::load(entry.to_str().unwrap())
        .unwrap()
        .link()
        .unwrap();
    let plan = linked.ordered_plan().unwrap().unwrap();

    let allowed = EffectGrants::default().read("data");
    let empty = EffectGrants::default();
    let mut no_files = StreamProvider::<Vec<u8>>::new(None);
    let mut bindings = EffectBindings::new(&mut no_files, &allowed, &allowed, &allowed);
    let error = plan
        .run(r#"[false, "data"]"#, false, &mut bindings)
        .unwrap_err();
    assert_eq!(error.class, FailureClass::MissingProvider);
    assert_eq!(error.operation.as_deref(), Some("fs.read"));
    assert!(
        error
            .declaration
            .unwrap()
            .file
            .unwrap()
            .ends_with("worker.tes")
    );

    for (operator, package, delegated) in [
        (&empty, &allowed, &allowed),
        (&allowed, &empty, &allowed),
        (&allowed, &allowed, &empty),
    ] {
        // The virtual object exists; all three allowlists must permit it.
        let mut world = VirtualProvider::default().with_file("data", "virtual text");
        let mut bindings = EffectBindings::new(&mut world, operator, package, delegated);
        let false_input = r#"[false, "data"]"#;
        assert_eq!(
            plan.run(false_input, false, &mut bindings).unwrap().0,
            r#"⟨result: Ok("disabled")⟩"#
        );
        let true_input = r#"[true, "data"]"#;
        assert_eq!(
            plan.run(true_input, false, &mut bindings).unwrap().0,
            "⟨result: Err(Denied)⟩"
        );
        assert_eq!(
            plan.reference(true_input, false, &mut bindings).unwrap().0,
            "⟨result: Err(Denied)⟩"
        );
    }

    let mut world = VirtualProvider::default().with_file("data", "virtual text");
    let mut bindings = EffectBindings::new(&mut world, &allowed, &allowed, &allowed);
    assert_eq!(
        plan.run(r#"[true, "data"]"#, false, &mut bindings)
            .unwrap()
            .0,
        r#"⟨result: Ok("virtual text")⟩"#
    );
    assert_eq!(
        plan.run(r#"[true, "./data"]"#, false, &mut bindings)
            .unwrap()
            .0,
        "⟨result: Err(Denied)⟩"
    );
    let mut absent = VirtualProvider::default();
    let mut bindings = EffectBindings::new(&mut absent, &allowed, &allowed, &allowed);
    assert_eq!(
        plan.run(r#"[true, "data"]"#, false, &mut bindings)
            .unwrap()
            .0,
        "⟨result: Err(NotFound)⟩"
    );
}

#[test]
fn package_restriction_cannot_be_overridden_and_denied_operations_do_not_dispatch() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("app");
    write_package(
        &root,
        "[package]\nname = 'app'\nversion = '0.1.0'\n[dependencies]\nworker = { path = '../worker' }\n[grants]\nwrites = ['data']\nstdout = true\n",
        "main.tes",
        "use worker (store)\nuse std.io (tryPrint)\nmain(path: String) → ⟨write: Result Unit IOError ∥ print: Result Unit IOError⟩ ← ⟨write: store(path) ∥ print: tryPrint(path)⟩\n",
    );
    write_package(
        &dir.path().join("worker"),
        "[package]\nname = 'worker'\nversion = '0.1.0'\n[grants]\nstdout = true\n",
        "lib.tes",
        "use std.fs (tryWriteText)\npub store(path) ← tryWriteText(path, \"changed\")\n",
    );
    let allowed = "[worker]\nuses = ['fs.write']\n";
    fs::write(root.join("tessera.permissions.toml"), allowed).unwrap();
    let linked = Project::load_package(&root).unwrap().link().unwrap();
    let plan = linked.ordered_plan().unwrap().unwrap();
    let grants = EffectGrants::default().write("data").stdout();
    let mut world = VirtualProvider::default().with_file("data", "original");
    let mut bindings = EffectBindings::new(&mut world, &grants, &grants, &grants);
    assert_eq!(
        plan.run(r#"["data"]"#, false, &mut bindings).unwrap().0,
        "⟨write: Err(Denied), print: Ok(())⟩"
    );
    assert_eq!(world.file("data"), Some("original"));
    assert_eq!(world.stdout(), "data\n");

    let mut strict_world = VirtualProvider::default().with_file("data", "original");
    let mut strict = EffectBindings::new(&mut strict_world, &grants, &grants, &grants)
        .with_requirements(tessera::modules::ProviderRequirements {
            preflight_grants: true,
            ..Default::default()
        });
    let failure = plan.run(r#"["data"]"#, false, &mut strict).unwrap_err();
    assert!(
        failure.message.contains("provider grant mismatch"),
        "{failure}"
    );
    assert_eq!(strict_world.file("data"), Some("original"));
    assert!(strict_world.stdout().is_empty());

    for mode in [Mode::Optimized, Mode::Reference] {
        let policy = CapturePolicy::new(Metadata, Metadata, Metadata, Metadata);
        let mut coverage =
            OrderedScalarCoverage::new(&plan, mode, policy, Classification::Public).unwrap();
        let mut stream = StreamProvider::new(Some(Vec::<u8>::new()));
        let mut bindings = EffectBindings::new(&mut stream, &grants, &grants, &grants);
        let error = coverage
            .run(r#"["data"]"#, false, &mut bindings)
            .unwrap_err();
        assert_eq!(error.class, FailureClass::MissingProvider);
        assert_eq!(coverage.report().admission.attempts.value, 0);
        assert_eq!(coverage.report().entry_body.attempts.value, 0);

        let mut world = VirtualProvider::default().with_file("data", "original");
        let mut bindings = EffectBindings::new(&mut world, &grants, &grants, &grants);
        let output = coverage.run(r#"["data"]"#, false, &mut bindings).unwrap().0;
        assert_eq!(output, "⟨write: Err(Denied), print: Ok(())⟩");
        assert_eq!(world.file("data"), Some("original"));
        assert_eq!(world.stdout(), "data\n");

        let report = coverage.report();
        assert_eq!(report.admission.attempts.value, 1);
        assert_eq!(report.entry_body.successes.value, 1);
        assert_eq!(report.result_validation.successes.value, 1);
        for operation in ["tryWriteText", "tryPrint"] {
            let site = report
                .expression_sites
                .iter()
                .find(|site| site.operation == operation)
                .unwrap();
            assert_eq!(site.counts.attempts.value, 1);
            assert_eq!(site.counts.successes.value, 1);
        }
    }
}

#[test]
fn imported_io_callback_cannot_cross_a_pure_bound() {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("app.tes");
    fs::write(
        &entry,
        "use worker (fetch)\napply(callback, path) ← callback(path)\npub main(path)\n  effects\n  ← apply(fetch, path)\n",
    )
    .unwrap();
    fs::write(dir.path().join("worker.tes"), WORKER).unwrap();
    let Err(error) = Project::load(entry.to_str().unwrap()) else {
        panic!("accepted an effectful callback under an empty bound");
    };
    assert!(
        error.contains("effects bound") && error.contains("fs.read"),
        "{error}"
    );
}

#[test]
fn covered_preflight_precedes_effects_and_bare_denial_stops_later_actions() {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("app.tes");
    fs::write(
        &entry,
        r#"use std.fs (readText)
use std.io (printOrFail as print)

main(path: String)
  → Unit
  ←
    _ ← print("before")
    _ ← readText(path)
    print("after")
"#,
    )
    .unwrap();
    let linked = Project::load(entry.to_str().unwrap())
        .unwrap()
        .link()
        .unwrap();
    let plan = linked.ordered_plan().unwrap().unwrap();
    let grants = EffectGrants::default().stdout();
    let policy = CapturePolicy::new(Metadata, Metadata, Metadata, Metadata);
    for mode in [Mode::Optimized, Mode::Reference] {
        let mut coverage =
            OrderedScalarCoverage::new(&plan, mode, policy, Classification::Public).unwrap();
        let mut output = Vec::new();
        let mut stream = StreamProvider::new(Some(&mut output));
        let mut bindings = EffectBindings::new(&mut stream, &grants, &grants, &grants);
        let failure = coverage
            .run(r#"["data"]"#, false, &mut bindings)
            .unwrap_err();
        assert_eq!(failure.class, FailureClass::MissingProvider);
        assert!(output.is_empty());
        assert_eq!(coverage.report().expressions.reached, 0);

        let mut world = VirtualProvider::default().with_file("data", "original");
        let mut bindings = EffectBindings::new(&mut world, &grants, &grants, &grants);
        let failure = coverage
            .run(r#"["data"]"#, false, &mut bindings)
            .unwrap_err();
        assert_eq!(failure.class, FailureClass::HostOperation);
        assert_eq!(failure.operation.as_deref(), Some("readText"));
        assert_eq!(world.stdout(), "before\n");
        let report = coverage.report();
        assert_eq!(
            report.entry_body.failure_classes[&FailureClass::HostOperation].value,
            1
        );
        assert_eq!(report.result_validation.attempts.value, 0);
        let prints: Vec<_> = report
            .expression_sites
            .iter()
            .filter(|site| site.operation == "printOrFail")
            .map(|site| site.counts.attempts.value)
            .collect();
        assert_eq!(prints, [1, 0]);
    }
}

#[test]
fn cli_binds_stdout_explicitly_and_preflights_before_input_open() {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("app.tes");
    let input = dir.path().join("input.json");
    fs::write(
        &entry,
        "use std.io (tryPrint)\nmain(text: String) → Result Unit IOError ← tryPrint(text)\n",
    )
    .unwrap();
    let cli = |command: &str, extras: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_tessera"))
            .arg(command)
            .arg(&entry)
            .arg(&input)
            .args(extras)
            .stdin(Stdio::null())
            .output()
            .unwrap()
    };
    let missing = cli("run", &["--json"]);
    let error: serde_json::Value = serde_json::from_slice(&missing.stderr).unwrap();
    assert_eq!(error["class"], "missing_provider", "{error}");
    assert_eq!(error["operation"], "io.stdout", "{error}");
    assert!(missing.stdout.is_empty());

    fs::write(&input, r#"["explicit stream"]"#).unwrap();
    for command in ["run", "inspect"] {
        let output = cli(command, &["--stdout", "--json"]);
        assert!(output.status.success(), "{:?}", output.stderr);
        let stdout = String::from_utf8(output.stdout).unwrap();
        assert!(stdout.starts_with("explicit stream\n"), "{stdout}");
        assert!(stdout.ends_with("⟨result: Ok(())⟩\n"), "{stdout}");
    }
}

#[test]
fn cli_exits_unsuccessfully_for_returned_io_error() {
    let dir = tempfile::tempdir().unwrap();
    write_package(
        dir.path(),
        "[package]\nname = 'app'\nversion = '0.1.0'\n[grants]\nstdout = false\n",
        "main.tes",
        "use std.io (tryPrint)\nmain(text: String) → Result Unit IOError ← tryPrint(text)\n",
    );
    let input = dir.path().join("input.json");
    fs::write(&input, r#"["do not print"]"#).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .arg("run")
        .arg(dir.path())
        .arg(input)
        .args(["--stdout", "--json"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    let error: serde_json::Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(error["class"], "host_operation", "{error}");
    assert_eq!(error["operation"], "result", "{error}");
    assert_eq!(error["message"], "entry returned Err(Denied)", "{error}");
}
