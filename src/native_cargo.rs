//! Link selected maintained Rust libraries into the generated executable.
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};
use tessera::{ExecutionFailure, FailureClass};

#[cfg(all(
    test,
    feature = "durable-sqlite",
    target_os = "linux",
    target_env = "gnu",
    target_arch = "x86_64"
))]
#[path = "native_cargo/upgrade_tests.rs"]
mod upgrade_tests;

/// Bytes. Generated code can be as deeply nested as the program.
const RUSTC_STACK: &str = "268435456";

/// Compile generated Rust inside `work` and return the program's path.
pub(crate) fn program(
    work: &Path,
    code: &str,
    components: &BTreeSet<&'static str>,
    simulation: bool,
) -> Result<PathBuf, ExecutionFailure> {
    let file = work.join("report.rs");
    fs::write(&file, code).map_err(|e| e.to_string())?;
    let (bin, result, compiler) = if let Some((bin, result)) = compile(work, components)? {
        (bin, result, "cargo")
    } else {
        let bin = work.join("report");
        let mut rustc = Command::new("rustc");
        if simulation {
            rustc.args(["--cfg", "tessera_simulation"]);
        }
        let result = rustc
            .env("RUST_MIN_STACK", RUSTC_STACK)
            .args(["--edition", "2024", "-O", "-C", "target-cpu=native"])
            .arg(&file)
            .arg("-o")
            .arg(&bin)
            .output()
            .map_err(|e| format!("rustc: {e}"))?;
        (bin, result, "rustc")
    };
    if !result.status.success() {
        let message = String::from_utf8_lossy(&result.stderr).into_owned();
        if result.status.code().is_none() {
            return Err(ExecutionFailure::new(
                FailureClass::HostAbort,
                compiler,
                format!("{compiler} terminated ({})\n{message}", result.status),
            ));
        }
        return Err(message.into());
    }
    Ok(bin)
}

pub(crate) fn compile(
    work: &Path,
    components: &BTreeSet<&str>,
) -> Result<Option<(PathBuf, Output)>, String> {
    let features = [
        ("loopback_network", "network"),
        ("sha256", "sha256"),
        ("seeded_random", "seeded_random"),
        ("durable_native_frame", "durable_frames"),
        ("sqlite_journal", "sqlite_journal"),
        ("workflow_events", "workflow_events"),
        ("postgres_journal", "durable-postgres"),
    ]
    .into_iter()
    .filter_map(|(component, feature)| components.contains(component).then_some(feature))
    .collect::<Vec<_>>();
    if features.is_empty() {
        return Ok(None);
    }
    for (file, contents) in [
        ("Cargo.toml", include_str!("native_cargo/Cargo.toml")),
        ("Cargo.lock", include_str!("native_cargo/Cargo.lock")),
    ] {
        fs::write(work.join(file), contents).map_err(|error| format!("{file}: {error}"))?;
    }
    let flags = if components.contains("standalone_simulation_replay") {
        "-C target-cpu=native --cfg tessera_simulation"
    } else {
        "-C target-cpu=native"
    };
    let result = Command::new("cargo")
        .current_dir(work)
        .env_remove("CARGO_ENCODED_RUSTFLAGS")
        .env("RUSTFLAGS", flags)
        .env("RUST_MIN_STACK", RUSTC_STACK)
        .args(["build", "--offline", "--locked", "--release", "-j2"])
        .args([
            "--target",
            env!("TESSERA_REPLAY_TARGET"),
            "--target-dir",
            "build",
        ])
        .args(["--features", &features.join(",")])
        .output()
        .map_err(|error| format!("cargo: {error}"))?;
    let bin = work
        .join("build")
        .join(env!("TESSERA_REPLAY_TARGET"))
        .join("release")
        .join(format!("report{}", std::env::consts::EXE_SUFFIX));
    Ok(Some((bin, result)))
}

#[cfg(all(
    test,
    target_os = "linux",
    feature = "durable-postgres",
    feature = "durable-sqlite"
))]
#[path = "native_cargo/shared_worker.rs"]
mod shared_worker;

