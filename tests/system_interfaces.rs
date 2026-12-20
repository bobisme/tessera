use std::{
    fs,
    io::{self, Write},
    process::{Command, Stdio},
};
use tessera::{
    FailureClass,
    modules::{EffectBindings, EffectGrants, Linked, Project, StreamProvider, VirtualProvider},
};

const PROCESS: &str = include_str!("fixtures/system-interfaces/process.tes");
#[cfg(unix)]
const PATH: &str = include_str!("fixtures/system-interfaces/path.tes");
const STREAMS: &str = r#"use std.io (print, printError)
main() : () → ⟨out: Result Unit IOError ∥ err: Result Unit IOError⟩ ←
  ⟨out: print("out") ∥ err: printError("err")⟩
"#;

fn fixture(source: &str) -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("main.tes");
    fs::write(&path, source).unwrap();
    (dir, path)
}

fn linked(source: &str) -> (tempfile::TempDir, Linked) {
    let (dir, path) = fixture(source);
    let linked = Project::load(&path).unwrap().link().unwrap();
    (dir, linked)
}

#[test]
fn rooted_children_fail_and_relative_paths_need_no_provider() {
    let (_dir, linked) = linked(
        r#"use std.path (fromText, join, display)
main(child) : String → Result String IOError ←
  value ← join(fromText("parent"), fromText(child))?
  Ok(display(value))
"#,
    );
    let plan = linked.ordered_plan().unwrap().unwrap();
    let mut provider = StreamProvider::<Vec<u8>>::new(None);
    let grants = EffectGrants::default();
    let mut bindings = EffectBindings::new(&mut provider, &grants, &grants, &grants);
    for (raw, expected) in [
        (r#"["/absolute"]"#, "⟨result: Err(RootedChild)⟩"),
        (
            r#"["child"]"#,
            if cfg!(windows) {
                r#"⟨result: Ok("parent\\child")⟩"#
            } else {
                r#"⟨result: Ok("parent/child")⟩"#
            },
        ),
    ] {
        assert_eq!(plan.run(raw, false, &mut bindings).unwrap().0, expected);
    }
}

#[cfg(unix)]
#[test]
fn native_paths_keep_invalid_names_through_join_and_fs_dispatch() {
    use std::{ffi::OsString, os::unix::ffi::OsStringExt};
    let (_dir, linked) = linked(PATH);
    let plan = linked.ordered_plan().unwrap().unwrap();
    let original = OsString::from_vec(b"f\xff".to_vec());
    let child = OsString::from_vec(b"d\xfe".to_vec());
    let destination = OsString::from_vec(b"directory/d\xfe".to_vec());
    let allowed = EffectGrants::default()
        .args()
        .read_native(&original)
        .write_native(&original)
        .read_native(&destination)
        .write_native(&destination);
    let mut world = VirtualProvider::default()
        .with_args(vec![original.clone(), child])
        .with_native_file(&original, "original")
        .with_file("f�", "different file");
    let mut bindings = EffectBindings::new(&mut world, &allowed, &allowed, &allowed);
    let result = plan.run("", false, &mut bindings).unwrap().0;
    assert_eq!(
        result,
        r#"⟨result: Ok(⟨shown: "f�" ∥ original: Ok("original") ∥ displayRead: Err(Denied) ∥ write: Ok(()) ∥ move: Ok(()) ∥ moved: Ok("changed")⟩)⟩"#
    );
    assert_eq!(world.native_file(&original), None);
    assert_eq!(world.native_file(&destination), Some("changed"));
    assert_eq!(world.file("f�"), Some("different file"));
}

#[test]
fn cli_grants_process_inputs_and_stderr_separately() {
    let (_dir, path) = fixture(PROCESS);
    let launch = |grants: &[&str]| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_tessera"));
        command
            .args(["run"])
            .arg(&path)
            .args(grants)
            .args(["--json", "--", "--json", "two"])
            .env("TESSERA_PRESENT", "allowed")
            .env_remove("TESSERA_ABSENT")
            .env("TESSERA_DENIED", "must not appear")
            .stdin(Stdio::null());
        command.output().unwrap()
    };
    let grants = [
        "--args",
        "--env=TESSERA_PRESENT",
        "--env=TESSERA_ABSENT",
        "--stdout",
    ];
    let missing = launch(&grants);
    let failure: serde_json::Value = serde_json::from_slice(&missing.stderr).unwrap();
    assert_eq!(failure["class"], "missing_provider");
    assert_eq!(failure["operation"], "io.stderr");
    assert!(missing.stdout.is_empty());
    let mut all = grants.to_vec();
    all.push("--stderr");
    let success = launch(&all);
    assert!(success.status.success(), "{success:?}");
    assert_eq!(success.stderr, b"stderr line\n");
    assert_eq!(
        String::from_utf8(success.stdout).unwrap(),
        "stdout line\n⟨result: Ok(⟨count: 2 ∥ argument: Ok(\"--json\") ∥ shown: \"--json\" ∥ present: Ok(Some(\"allowed\")) ∥ absent: Ok(None) ∥ denied: Err(Denied) ∥ output: Ok(()) ∥ diagnostic: Ok(())⟩)⟩\n"
    );
}

