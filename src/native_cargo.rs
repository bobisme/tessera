//! Link selected maintained Rust libraries into the generated executable.
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

pub(crate) fn compile(
    work: &Path,
    components: &BTreeSet<&str>,
) -> Result<Option<(PathBuf, Output)>, String> {
    let features = [
        ("loopback_network", "network"),
        ("sha256", "sha256"),
        ("seeded_random", "seeded_random"),
        ("sqlite_journal", "sqlite_journal"),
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