#[cfg(all(test, target_os = "linux", target_env = "gnu", target_arch = "x86_64"))]
#[test]
fn standalone_sqlite_reopens_after_removing_build_tree() {
    use tessera::composite::CpuArtifact;

    let work = tempfile::tempdir().unwrap();
    let deploy = tempfile::tempdir().unwrap();
    let mut artifact = CpuArtifact::default();
    assert!(
        compile(work.path(), &artifact.runtime_components)
            .unwrap()
            .is_none()
    );
    artifact.include_sqlite_journal();
    artifact.include_sqlite_journal();
    artifact.rust.push_str(
        r#"
fn main() {
    use journal::*;
    let arg = std::env::args().nth(1).unwrap();
    let path = arg.strip_prefix("--journal=").unwrap();
    let id = Identity { program: "sample", state_codec: "sample/1" };
    if std::env::args().nth(2).as_deref() == Some("--create") {
        let mut journal = Journal::create(path, id).unwrap();
        journal.commit(Transition {
            workflow_id: "order", expected_revision: 0, event_id: "start",
            event: b"start", state: b"waiting",
            commands: &[Command { operation_id: "notify", payload: b"message" }],
        }).unwrap();
    } else {
        let mut journal = Journal::open(path, id).unwrap();
        let recovered = journal.recover().unwrap();
        assert_eq!(recovered.workflows[0].state, b"waiting");
        assert_eq!(recovered.intents[0].operation_id, "notify");
    }
}
"#,
    );
    fs::write(work.path().join("report.rs"), artifact.rust).unwrap();
    let (bin, output) = compile(work.path(), &artifact.runtime_components)
        .unwrap()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let app = deploy.path().join("app");
    fs::copy(&bin, &app).unwrap();
    work.close().unwrap();
    let inventory =
        crate::native_inventory::report(&app, &app, &artifact.runtime_components, None, None)
            .unwrap();
    let inventory: serde_json::Value = serde_json::from_str(&inventory).unwrap();
    assert_eq!(inventory["storage"][0]["provider"], "sqlite");
    assert!(
        !inventory["system_libraries"]
            .to_string()
            .contains("libsqlite")
    );
    for args in [&["--create"][..], &[]] {
        let result = Command::new(&app)
            .current_dir(deploy.path())
            .env_clear()
            .arg("--journal=orders.db")
            .args(args)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
    }
}