#[cfg(unix)]
#[test]
fn cli_preserves_non_unicode_arguments_and_environment_values() {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
    let (_dir, path) = fixture(PROCESS);
    let result = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .arg("run")
        .arg(&path)
        .args([
            "--args",
            "--env=TESSERA_PRESENT",
            "--env=TESSERA_ABSENT",
            "--stdout",
            "--stderr",
            "--",
        ])
        .arg(OsStr::from_bytes(b"name-\xff"))
        .env("TESSERA_PRESENT", OsStr::from_bytes(b"value-\xfe"))
        .env_remove("TESSERA_ABSENT")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    let stdout = String::from_utf8(result.stdout).unwrap();
    assert!(
        stdout.contains(
            r#"count: 1 ∥ argument: Err(InvalidText) ∥ shown: "name-�" ∥ present: Err(InvalidText)"#
        ),
        "{stdout}"
    );
}

#[test]
fn virtual_stream_grants_are_independent_and_missing_support_preflights() {
    let (_dir, linked) = linked(STREAMS);
    let plan = linked.ordered_plan().unwrap().unwrap();
    let both = EffectGrants::default().stdout().stderr();
    let stdout = EffectGrants::default().stdout();
    let stderr = EffectGrants::default().stderr();
    let mut world = VirtualProvider::default();
    assert_eq!(
        plan.run(
            "",
            false,
            &mut EffectBindings::new(&mut world, &stdout, &both, &both)
        )
        .unwrap()
        .0,
        "⟨out: Ok(()), err: Err(Denied)⟩"
    );
    assert_eq!(world.stdout(), "out\n");
    assert_eq!(world.stderr(), "");
    assert_eq!(
        plan.run(
            "",
            false,
            &mut EffectBindings::new(&mut world, &both, &stderr, &both)
        )
        .unwrap()
        .0,
        "⟨out: Err(Denied), err: Ok(())⟩"
    );
    assert_eq!(world.stdout(), "out\n");
    assert_eq!(world.stderr(), "err\n");
    let mut stream = StreamProvider::new(Some(Vec::<u8>::new()));
    let failure = plan
        .run(
            "bad input",
            false,
            &mut EffectBindings::new(&mut stream, &both, &both, &both),
        )
        .unwrap_err();
    assert_eq!(failure.class, FailureClass::MissingProvider);
    assert_eq!(failure.operation.as_deref(), Some("io.stderr"));
}

struct BrokenPipe {
    on_flush: bool,
}

impl Write for BrokenPipe {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.on_flush {
            Ok(bytes.len())
        } else {
            Err(io::ErrorKind::BrokenPipe.into())
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        Err(io::ErrorKind::BrokenPipe.into())
    }
}

#[test]
fn write_and_flush_failures_return_broken_pipe() {
    let (_dir, linked) = linked(STREAMS);
    let plan = linked.ordered_plan().unwrap().unwrap();
    let mut stream = StreamProvider::new(Some(BrokenPipe { on_flush: false }))
        .with_stderr(BrokenPipe { on_flush: true });
    let grants = EffectGrants::default().stdout().stderr();
    let output = plan
        .reference(
            "",
            false,
            &mut EffectBindings::new(&mut stream, &grants, &grants, &grants),
        )
        .unwrap()
        .0;
    assert_eq!(output, "⟨out: Err(BrokenPipe), err: Err(BrokenPipe)⟩");
}

