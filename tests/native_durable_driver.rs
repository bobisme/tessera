#![cfg(feature = "durable-sqlite")]

use std::{
    ffi::OsString,
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use tessera::journal;

const PROGRAM_IDENTITY: &str = "mock-program/1";
const SCHEMA_IDENTITY: &str = "mock-schema/1";

// The descriptor and converter run against real generated frames in the
// standalone build fixture. These tests substitute only the compiled frame.
mod frame_upgrade {
    pub(crate) const MAX_DESCRIPTOR_BYTES: usize = 1;
    pub(crate) struct Source {
        pub(crate) program: String,
    }

    impl Source {
        pub(crate) fn parse(_: &[u8]) -> Result<Self, String> {
            unreachable!()
        }
        pub(crate) fn state_codec(&self) -> &str {
            unreachable!()
        }
        pub(crate) fn validate(&self, _: &[u8]) -> Result<String, String> {
            unreachable!()
        }
        pub(crate) fn migrate(&self, _: &[u8]) -> Result<Vec<u8>, String> {
            unreachable!()
        }
    }

    pub(crate) fn descriptor() -> Result<String, String> {
        unreachable!()
    }
}

mod native_driver {
    include!("../src/durable/native_driver.rs");

    pub(super) fn invoke(
        args: Vec<OsString>,
        stdin: impl Read,
        stdout: impl Write,
        stderr: impl Write,
    ) -> std::result::Result<bool, Box<dyn std::error::Error>> {
        let _generated_entry_point: fn() -> std::process::ExitCode = main;
        run(args, stdin, stdout, stderr)
    }

    pub(super) fn seed_park(path: &std::path::Path, id: &str) {
        let mut journal = journal::Journal::open(path, IDENTITY).unwrap();
        let mut workflows = recover(&mut journal).unwrap();
        submit(&mut journal, &mut workflows, id, b"ok").unwrap();
    }

    pub(super) fn wrong_frame_operation(path: &std::path::Path, id: &str) {
        let mut journal = journal::Journal::open(path, IDENTITY).unwrap();
        let head = Head {
            warnings: Vec::new(),
            state: State::Parked {
                frame: b"first:ok".to_vec(),
                operation_id: "second".into(),
            },
        };
        let state = encode(HEAD_FORMAT, id, 1, "", &head).unwrap();
        journal
            .commit(journal::Transition {
                workflow_id: id,
                expected_revision: 0,
                event_id: START_EVENT,
                event: b"ok",
                state: &state,
                commands: &[],
            })
            .unwrap();
    }

    pub(super) fn parked_during_downtime(path: &std::path::Path) -> u64 {
        let mut journal = journal::Journal::open(path, IDENTITY).unwrap();
        let mut workflows = recover(&mut journal).unwrap();
        submit(&mut journal, &mut workflows, "one", b"crash\n").unwrap();
        workflows["one"].pending.as_ref().unwrap().due_unix_ns
    }
}

#[derive(Debug)]
struct NativeFailure(&'static str);

impl std::fmt::Display for NativeFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "mock failure: {}", self.0)
    }
}

impl NativeFailure {
    fn json(&self) -> String {
        serde_json::json!({"class":"diagnostic","message":self.0}).to_string()
    }
}

enum FrameStep {
    Park {
        state: Vec<u8>,
        delay_ns: u64,
        operation_id: &'static str,
        warnings: Vec<String>,
    },
    Complete {
        output: String,
        warnings: Vec<String>,
    },
}

fn start(input: &str) -> Result<FrameStep, NativeFailure> {
    if let Some(marker) = std::env::var_os("MOCK_PREFIX") {
        fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(marker)
            .unwrap()
            .write_all(b"start\n")
            .unwrap();
    }
    let (state, delay_ns) = match input {
        "ok" => (b"first:ok".to_vec(), 0),
        "crash\n" => (b"first:ok".to_vec(), 2_000_000_000),
        "fail" => (b"first:fail".to_vec(), 0),
        _ => return Err(NativeFailure("bad input")),
    };
    Ok(FrameStep::Park {
        state,
        delay_ns,
        operation_id: "first",
        warnings: vec!["prefix".into()],
    })
}

fn validate_state(state: &[u8]) -> Result<String, NativeFailure> {
    match state {
        b"first:ok" | b"first:fail" => Ok("first".into()),
        b"second" => Ok("second".into()),
        _ => Err(NativeFailure("damaged frame")),
    }
}

fn resume(state: &[u8]) -> Result<FrameStep, NativeFailure> {
    validate_state(state)?;
    if let Some(marker) = std::env::var_os("MOCK_BLOCK_RESUME") {
        fs::write(marker, b"entered resume").unwrap();
        loop {
            thread::park();
        }
    }
    match state {
        b"first:ok" => Ok(FrameStep::Park {
            state: b"second".to_vec(),
            delay_ns: 0,
            operation_id: "second",
            warnings: vec!["middle".into()],
        }),
        b"second" => Ok(FrameStep::Complete {
            output: r#"{"answer":42}"#.into(),
            warnings: vec!["suffix".into()],
        }),
        _ => Err(NativeFailure("suffix rejected")),
    }
}

