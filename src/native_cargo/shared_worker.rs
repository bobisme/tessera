use super::*;
use tessera::modules::Project;

#[path = "../../tests/support/postgres.rs"]
mod postgres;

// Select a storage adapter at startup. Every invocation runs at most one
// segment, so passing requires reopening both the database and the frame.
const DRIVER: &str = r#"
mod journal;
mod observe;
fn main() {
    use journal::{Command, Commit, Identity, Journal, PostgresJournal, Transition, WorkflowJournal};
    let mut args = std::env::args().skip(1);
    let provider = args.next().unwrap();
    let create = args.next().as_deref() == Some("create");
    let id = Identity { program: PROGRAM_IDENTITY, state_codec: SCHEMA_IDENTITY };
    let mut db: Box<dyn WorkflowJournal> = match provider.as_str() {
        "sqlite" => Box::new(if create {
            Journal::create("orders.db", id)
        } else {
            Journal::open("orders.db", id)
        }.unwrap()),
        "postgres" => {
            let conninfo = std::env::var("TEST_DSN").unwrap();
            Box::new(if create {
                PostgresJournal::create(&conninfo, "orders", id)
            } else {
                PostgresJournal::open(&conninfo, "orders", id)
            }.unwrap())
        }
        _ => panic!("unsupported provider"),
    };
    let snapshot = db.recover().unwrap();
    let (revision, event, step) = match snapshot.workflows.as_slice() {
        [] if create => (0, "start".to_owned(), start("7").unwrap()),
        [head] if head.revision == 3 => {
            assert_eq!(db.consumed_revision("one", "start", b"7").unwrap(), Some(1));
            println!("{}", String::from_utf8_lossy(&head.state));
            return;
        }
        [head] => {
            let op = validate_state(&head.state).unwrap();
            let pending = snapshot.intents.last().unwrap();
            assert_eq!((pending.revision, &pending.operation_id), (head.revision, &op));
            let ns = u64::from_le_bytes(pending.payload.as_slice().try_into().unwrap());
            std::thread::sleep(std::time::Duration::from_nanos(ns));
            (head.revision, op, resume(&head.state).unwrap())
        }
        _ => panic!("missing or unexpected workflow"),
    };
    let (state, timer) = match step {
        FrameStep::Park { state, operation_id, delay_ns, .. } => {
            println!("park {operation_id} {delay_ns}");
            (state, Some((operation_id, delay_ns.to_le_bytes())))
        }
        FrameStep::Complete { output, .. } => {
            println!("{output}");
            (output.into_bytes(), None)
        }
    };
    let command = timer.as_ref().map(|(operation_id, payload)| Command { operation_id, payload });
    let change = || Transition {
        workflow_id: "one", expected_revision: revision, event_id: &event,
        event: if revision == 0 { b"7" } else { b"due" },
        state: &state, commands: command.as_slice(),
    };
    assert_eq!(db.commit(change()).unwrap(), Commit::Applied { revision: revision + 1 });
    assert_eq!(db.commit(change()).unwrap(), Commit::AlreadyApplied { revision: revision + 1 });
}
"#;

#[test]
#[ignore = "requires a private PostgreSQL cluster, libpq and an offline native build"]
fn generated_worker_uses_both_journals() {
    let work = tempfile::tempdir().unwrap();
    let deploy = tempfile::tempdir().unwrap();
    let source = work.path().join("orders.tes");
    fs::write(
        &source,
        include_str!("../../tests/fixtures/durable/timers.tes"),
    )
    .unwrap();
    let linked = Project::load(source).unwrap().link().unwrap();
    let mut artifact = linked
        .scalar_plan()
        .unwrap()
        .durable_cpu_artifact("orders", 1)
        .unwrap();
    artifact
        .runtime_components
        .extend(["sqlite_journal", "postgres_journal"]);
    artifact.rust.push_str(DRIVER);
    fs::write(work.path().join("report.rs"), artifact.rust).unwrap();
    fs::copy("src/observe/policy.rs", work.path().join("observe.rs")).unwrap();
    fn copy_sources(src: &Path, dest: &Path) {
        if src.is_dir() {
            fs::create_dir(dest).unwrap();
            for entry in fs::read_dir(src).unwrap() {
                let entry = entry.unwrap();
                copy_sources(&entry.path(), &dest.join(entry.file_name()));
            }
        } else if src.extension().is_some_and(|e| e == "rs") {
            fs::copy(src, dest).unwrap();
        }
    }
    for name in ["journal.rs", "journal"] {
        copy_sources(&Path::new("src").join(name), &work.path().join(name));
    }
    let (binary, build) = compile(work.path(), &artifact.runtime_components)
        .unwrap()
        .unwrap();
    assert!(
        build.status.success(),
        "{}",
        String::from_utf8_lossy(&build.stderr)
    );
    let app = deploy.path().join("worker");
    fs::copy(binary, &app).unwrap();
    work.close().unwrap();
    let cluster = postgres::Cluster::start();
    for provider in ["sqlite", "postgres"] {
        for (index, expected) in [
            "park waitForStock 5",
            "park waitForShipment 10",
            "⟨result: 17⟩",
            "⟨result: 17⟩",
        ]
        .iter()
        .enumerate()
        {
            if provider == "postgres" && index == 1 {
                cluster.restart_immediate();
            }
            let output = Command::new(&app)
                .current_dir(deploy.path())
                .env_clear()
                .env("TEST_DSN", cluster.conninfo())
                .arg(provider)
                .arg(if index == 0 { "create" } else { "recover" })
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{provider}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert_eq!(String::from_utf8(output.stdout).unwrap().trim(), *expected);
        }
    }
}