#[cfg(unix)]
#[test]
fn closed_cli_stdout_reports_the_typed_pipe_error_without_panicking() {
    let (_dir, path) =
        fixture("use std.io (print)\nmain() : () → Result Unit IOError ← print(\"line\")\n");
    let (reader, writer) = io::pipe().unwrap();
    drop(reader);
    let result = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .arg("run")
        .arg(&path)
        .args(["--stdout", "--json"])
        .stdin(Stdio::null())
        .stdout(Stdio::from(writer))
        .output()
        .unwrap();
    assert_eq!(result.status.code(), Some(1));
    let failure: serde_json::Value = serde_json::from_slice(&result.stderr).unwrap();
    assert_eq!(failure["class"], "host_operation");
    assert_eq!(failure["message"], "entry returned Err(BrokenPipe)");
}

#[test]
fn world_uses_explicit_process_models_and_charges_admitted_requests() {
    use std::num::NonZeroUsize;
    use tessera::{
        modules::IoError,
        simulation::{
            Budgets, Config, FaultRule, Operation, OperationOutcome, ProviderVersion, TaskId, World,
        },
    };
    let (_dir, linked) = linked(PROCESS);
    let plan = tessera::simulation::compile(&linked).unwrap();
    let mut world = World::new(Config {
        providers: [
            ProviderVersion::ArgumentsV1,
            ProviderVersion::EnvironmentV1,
            ProviderVersion::StdoutV1,
            ProviderVersion::StderrV1,
        ]
        .into(),
        seed: 0,
        epoch: 0,
        args: vec!["simulated".into()],
        environment: [("TESSERA_PRESENT".into(), "fixture".into())].into(),
        files: Default::default(),
        file_bytes: Default::default(),
        atomic_rename: Default::default(),
        stdin: Vec::new(),
        wall_import: None,
        budgets: Budgets {
            fuel: 300,
            events: 5,
            horizon: 0,
        },
    });
    world
        .arm_faults([FaultRule {
            task: TaskId::ROOT,
            operation: Operation::Stderr,
            occurrence: NonZeroUsize::MIN,
            error: IoError::BrokenPipe,
        }])
        .unwrap();
    let grants = EffectGrants::default()
        .args()
        .env("TESSERA_PRESENT")
        .env("TESSERA_ABSENT")
        .stdout()
        .stderr();
    let output = world
        .run(&plan, "", false, &grants, &grants, &grants)
        .unwrap()
        .0;
    assert!(output.contains(r#"argument: Ok("simulated")"#), "{output}");
    assert!(
        output.contains(r#"present: Ok(Some("fixture")) ∥ absent: Ok(None) ∥ denied: Err(Denied)"#),
        "{output}"
    );
    assert!(output.contains("diagnostic: Err(BrokenPipe)"), "{output}");
    assert_eq!(world.stdout(), "stdout line\n");
    assert_eq!(world.stderr(), "");
    assert_eq!(world.transitions().len(), 5);
    let last = world.transitions().last().unwrap();
    assert_eq!(last.operation, Operation::Stderr);
    assert_eq!(last.outcome, OperationOutcome::IoError(IoError::BrokenPipe));
}

#[test]
fn integration_process_inputs_are_virtual_and_streams_are_captured() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join("src/lib.tes"), "pub value(x) ← x\n").unwrap();
    fs::create_dir_all(root.join("tests/integration")).unwrap();
    fs::write(
        root.join("tessera.toml"),
        "[package]\nname='virtual_process'\nversion='0.1.0'\n",
    )
    .unwrap();
    fs::write(
        root.join("grants.toml"),
        r#"
args = ["fixture"]
[grants]
args = true
env = ["TESSERA_PRESENT", "TESSERA_ABSENT"]
stderr = true
[env]
TESSERA_PRESENT = "fixture"
"#,
    )
    .unwrap();
    fs::write(
        root.join("tests/integration/env.tes"),
        r#"use std.cli (args)
use std.env (get)
use std.io (printError)

test "arguments and env only come from fixtures"
  assert isOk(args())
  present ← get("TESSERA_PRESENT")
  assert isOk(present) and present ≠ Ok(None)
  assert get("TESSERA_ABSENT") = Ok(None)
  assert not isOk(get("TESSERA_DENIED"))
  assert isOk(printError("captured"))
"#,
    )
    .unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .current_dir(root)
        .args(["test", "--integration", "--grants", "grants.toml", "--json"])
        .env_remove("TESSERA_PRESENT")
        .env("TESSERA_ABSENT", "must not appear")
        .env("TESSERA_DENIED", "must not appear")
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    assert!(result.stderr.is_empty(), "{result:?}");
    let report: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(report["passed"], 1, "{report}");
}
