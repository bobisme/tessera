#![cfg(all(
    feature = "durable-sqlite",
    target_os = "linux",
    target_arch = "x86_64",
    target_env = "gnu"
))]

use rusqlite::{Connection, OpenFlags, OptionalExtension};
use serde_json::Value;
use std::{
    fs,
    io::{self, Read, Write},
    os::unix::process::ExitStatusExt,
    path::Path,
    process::{Child, Command, Output, Stdio},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[path = "support/clean_cpu.rs"]
mod clean_cpu;

const JOURNAL: &str = "--journal=/data/orders.db";
const FIRST_DELAY: Duration = Duration::from_secs(8);
const RESTART_LIMIT: Duration = Duration::from_secs(4);
const POLL: Duration = Duration::from_millis(10);

struct Worker(Option<Child>);

impl Worker {
    fn wait(&mut self, timeout: Duration) -> Output {
        let until = Instant::now() + timeout;
        loop {
            if self.0.as_mut().unwrap().try_wait().unwrap().is_some() {
                return self.0.take().unwrap().wait_with_output().unwrap();
            }
            assert!(
                Instant::now() < until,
                "worker did not exit within {timeout:?}"
            );
            thread::sleep(POLL);
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        if let Some(child) = &mut self.0 {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn launch(
    app: &Path,
    inventory: &Value,
    store: &Path,
    args: &[&str],
    input: Option<&[u8]>,
) -> Worker {
    let child = clean_cpu::command_with_storage(app, inventory, store)
        .arg(JOURNAL)
        .args(args)
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut worker = Worker(Some(child));
    if let Some(input) = input {
        worker
            .0
            .as_mut()
            .unwrap()
            .stdin
            .take()
            .unwrap()
            .write_all(input)
            .unwrap();
    }
    worker
}

fn unix_ns() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos()
        .try_into()
        .unwrap()
}

#[derive(Debug, PartialEq, Eq)]
struct Parked {
    state: Vec<u8>,
    intent: Vec<u8>,
    due: u64,
}

fn first_park(connection: &Connection) -> rusqlite::Result<Option<Parked>> {
    connection
        .query_row(
            "SELECT w.state, c.payload
             FROM workflow w
             JOIN command c USING (workflow_id, revision)
             JOIN consumed_event e USING (workflow_id, revision)
             WHERE w.workflow_id = 'order-1' AND w.revision = 1
               AND c.ordinal = 0 AND c.operation_id = 'waitForStock'
               AND e.event_id = 'start/1' AND e.event = x'37'",
            [],
            |row| {
                let state = row.get(0)?;
                let intent: Vec<u8> = row.get(1)?;
                let body = intent.strip_prefix(b"TESDRIVER_INTENT\x01").unwrap();
                let record: Value = serde_json::from_slice(&body[32..]).unwrap();
                assert_eq!(record["kind"], "timer");
                let due = record["due_unix_ns"].as_u64().unwrap();
                Ok(Parked { state, intent, due })
            },
        )
        .optional()
}

fn rollback_inactive(path: &Path) -> bool {
    let mut file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return true,
        Err(error) => panic!("read rollback journal: {error}"),
    };
    // SQLite retains the rollback file under EXCLUSIVE locking, clearing its
    // header at commit. The main DB alone could expose uncommitted pages.
    let mut header = [0; 28];
    match file.read(&mut header).unwrap() {
        0 => true,
        28 => header == [0; 28],
        _ => false,
    }
}

fn observe_committed_park(db: &Path, worker: &mut Worker) -> Parked {
    let until = Instant::now() + RESTART_LIMIT;
    let rollback = db.with_file_name("orders.db-journal");
    // The live writer holds SQLite's exclusive lock. Sample the main DB
    // without locking while the rollback journal is inactive. Repeat the
    // query with normal SQLite locking after SIGKILL to verify durability.
    let uri = format!("file:{}?immutable=1", db.display());
    loop {
        assert!(
            worker.0.as_mut().unwrap().try_wait().unwrap().is_none(),
            "worker exited before parking"
        );
        assert!(Instant::now() < until, "first timer was not committed");
        if rollback_inactive(&rollback) {
            let reader = Connection::open_with_flags(
                &uri,
                OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI,
            )
            .unwrap();
            if let Ok(Some(parked)) = first_park(&reader)
                && rollback_inactive(&rollback)
            {
                return parked;
            }
        }
        thread::sleep(POLL);
    }
}

fn assert_refused(output: Output, reason: &str) {
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains(reason),
        "{output:?}"
    );
}

fn assert_completed(output: Output) {
    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, "⟨result: 17⟩\n".as_bytes(), "{output:?}");
}

#[test]
#[ignore = "requires bubblewrap, user namespaces and the offline native SQLite build"]
fn durable_sigkill_clean_cpu_namespace() {
    let build = tempfile::tempdir().unwrap();
    let deploy = tempfile::tempdir().unwrap();
    let store = tempfile::tempdir().unwrap();
    let source = build.path().join("orders.tes");
    let delay = format!("nanoseconds({})", FIRST_DELAY.as_nanos());
    fs::write(
        &source,
        include_str!("fixtures/durable/timers.tes").replace("nanoseconds(5)", &delay),
    )
    .unwrap();
    let built = build.path().join("built-worker");
    let result = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .arg("build")
        .arg(&source)
        .arg("-o")
        .arg(&built)
        .args([
            "--profile",
            "durable",
            "--workflow",
            "orders",
            "--schema-version",
            "1",
            "--json",
            "--dependency-inventory",
        ])
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    let inventory: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(inventory["profile"], "durable");
    assert_eq!(inventory["storage"][0]["provider"], "sqlite");
    assert!(
        !inventory["system_libraries"]
            .to_string()
            .contains("libsqlite")
    );
    let app = deploy.path().join("worker");
    fs::copy(built, &app).unwrap();
    // Every launch below gets only the worker, listed shared libraries and
    // SQLite data. Delete the actual source and build output before any launch.
    build.close().unwrap();

    let db = store.path().join("orders.db");
    let run = |args, input| launch(&app, &inventory, store.path(), args, input).wait(RESTART_LIMIT);
    assert_refused(run(&[], None), "No such file");
    assert!(!db.exists());
    let created = run(&["--create"], None);
    assert!(created.status.success(), "{created:?}");
    assert!(created.stdout.is_empty(), "{created:?}");

    // Provision structurally valid databases with each incompatible identity.
    let identity: (String, String) = Connection::open(&db)
        .unwrap()
        .query_row("SELECT program, state_codec FROM identity", [], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
        .unwrap();
    for (program, state_codec) in [
        ("other-program", identity.1.as_str()),
        (identity.0.as_str(), "other-codec"),
    ] {
        let incompatible = tempfile::tempdir().unwrap();
        tessera::journal::Journal::create(
            incompatible.path().join("orders.db"),
            tessera::journal::Identity {
                program,
                state_codec,
            },
        )
        .unwrap();
        assert_refused(
            launch(&app, &inventory, incompatible.path(), &[], None).wait(RESTART_LIMIT),
            "program or state codec identity differs",
        );
    }

    let before_start = unix_ns();
    let mut running = launch(
        &app,
        &inventory,
        store.path(),
        &["--start=order-1"],
        Some(b"7"),
    );
    let parked = observe_committed_park(&db, &mut running);
    let delay_ns = u64::try_from(FIRST_DELAY.as_nanos()).unwrap();
    assert!((before_start + delay_ns..=unix_ns() + delay_ns).contains(&parked.due));
    assert_refused(run(&[], None), "locked");
    assert!(unix_ns() < parked.due, "first timer fired before SIGKILL");
    // The clean namespace uses --die-with-parent, so killing its launcher
    // also kills the worker, including the PID namespace's init.
    running.0.as_mut().unwrap().kill().unwrap();
    let killed = running.wait(RESTART_LIMIT);
    assert_eq!(killed.status.signal(), Some(9), "{killed:?}");
    assert!(killed.stdout.is_empty(), "{killed:?}");
    let reader = Connection::open(&db).unwrap();
    assert_eq!(first_park(&reader).unwrap().as_ref(), Some(&parked));
    drop(reader);
    assert!(
        unix_ns() < parked.due,
        "deadline must pass while the worker is down"
    );

    // The original input retry conflicts before the overdue timer can run.
    assert_refused(run(&["--start=order-1"], Some(b"8")), "different bytes");

    let prefix_probe = tempfile::tempdir().unwrap();
    let probe_db = prefix_probe.path().join("orders.db");
    fs::copy(&db, &probe_db).unwrap();
    // On a separate crash snapshot, make re-evaluating the prefix with the
    // consumed input fail admission. A true continuation ignores these bytes.
    assert_eq!(
        Connection::open(probe_db)
            .unwrap()
            .execute(
                "UPDATE consumed_event SET event = x'FF' WHERE event_id = 'start/1'",
                []
            )
            .unwrap(),
        1
    );
    thread::sleep(Duration::from_nanos(parked.due.saturating_sub(unix_ns())));
    assert!(unix_ns() >= parked.due);
    assert_completed(run(&[], None));
    assert_completed(launch(&app, &inventory, prefix_probe.path(), &[], None).wait(RESTART_LIMIT));
    assert_completed(run(&["--start=order-1"], Some(b"7")));
    assert_completed(run(&[], None));

    let finished = Connection::open(db).unwrap();
    let events = finished
        .prepare("SELECT event_id FROM consumed_event ORDER BY revision")
        .unwrap()
        .query_map([], |row| row.get::<_, String>(0))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    assert_eq!(
        events,
        ["start/1", "timer/1/waitForStock", "timer/1/waitForShipment"]
    );
    let (intent, revision): (Vec<u8>, i64) = finished
        .query_row(
            "SELECT c.payload, w.revision
             FROM command c JOIN workflow w USING (workflow_id)
             WHERE c.revision = 1 AND c.operation_id = 'waitForStock'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(intent, parked.intent);
    assert_eq!(revision, 3);
}
