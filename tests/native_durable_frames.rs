use std::{
    fs,
    path::Path,
    process::{Command, Output},
};
use tessera::{
    FailureClass,
    composite::CpuArtifact,
    modules::{EffectBindings, EffectGrants, Project, Timestamp, VirtualClock, VirtualProvider},
};

const SOURCE: &str = include_str!("fixtures/durable/native-timers.tes");
const INPUT: &str = r#"[9007199254740993,{"amount":7,"delay":5,"sample":-0.0}]"#;

const DRIVER: &str = r#"
use std::{env, fs, process::ExitCode};

fn run() -> Result<(), NativeFailure> {
    let args: Vec<_> = env::args().skip(1).collect();
    let step = match args[0].as_str() {
        "start" => start(&args[1])?,
        "resume" => resume(&fs::read("state").unwrap())?,
        "validate" => {
            println!("{}", validate_state(&fs::read("state").unwrap())?);
            return Ok(());
        }
        _ => panic!("unknown test command"),
    };
    match step {
        FrameStep::Park { state, delay_ns, operation_id, warnings } => {
            fs::write("state", state).unwrap();
            println!("park {operation_id} {delay_ns}");
            for warning in warnings {
                eprintln!("{warning}");
            }
        }
        FrameStep::Complete { output, warnings } => {
            println!("{output}");
            for warning in warnings {
                eprintln!("{warning}");
            }
        }
    }
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{}", error.json());
            ExitCode::FAILURE
        }
    }
}
"#;

