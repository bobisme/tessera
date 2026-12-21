#![cfg(all(target_os = "linux", target_env = "gnu", target_arch = "x86_64"))]

use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

#[path = "support/clean_cpu.rs"]
mod clean_cpu;

const SCHEDULE: &str = "tests/fixtures/native-simulation/schedule.tes";
const FAILURE: &str = "tests/fixtures/native-simulation/failure.tes";

fn tessera() -> Command {
    Command::new(env!("CARGO_BIN_EXE_tessera"))
}

fn build(source: &Path, binary: &Path, profile: &str) -> Value {
    let output = tessera()
        .arg("build")
        .arg(source)
        .arg("-o")
        .arg(binary)
        .args(["--profile", profile, "--dependency-inventory", "--json"])
        .output()
        .unwrap();
    assert_success(&output);
    serde_json::from_slice(&output.stdout).unwrap()
}

fn deployed(binary: &Path) -> Command {
    let mut command = Command::new(binary);
    command.current_dir(binary.parent().unwrap()).env_clear();
    command
}

fn assert_success(output: &Output) {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn failure(output: Output) -> Value {
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    serde_json::from_slice(&output.stderr).unwrap()
}

fn explore(command: &mut Command, seed: &str, record: &str) -> Output {
    command
        .args([
            "--seed",
            seed,
            "--record",
            record,
            "--stdout",
            "--timer",
            "--read=state",
            "--write=state",
            "--file",
            "state",
            "original",
        ])
        .output()
        .unwrap()
}

fn assert_virtual_inventory(inventory: &Value, profile: &str) {
    assert_eq!(inventory["profile"], profile);
    assert_eq!(inventory["storage"], json!([]));
    assert_eq!(inventory["external_services"], json!([]));
    let components = inventory["runtime_components"].as_array().unwrap();
    assert!(components.contains(&json!("standalone_simulation_replay")));
    assert!(components.contains(&json!("virtual_effects")));
    for live in [
        "directory_atomic_replacement",
        "process_stdout",
        "system_clock",
        "loopback_network",
    ] {
        assert!(!components.contains(&json!(live)));
    }
}

#[test]
fn cargo_linked_simulation_replays_scoped_file_reads() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("digest.tes");
    fs::write(
        &source,
        r#"use std.fs as fs
main() : () → Result String IOError ←
  bytes ← fs.withFile("state", ReadOnly, file ↦ fs.readUpTo(3, file))?
  Ok(sha256Hex(bytes))
"#,
    )
    .unwrap();
    let binary = dir.path().join("digest");
    let inventory = build(&source, &binary, "simulation");
    assert_virtual_inventory(&inventory, "simulation");
    assert!(
        inventory["runtime_components"]
            .as_array()
            .unwrap()
            .contains(&json!("sha256"))
    );
    fs::remove_file(source).unwrap();
    fs::write(dir.path().join("state"), "host").unwrap();
    let recorded = deployed(&binary)
        .args([
            "--seed",
            "1",
            "--record",
            "trace",
            "--read=state",
            "--file",
            "state",
            "abcd",
        ])
        .output()
        .unwrap();
    assert_success(&recorded);
    assert!(
        String::from_utf8_lossy(&recorded.stdout)
            .contains("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
    );
    let replay = || {
        deployed(&binary)
            .args(["--replay", "trace"])
            .output()
            .unwrap()
    };
    let output = replay();
    assert_success(&output);
    assert_eq!(recorded.stdout, output.stdout);
    let trace = dir.path().join("trace");
    let text = fs::read_to_string(&trace).unwrap();
    assert!(text.contains("file.release"));
    fs::write(trace, text.replacen("file.pull", "wrong.pull", 1)).unwrap();
    let error = failure(replay());
    assert!(
        error["message"]
            .as_str()
            .unwrap()
            .contains("file.pull differs"),
        "{error}"
    );
}

#[test]
fn compiled_profiles_explore_and_require_exact_causality() {
    schedule(false);
}

#[test]
#[ignore = "release gate: requires bubblewrap and unprivileged namespaces"]
fn compiled_profiles_run_in_clean_cpu_namespace() {
    schedule(true);
}

fn schedule(isolated: bool) {
    let source = tempfile::tempdir().unwrap();
    let path = source.path().join("main.tes");
    fs::copy(SCHEDULE, &path).unwrap();
    let deploy = tempfile::tempdir().unwrap();
    let sim = deploy.path().join("simulate");
    let replay = deploy.path().join("replay");
    let production = deploy.path().join("production");
    let inventory = build(&path, &sim, "simulation");
    assert_virtual_inventory(&inventory, "simulation");
    let replay_inventory = build(&path, &replay, "replay");
    assert_virtual_inventory(&replay_inventory, "replay");
    let production_inventory = build(&path, &production, "production");
    assert!(
        !production_inventory["runtime_components"]
            .as_array()
            .unwrap()
            .contains(&json!("standalone_simulation_replay"))
    );
    assert!(
        !fs::read(&production)
            .unwrap()
            .windows(b"simulation.replay".len())
            .any(|bytes| bytes == b"simulation.replay")
    );
    let changed = deploy.path().join("changed");
    let changed_inventory = build(Path::new(FAILURE), &changed, "replay");
    drop(source);

    let traces = tempfile::tempdir().unwrap();
    let trace_arg = |name: &str| {
        if isolated {
            format!("/transcripts/{name}")
        } else {
            traces.path().join(name).display().to_string()
        }
    };
    let launch = |binary: &Path, inventory: &Value| {
        if isolated {
            clean_cpu::command_with_transcripts(binary, inventory, traces.path())
        } else {
            deployed(binary)
        }
    };
    let host_state = deploy.path().join("state");
    fs::write(&host_state, "host sentinel").unwrap();
    let run = |seed, name| explore(&mut launch(&sim, &inventory), seed, &trace_arg(name));
    let first = run("42", "first");
    assert_success(&first);
    assert_eq!(first.stdout, "⟨result: Ok(\"left\")⟩\n".as_bytes());
    assert!(first.stderr.is_empty());
    let saved = fs::read_to_string(traces.path().join("first")).unwrap();
    assert!(saved.contains("task.dispatch"));
    assert!(saved.contains("time.sleep_until"));
    assert!(saved.contains("3600000000000"));
    assert!(saved.contains("io.stdout \"left\""));
    assert!(saved.contains("io.stdout \"right\""));
    let repeated = run("42", "same");
    assert_success(&repeated);
    assert_eq!(first.stdout, repeated.stdout);
    assert_eq!(
        saved,
        fs::read_to_string(traces.path().join("same")).unwrap()
    );
    let other = run("45", "other");
    assert_success(&other);
    assert_eq!(other.stdout, "⟨result: Ok(\"right\")⟩\n".as_bytes());
    let alternate = fs::read_to_string(traces.path().join("other")).unwrap();
    let first_dispatch = |text: &str| {
        text.lines()
            .find(|line| line.contains("task.dispatch"))
            .unwrap()
            .to_owned()
    };
    assert_ne!(first_dispatch(&saved), first_dispatch(&alternate));
    assert_eq!(fs::read_to_string(&host_state).unwrap(), "host sentinel");
    let absent = failure(
        launch(&sim, &inventory)
            .args(["--seed", "42", "--stdout", "--timer", "--read=state"])
            .output()
            .unwrap(),
    );
    assert!(absent["message"].as_str().unwrap().contains("NotFound"));

    for (binary, inventory) in [(&sim, &inventory), (&replay, &replay_inventory)] {
        let result = launch(binary, inventory)
            .args(["--replay", &trace_arg("first")])
            .output()
            .unwrap();
        assert_success(&result);
        assert_eq!(first.stdout, result.stdout);
    }
    assert_eq!(
        failure(
            launch(&replay, &replay_inventory)
                .args(["--seed", "42"])
                .output()
                .unwrap()
        )["operation"],
        "simulation.launch"
    );
    assert_eq!(
        failure(
            deployed(&production)
                .args(["--json", "--seed", "42"])
                .output()
                .unwrap()
        )["operation"],
        "launch"
    );
    assert_eq!(
        failure(
            launch(&sim, &inventory)
                .args(["--seed", "42", "--fs-root=/"])
                .output()
                .unwrap()
        )["operation"],
        "simulation.launch"
    );

    for (name, transcript, reason) in [
        (
            "dispatch",
            saved.replacen("task.dispatch", "task.impossible", 1),
            "task.dispatch differs",
        ),
        (
            "write",
            saved.replacen(
                "fs.replace_atomic (\"state\"",
                "fs.replace_atomic (\"other\"",
                1,
            ),
            "fs.replace_atomic differs",
        ),
        (
            "short",
            saved
                .lines()
                .take(saved.lines().count() - 1)
                .collect::<Vec<_>>()
                .join("\n")
                + "\n",
            "missing event",
        ),
        ("extra", saved.clone() + "extra\n", "trailing events"),
    ] {
        fs::write(traces.path().join(name), transcript).unwrap();
        let error = failure(
            launch(&replay, &replay_inventory)
                .args(["--replay", &trace_arg(name)])
                .output()
                .unwrap(),
        );
        assert_eq!(error["operation"], "simulation.replay");
        assert!(
            error["message"].as_str().unwrap().contains(reason),
            "{error}"
        );
    }
    let incompatible = failure(
        launch(&changed, &changed_inventory)
            .args(["--replay", &trace_arg("first")])
            .output()
            .unwrap(),
    );
    assert!(
        incompatible["message"]
            .as_str()
            .unwrap()
            .contains("build identity")
    );
}

#[test]
fn seeded_failure_is_reproducible_and_grant_denial_never_dispatches() {
    let dir = tempfile::tempdir().unwrap();
    let binary = dir.path().join("failure");
    build(Path::new(FAILURE), &binary, "simulation");
    let run = |seed, record, write| {
        let mut command = deployed(&binary);
        command.args([
            "--seed",
            seed,
            "--record",
            record,
            "--input",
            r#"["state"]"#,
            "--faults",
            "--file",
            "state",
            "original",
            "--read=state",
        ]);
        if write {
            command.arg("--write=state");
        }
        command.output().unwrap()
    };
    let broken = failure(run("2", "fault", true));
    assert!(
        broken["message"].as_str().unwrap().contains("DiskFull"),
        "{broken}"
    );
    let transcript = fs::read_to_string(dir.path().join("fault")).unwrap();
    assert!(transcript.contains("Err(DiskFull)"));
    assert!(transcript.contains("Ok(Text(\"original\"))"));
    let replay = failure(
        deployed(&binary)
            .args(["--replay", "fault"])
            .output()
            .unwrap(),
    );
    assert_eq!(broken, replay);
    let ok = run("1", "success", true);
    assert_success(&ok);
    assert!(String::from_utf8_lossy(&ok.stdout).contains("virtual replacement"));
    let denied = failure(run("2", "denied", false));
    assert!(denied["message"].as_str().unwrap().contains("Denied"));
    assert!(
        !fs::read_to_string(dir.path().join("denied"))
            .unwrap()
            .contains("fs.replace_atomic")
    );
}

#[test]
fn unsupported_profiles_publish_no_binary() {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("out");
    for (source, extra) in [
        (SCHEDULE, &["--target", "cuda"][..]),
        ("examples/packages/http-service/src/worker.tes", &[][..]),
    ] {
        let output = tessera()
            .args(["build", source, "--profile", "simulation", "--json", "-o"])
            .arg(&bin)
            .args(extra)
            .output()
            .unwrap();
        assert_eq!(failure(output)["class"], "unsupported_target");
        assert!(!bin.exists());
    }
}
