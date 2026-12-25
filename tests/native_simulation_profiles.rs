#![cfg(all(target_os = "linux", target_env = "gnu", target_arch = "x86_64"))]

use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

#[path = "support/clean_cpu.rs"]
mod clean_cpu;
#[path = "support/fake_clock.rs"]
mod fake_clock;

const SCHEDULE: &str = "tests/fixtures/native-simulation/schedule.tes";
const SIMULATED_CLOCK: &str = include_str!("fixtures/time/simulated-clock.tes");
/// A scenario cannot grant `wallNow`, but its world has a wall clock.
const SCENARIO: &str = "use std.io (printOrFail)
use std.time (milliseconds, sleep)

main() : () → Unit ←
  _ ← sleep(milliseconds(1))
  printOrFail(\"woke\")

sim \"the wall clock is virtual\"
  setup
    sim.model(\"process/1\")
    sim.model(\"virtual-monotonic/1\")
    sim.grantStdout()
    sim.grantTimer()
    sim.epoch(-5)
  run
    first ← main()
  expect
    sim.wallNow() = 999995
";
const FAILURE: &str = "tests/fixtures/native-simulation/failure.tes";

fn tessera() -> Command {
    Command::new(env!("CARGO_BIN_EXE_tessera"))
}

fn build(source: &Path, binary: &Path, profile: &str) -> Value {
    let output = tessera()
        .args(["build", "--backend", "rust"])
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

fn transcript_path(traces: &Path, name: &str, isolated: bool) -> String {
    let root = if isolated {
        Path::new("/transcripts")
    } else {
        traces
    };
    root.join(name).to_str().unwrap().to_owned()
}

fn profile_command(binary: &Path, inventory: &Value, traces: &Path, isolated: bool) -> Command {
    if isolated {
        clean_cpu::command_with_transcripts(binary, inventory, traces)
    } else {
        deployed(binary)
    }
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
    assert!(inventory.get("network").is_none());
    assert_eq!(
        inventory["transcripts"],
        json!({
            "read": "--replay FILE",
            "create": (profile == "simulation").then_some("--record FILE"),
        })
    );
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
    seeded_failure(true);
    reject_unsupported_profiles();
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
    assert!(production_inventory.get("transcripts").is_none());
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
    let failure_fixture = source.path().join("failure.tes");
    fs::copy(FAILURE, &failure_fixture).unwrap();
    let changed_inventory = build(&failure_fixture, &changed, "replay");
    assert_virtual_inventory(&changed_inventory, "replay");
    source.close().unwrap();

    let traces = tempfile::tempdir().unwrap();
    let trace_arg = |name: &str| transcript_path(traces.path(), name, isolated);
    let launch = |binary: &Path, inventory: &Value| {
        profile_command(binary, inventory, traces.path(), isolated)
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
    assert_eq!(
        failure(run("45", "first"))["operation"],
        "simulation.transcript"
    );
    assert_eq!(
        saved,
        fs::read_to_string(traces.path().join("first")).unwrap()
    );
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
    if isolated {
        let outside = failure(explore(
            &mut launch(&sim, &inventory),
            "42",
            "/undeclared.trace",
        ));
        assert_eq!(outside["operation"], "simulation.transcript");
        assert!(
            outside["message"]
                .as_str()
                .unwrap()
                .contains("Read-only file system")
        );
        let missing_mount = failure(
            clean_cpu::command(&replay, &replay_inventory)
                .args(["--replay", &trace_arg("first")])
                .output()
                .unwrap(),
        );
        assert_eq!(missing_mount["operation"], "simulation.transcript");
        assert!(
            missing_mount["message"]
                .as_str()
                .unwrap()
                .contains("No such file")
        );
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
    let live_data = tempfile::tempdir().unwrap();
    let mut live = if isolated {
        clean_cpu::command_with_storage(&production, &production_inventory, live_data.path())
    } else {
        deployed(&production)
    };
    assert_eq!(
        failure(live.args(["--json", "--seed", "42"]).output().unwrap())["operation"],
        "launch"
    );
    for live_binding in ["--fs-root=/", "--network"] {
        assert_eq!(
            failure(
                launch(&sim, &inventory)
                    .args(["--seed", "42", live_binding])
                    .output()
                    .unwrap()
            )["operation"],
            "simulation.launch"
        );
    }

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
    seeded_failure(false);
}

fn seeded_failure(isolated: bool) {
    let source = tempfile::tempdir().unwrap();
    let path = source.path().join("failure.tes");
    fs::copy(FAILURE, &path).unwrap();
    let deploy = tempfile::tempdir().unwrap();
    let binary = deploy.path().join("failure");
    let inventory = build(&path, &binary, "simulation");
    assert_virtual_inventory(&inventory, "simulation");
    source.close().unwrap();
    let traces = tempfile::tempdir().unwrap();
    let trace_arg = |name: &str| transcript_path(traces.path(), name, isolated);
    let run = |seed, record, write| {
        let record = trace_arg(record);
        let mut command = profile_command(&binary, &inventory, traces.path(), isolated);
        command.args([
            "--seed",
            seed,
            "--record",
            &record,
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
    let transcript = fs::read_to_string(traces.path().join("fault")).unwrap();
    assert!(transcript.contains("Err(DiskFull)"));
    assert!(transcript.contains("Ok(Text(\"original\"))"));
    let replay = failure(
        profile_command(&binary, &inventory, traces.path(), isolated)
            .args(["--replay", &trace_arg("fault")])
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
        !fs::read_to_string(traces.path().join("denied"))
            .unwrap()
            .contains("fs.replace_atomic")
    );
}

#[test]
fn unsupported_profiles_publish_no_binary() {
    reject_unsupported_profiles();
}

fn reject_unsupported_profiles() {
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

/// Simulated and replayed programs answer from a virtual clock. The preloaded
/// one shows that they never read the system's, whatever time it is.
#[test]
fn simulated_clocks_never_read_the_system_clock() {
    const TIMES: [&str; 2] = ["1766443200 123456789", "-9223372037 145224191"];
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("main.tes");
    fs::write(&path, SIMULATED_CLOCK).unwrap();
    let [simulate, replay, production] = ["simulation", "replay", "production"].map(|profile| {
        let binary = dir.path().join(profile);
        build(&path, &binary, profile);
        binary
    });
    let clock = fake_clock::FakeClock::new(dir.path());
    let at = |time: &str, command: &mut Command| {
        clock.set(command, time);
        (command.output().unwrap(), clock.log())
    };
    let trace = |at: usize| dir.path().join(format!("trace-{at}"));
    let mut runs = Vec::new();
    for (i, time) in TIMES.into_iter().enumerate() {
        let mut command = deployed(&simulate);
        command.args(["--seed", "42", "--record"]).arg(trace(i));
        command.args(["--stdout", "--timer", "--clock-wall"]);
        let (output, log) = at(time, &mut command);
        assert_success(&output);
        assert_eq!(output.stdout, "⟨result: 1000000⟩\n".as_bytes());
        assert!(!log.contains('r'), "{log}");
        // Replay at the other time.
        for binary in [&simulate, &replay] {
            let mut command = deployed(binary);
            let command = command.arg("--replay").arg(trace(i));
            let (replayed, log) = at(TIMES[1 - i], command);
            assert_eq!(replayed, output);
            assert!(!log.contains('r'), "{log}");
        }
        runs.push(fs::read(trace(i)).unwrap());
    }
    assert_eq!(runs[0], runs[1]);

    let scenario = dir.path().join("scenario.tes");
    fs::write(&scenario, SCENARIO).unwrap();
    let [first, second] = TIMES.map(|time| {
        let (output, log) = at(time, tessera().arg("sim").arg(&scenario).arg("--json"));
        assert_success(&output);
        assert!(!log.contains('r'), "{log}");
        output.stdout
    });
    assert_eq!(first, second);

    // The same preload does reach a program that reads the system clock.
    let mut live = deployed(&production);
    live.args(["--stdout", "--timer", "--clock-wall", "--json"]);
    let (output, log) = at(TIMES[0], &mut live);
    assert_success(&output);
    assert_eq!(
        output.stdout,
        "Timestamp(1766443200123456789ns)\n⟨result: 1⟩\n".as_bytes()
    );
    assert_eq!(log.matches('r').count(), 2, "{log}");
}