fn deploy(artifact: CpuArtifact, build: &Path, destination: &Path) {
    fs::write(build.join("report.rs"), artifact.rust + DRIVER).unwrap();
    fs::write(
        build.join("Cargo.toml"),
        include_str!("../src/native_cargo/Cargo.toml"),
    )
    .unwrap();
    fs::write(
        build.join("Cargo.lock"),
        include_str!("../src/native_cargo/Cargo.lock"),
    )
    .unwrap();
    let output = Command::new(env!("CARGO"))
        .current_dir(build)
        .env("CARGO_TARGET_DIR", build.join("target"))
        .env("CARGO_PROFILE_DEV_DEBUG", "0")
        .env("CARGO_INCREMENTAL", "0")
        .args([
            "build",
            "--offline",
            "--locked",
            "-j2",
            "--features",
            "durable_frames",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    fs::copy(
        build
            .join("target/debug")
            .join(format!("report{}", std::env::consts::EXE_SUFFIX)),
        destination,
    )
    .unwrap();
}

fn run(binary: &Path, args: &[&str]) -> Output {
    Command::new(binary)
        .current_dir(binary.parent().unwrap())
        .env_clear()
        .args(args)
        .output()
        .unwrap()
}

fn ok(output: &Output) -> &str {
    assert!(output.status.success(), "{output:?}");
    std::str::from_utf8(&output.stdout).unwrap().trim_end()
}

fn failed(output: Output, class: &str, message: &str) {
    assert!(!output.status.success(), "{output:?}");
    let failure: serde_json::Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(failure["class"], class);
    assert!(
        failure["message"].as_str().unwrap().contains(message),
        "{failure}"
    );
}

#[test]
fn standalone_processes_continue_from_checked_frames_without_replaying_the_prefix() {
    let deployment = tempfile::tempdir().unwrap();
    let binary = deployment.path().join("frame");
    let upgraded = deployment.path().join("upgraded");
    let expected = {
        let build = tempfile::tempdir().unwrap();
        let entry = build.path().join("entry.tes");
        fs::write(&entry, SOURCE).unwrap();
        let linked = Project::load(&entry).unwrap().link().unwrap();
        let plan = linked.scalar_plan().unwrap();
        let artifact = plan.durable_cpu_artifact("example", 1).unwrap();
        assert!(artifact.runtime_components.contains("durable_native_frame"));
        assert!(!artifact.runtime_components.contains("ordered_bindings"));
        deploy(artifact, build.path(), &binary);
        fs::write(&entry, SOURCE.replace("debt + 2", "debt + 3")).unwrap();
        let changed = Project::load(&entry).unwrap().link().unwrap();
        let changed = changed.scalar_plan().unwrap();
        assert_eq!(
            plan.durable_plan("example", 1)
                .unwrap()
                .schema()
                .schema_identity(),
            changed
                .durable_plan("example", 1)
                .unwrap()
                .schema()
                .schema_identity()
        );
        deploy(
            changed.durable_cpu_artifact("example", 1).unwrap(),
            build.path(),
            &upgraded,
        );
        let grants = EffectGrants::default().timer();
        let mut provider =
            VirtualProvider::default().with_clock(VirtualClock::new(Timestamp::from_unix_nanos(0)));
        plan.run_entry(
            INPUT,
            false,
            &mut EffectBindings::new(&mut provider, &grants, &grants, &grants),
        )
        .unwrap()
        .0
        // Drop the build directory, source, generated Rust, and build dependencies.
    };

    let started = run(&binary, &["start", INPUT]);
    assert_eq!(ok(&started), "park waitOne 5");
    assert!(String::from_utf8_lossy(&started.stderr).contains("unused Result"));
    let path = deployment.path().join("state");
    let first = fs::read(&path).unwrap();
    assert_eq!(ok(&run(&binary, &["validate"])), "waitOne");
    failed(
        run(&upgraded, &["resume"]),
        "diagnostic",
        "incompatible durable frame format or program",
    );
    assert_eq!(fs::read(&path).unwrap(), first);

    let resumed = run(&binary, &["resume"]);
    assert_eq!(ok(&resumed), "park waitTwo 9000000");
    assert!(
        resumed.stderr.is_empty(),
        "prefix warning replayed: {resumed:?}"
    );
    let second = fs::read(&path).unwrap();
    assert_ne!(first, second);
    let completed = run(&binary, &["resume"]);
    assert_eq!(ok(&completed), expected);
    assert!(completed.stderr.is_empty());

    fs::write(&path, &second[..second.len() - 1]).unwrap();
    failed(
        run(&binary, &["resume"]),
        "diagnostic",
        "damaged durable frame",
    );
    let mut corrupted = second;
    let digit = corrupted.iter().rposition(|byte| *byte == b'9').unwrap();
    corrupted[digit] = b'8';
    fs::write(&path, corrupted).unwrap();
    failed(
        run(&binary, &["validate"]),
        "diagnostic",
        "damaged durable frame",
    );

    failed(
        run(
            &binary,
            &["start", r#"[-1,{"amount":7,"delay":5,"sample":0.0}]"#],
        ),
        "returned_error",
        "rejected",
    );
    failed(
        run(
            &binary,
            &["start", r#"[1,{"amount":7,"delay":-1,"sample":0.0}]"#],
        ),
        "precondition",
        "sleep duration is negative",
    );
    assert_eq!(
        ok(&run(
            &binary,
            &[
                "start",
                r#"[1,{"amount":9223372036854775807,"delay":5,"sample":0.0}]"#
            ]
        )),
        "park waitOne 5"
    );
    failed(
        run(&binary, &["resume"]),
        "resource_limit",
        "this Int needs more than 64 bits",
    );
}

#[test]
fn artifact_entry_refuses_ineligible_effects_and_package_timer_denial() {
    let linked = Project::load("tests/fixtures/durable/reject-effect.tes")
        .unwrap()
        .link()
        .unwrap();
    let error = linked
        .scalar_plan()
        .unwrap()
        .durable_cpu_artifact("example", 1)
        .err()
        .expect("unclassified effect rejected");
    assert_eq!(error.class, FailureClass::UnsupportedTarget);
    assert!(error.message.contains("unclassified effect"));

    let package = tempfile::tempdir().unwrap();
    fs::create_dir(package.path().join("src")).unwrap();
    fs::write(package.path().join("src/main.tes"), SOURCE).unwrap();
    fs::write(
        package.path().join("tessera.toml"),
        "[package]\nname='fixture'\nversion='1.0.0'\n[grants]\nstdout=true\n",
    )
    .unwrap();
    let linked = Project::load(package.path()).unwrap().link().unwrap();
    let error = linked
        .scalar_plan()
        .unwrap()
        .durable_cpu_artifact("example", 1)
        .err()
        .expect("missing package timer authority rejected");
    assert!(error.message.contains("time.timer"), "{error}");
}