fn args(path: &Path, extra: &[&str]) -> Vec<OsString> {
    let mut journal = OsString::from("--journal=");
    journal.push(path);
    std::iter::once(journal)
        .chain(extra.iter().copied().map(OsString::from))
        .collect()
}

fn run(path: &Path, extra: &[&str], stdin: impl Read) -> (Result<bool, String>, String, String) {
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    let status = native_driver::invoke(args(path, extra), stdin, &mut stdout, &mut stderr)
        .map_err(|error| error.to_string());
    (
        status,
        String::from_utf8(stdout).unwrap(),
        String::from_utf8(stderr).unwrap(),
    )
}

struct NoInput;
impl Read for NoInput {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        panic!("this mode must not read stdin")
    }
}

#[test]
fn native_driver_provision_conflicts_and_replay() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("workflow.sqlite");
    assert!(run(&path, &[], NoInput).0.is_err());
    assert!(!path.exists());
    assert!(run(&path, &["--create", "--start=x"], NoInput).0.is_err());
    assert!(!path.exists());
    assert_eq!(run(&path, &["--create"], NoInput).0, Ok(true));
    assert!(run(&path, &["--create"], NoInput).0.is_err());
    assert_eq!(run(&path, &[], NoInput), (Ok(true), "".into(), "".into()));
    let completed = (
        Ok(true),
        "{\"answer\":42}\n".into(),
        "warning: prefix\nwarning: middle\nwarning: suffix\n".into(),
    );
    assert_eq!(run(&path, &["--start=one"], b"ok".as_slice()), completed);
    assert_eq!(run(&path, &["--start=one"], b"ok".as_slice()), completed);
    let conflict = run(&path, &["--start=one"], b"ok\n".as_slice());
    assert!(conflict.0.unwrap_err().contains("different bytes"));
    assert!(conflict.1.is_empty() && conflict.2.is_empty());
    assert!(
        run(&path, &["--start=one"], [0xff].as_slice())
            .0
            .unwrap_err()
            .contains("different bytes")
    );
    assert_eq!(run(&path, &[], NoInput), completed);

    rusqlite::Connection::open(&path)
        .unwrap()
        .execute("UPDATE identity SET program = 'wrong'", [])
        .unwrap();
    assert!(
        run(&path, &[], NoInput)
            .0
            .unwrap_err()
            .contains("incompatible")
    );
}

#[test]
fn native_driver_terminal_failures_are_replayed_with_diagnostics() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("workflow.sqlite");
    assert_eq!(run(&path, &["--create"], NoInput).0, Ok(true));
    assert_eq!(
        run(&path, &["--start=one"], b"fail".as_slice()),
        (
            Ok(false),
            "".into(),
            "warning: prefix\nmock failure: suffix rejected\n".into()
        )
    );
    assert_eq!(
        run(&path, &["--json"], NoInput),
        (
            Ok(false),
            "".into(),
            "warning: prefix\n{\"class\":\"diagnostic\",\"message\":\"suffix rejected\"}\n".into()
        )
    );
    assert_eq!(
        run(&path, &["--start=two"], b"invalid".as_slice()),
        (Ok(false), "".into(), "mock failure: bad input\n".into())
    );
    assert!(run(&path, &["--start=two"], b"ok".as_slice()).0.is_err());
}

#[test]
fn native_driver_output_can_be_recovered_after_acknowledgment_io_fails() {
    struct BrokenOutput;
    impl Write for BrokenOutput {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::ErrorKind::BrokenPipe.into())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("workflow.sqlite");
    assert_eq!(run(&path, &["--create"], NoInput).0, Ok(true));
    let error = native_driver::invoke(
        args(&path, &["--start=one"]),
        b"ok".as_slice(),
        BrokenOutput,
        io::sink(),
    )
    .unwrap_err()
    .downcast::<io::Error>()
    .unwrap();
    assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
    assert_eq!(run(&path, &[], NoInput).1, "{\"answer\":42}\n");
}

#[test]
fn native_driver_reopens_after_deadline_passes_while_down() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("workflow.sqlite");
    assert_eq!(run(&path, &["--create"], NoInput).0, Ok(true));
    let due = native_driver::parked_during_downtime(&path);
    let unix_now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos() as u64;
    thread::sleep(Duration::from_nanos(due.saturating_sub(unix_now)));
    let started = Instant::now();
    assert_eq!(run(&path, &[], NoInput).1, "{\"answer\":42}\n");
    assert!(started.elapsed() < Duration::from_millis(1500));
}