#[cfg(all(test, target_os = "linux", target_env = "gnu", target_arch = "x86_64"))]
#[test]
fn standalone_workflow_events_resume_acknowledged_input() {
    use tessera::composite::CpuArtifact;

    let work = tempfile::tempdir().unwrap();
    let deploy = tempfile::tempdir().unwrap();
    let mut artifact = CpuArtifact::default();
    artifact.include_workflow_events();
    artifact.include_workflow_events();
    artifact.rust.push_str(
        r#"
fn main() {
    use journal::{Commit, Identity};
    use workflow_events::{Disposition, Input, Phase, Save, Store, WaitSpec, Wake};

    let identity = Identity { program: "orders", state_codec: "orders/1" };
    let path = "orders.db";
    let input = Input::Signal { wait_revision: 1, name: "approve".into(), payload: vec![42] };
    if std::env::args().nth(1).as_deref() == Some("create") {
        let mut store = Store::create(path, identity).unwrap();
        store.checkpoint(
            Save { workflow_id: "order", expected_revision: 0, event_id: "start",
                   now_unix_ns: 10, frame: b"order frame", commands: &[] },
            Some(WaitSpec { signal: Some("approve".into()), deadline_unix_ns: Some(20) }),
        ).unwrap();
        let receipt = store.deliver("order", "approval", 19, input).unwrap();
        assert_eq!(receipt.commit, Commit::Applied { revision: 2 });
        assert_eq!(receipt.disposition, Disposition::Signalled);
    } else {
        let mut store = Store::open(path, identity).unwrap();
        assert!(store.advance("order", 100).unwrap().is_none());
        let recovered = store.recover().unwrap();
        assert_eq!(recovered.workflows[0].frame, b"order frame");
        assert!(matches!(
            &recovered.workflows[0].phase,
            Phase::Ready { wait_revision: 1, wake: Wake::Signal { payload, .. } } if payload == &[42]
        ));
        assert_eq!(
            store.deliver("order", "approval", 100, input).unwrap().commit,
            Commit::AlreadyApplied { revision: 2 }
        );
    }
}
"#,
    );
    fs::write(work.path().join("report.rs"), artifact.rust).unwrap();
    let (bin, output) = compile(work.path(), &artifact.runtime_components)
        .unwrap()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let app = deploy.path().join("app");
    fs::copy(&bin, &app).unwrap();
    work.close().unwrap();
    for args in [&["create"][..], &[]] {
        let output = Command::new(&app)
            .args(args)
            .current_dir(deploy.path())
            .env_clear()
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[cfg(all(test, target_os = "linux", target_env = "gnu", target_arch = "x86_64"))]
#[test]
fn generated_durable_frames_resume_from_bundled_sqlite() {
    use tessera::modules::Project;

    let work = tempfile::tempdir().unwrap();
    let deploy = tempfile::tempdir().unwrap();
    let entry = work.path().join("entry.tes");
    fs::write(
        &entry,
        include_str!("../tests/fixtures/durable/native-timers.tes"),
    )
    .unwrap();
    let linked = Project::load(&entry).unwrap().link().unwrap();
    let mut artifact = linked
        .scalar_plan()
        .unwrap()
        .durable_cpu_artifact("orders", 1)
        .unwrap();
    artifact.include_sqlite_journal();
    artifact.rust.push_str(
        r##"
fn main() {
    use journal::{Command, Commit, Identity, Journal, Transition};

    let identity = Identity { program: PROGRAM_IDENTITY, state_codec: SCHEMA_IDENTITY };
    let mut args = std::env::args().skip(1);
    let phase = args.next().unwrap();
    let path = "orders.db";
    let (mut journal, expected_revision, step) = match phase.as_str() {
        "start" => (
            Journal::create(path, identity).unwrap(), 0,
            start(r#"[9007199254740993,{"amount":7,"delay":5,"sample":-0.0}]"#).unwrap(),
        ),
        "waitOne" | "waitTwo" => {
            let mut journal = Journal::open(path, identity).unwrap();
            let recovered = journal.recover().unwrap();
            let head = &recovered.workflows[0];
            let intent = recovered.intents.last().unwrap();
            assert_eq!(head.revision, intent.revision);
            assert_eq!(intent.operation_id, phase);
            assert_eq!(validate_state(&head.state).unwrap(), phase);
            let ns = u64::from_le_bytes(intent.payload.as_slice().try_into().unwrap());
            assert_eq!(ns, if phase == "waitOne" { 5 } else { 9_000_000 });
            (journal, head.revision, resume(&head.state).unwrap())
        }
        _ => panic!("unexpected fixture phase"),
    };
    let (state, intent, warnings) = match step {
        FrameStep::Park { state, delay_ns, operation_id, warnings } => {
            println!("{operation_id} {delay_ns}");
            (state, Some((operation_id, delay_ns.to_le_bytes())), warnings)
        }
        FrameStep::Complete { output, warnings } => {
            println!("{output}");
            (output.into_bytes(), None, warnings)
        }
    };
    let commands: Vec<_> = intent.iter().map(|(operation_id, payload)| Command {
        operation_id, payload,
    }).collect();
    assert_eq!(
        journal.commit(Transition {
            workflow_id: "order",
            expected_revision,
            event_id: &phase,
            event: phase.as_bytes(),
            state: &state,
            commands: &commands,
        }).unwrap(),
        Commit::Applied { revision: expected_revision + 1 },
    );
    if expected_revision == 0 {
        assert!(warnings.iter().any(|warning| warning.contains("unused Result")));
    } else {
        assert!(warnings.is_empty(), "prefix warning replayed: {warnings:?}");
    }
}
"##,
    );
    fs::write(work.path().join("report.rs"), artifact.rust).unwrap();
    let (bin, output) = compile(work.path(), &artifact.runtime_components)
        .unwrap()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let app = deploy.path().join("app");
    fs::copy(bin, &app).unwrap();
    work.close().unwrap();

    let inventory = crate::native_inventory::report(
        &app,
        &app,
        &artifact.runtime_components,
        None,
        Some("durable"),
    )
    .unwrap();
    let inventory: serde_json::Value = serde_json::from_str(&inventory).unwrap();
    assert_eq!(inventory["storage"][0]["provider"], "sqlite");
    assert!(
        !inventory["system_libraries"]
            .to_string()
            .contains("libsqlite")
    );
    for (phase, expected) in [
        ("start", "waitOne 5"),
        ("waitOne", "waitTwo 9000000"),
        (
            "waitTwo",
            "⟨result: Ok(⟨value: 9 ∥ first: () ∥ sample: -0⟩)⟩",
        ),
    ] {
        let output = Command::new(&app)
            .current_dir(deploy.path())
            .env_clear()
            .arg(phase)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            String::from_utf8(output.stdout).unwrap().trim_end(),
            expected
        );
    }
}