#[test]
fn native_driver_validates_all_heads_and_historical_intents_before_advancing() {
    for (sql, diagnostic) in [
        (
            "UPDATE workflow SET state = x'00' WHERE workflow_id = 'z'",
            "incompatible driver record",
        ),
        (
            "UPDATE command SET payload = x'00' WHERE workflow_id = 'z' AND revision = 1",
            "incompatible driver record",
        ),
        (
            "UPDATE consumed_event SET event = x'00' WHERE workflow_id = 'z' AND revision = 2",
            "completion does not match",
        ),
        (
            "UPDATE consumed_event SET event_id = 'wrong' WHERE workflow_id = 'z' AND revision = 1",
            "missing or misplaced start event",
        ),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("workflow.sqlite");
        assert_eq!(run(&path, &["--create"], NoInput).0, Ok(true));
        assert_eq!(run(&path, &["--start=z"], b"ok".as_slice()).0, Ok(true));
        native_driver::seed_park(&path, "a");
        let connection = rusqlite::Connection::open(&path).unwrap();
        connection.execute(sql, []).unwrap();
        let result = run(&path, &[], NoInput);
        assert!(result.0.unwrap_err().contains(diagnostic));
        assert!(result.1.is_empty() && result.2.is_empty());
        let revision: i64 = connection
            .query_row(
                "SELECT revision FROM workflow WHERE workflow_id = 'a'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(revision, 1);
    }
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("workflow.sqlite");
    assert_eq!(run(&path, &["--create"], NoInput).0, Ok(true));
    native_driver::wrong_frame_operation(&path, "a");
    assert!(
        run(&path, &[], NoInput)
            .0
            .unwrap_err()
            .contains("frame does not match")
    );
}

#[test]
fn mock_driver_process() {
    let Some(path) = std::env::var_os("MOCK_JOURNAL") else {
        return;
    };
    let path = PathBuf::from(path);
    let mode = std::env::var("MOCK_MODE").unwrap();
    let status = native_driver::invoke(
        args(
            &path,
            if mode == "start" {
                &["--start=one"]
            } else {
                &[]
            },
        ),
        io::stdin(),
        io::stdout(),
        io::stderr(),
    );
    match status {
        Ok(true) => std::process::exit(0),
        Ok(false) => std::process::exit(1),
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(1);
        }
    }
}

fn worker(path: &Path, prefix: &Path, mode: &str) -> Command {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args(["--exact", "mock_driver_process", "--nocapture", "--quiet"])
        .env("MOCK_JOURNAL", path)
        .env("MOCK_PREFIX", prefix)
        .env("MOCK_MODE", mode);
    command
}

struct Worker(Child);
impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn native_driver_survives_kill_after_park_and_uses_original_deadline() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("workflow.sqlite");
    let prefix = temp.path().join("prefix");
    let blocked = temp.path().join("blocked");
    assert_eq!(run(&path, &["--create"], NoInput).0, Ok(true));
    let mut child = Worker(
        worker(&path, &prefix, "start")
            .env("MOCK_BLOCK_RESUME", &blocked)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    child.0.stdin.take().unwrap().write_all(b"crash\n").unwrap();
    let timeout = Instant::now() + Duration::from_secs(10);
    while !blocked.exists() {
        assert!(
            child.0.try_wait().unwrap().is_none(),
            "worker exited before resume"
        );
        assert!(
            Instant::now() < timeout,
            "worker did not reach the committed timer"
        );
        thread::sleep(Duration::from_millis(10));
    }
    assert!(run(&path, &[], NoInput).0.unwrap_err().contains("locked"));
    child.0.kill().unwrap();
    assert!(!child.0.wait().unwrap().success());
    let mut interrupted = String::new();
    child
        .0
        .stdout
        .take()
        .unwrap()
        .read_to_string(&mut interrupted)
        .unwrap();
    assert!(!interrupted.contains("answer"));
    let connection = rusqlite::Connection::open(&path).unwrap();
    let revision: i64 = connection
        .query_row("SELECT revision FROM workflow", [], |row| row.get(0))
        .unwrap();
    assert_eq!(revision, 1);
    drop(connection);
    let wrong_retry = run(&path, &["--start=one"], b"crash".as_slice());
    assert!(wrong_retry.0.unwrap_err().contains("different bytes"));

    let started = Instant::now();
    let output = worker(&path, &prefix, "restart").output().unwrap();
    assert!(output.status.success(), "{:?}", output);
    assert!(
        started.elapsed() < Duration::from_millis(1500),
        "restart waited for a new relative timer"
    );
    assert!(String::from_utf8_lossy(&output.stdout).ends_with("{\"answer\":42}\n"));
    assert_eq!(fs::read(&prefix).unwrap(), b"start\n");
    let connection = rusqlite::Connection::open(&path).unwrap();
    let events: Vec<String> = connection
        .prepare("SELECT event_id FROM consumed_event ORDER BY revision")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(events, ["start/1", "timer/1/first", "timer/1/second"]);
}
