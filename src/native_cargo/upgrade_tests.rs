use super::*;
use std::io::Write;
use std::process::Stdio;
use tessera::{journal, modules::Project};

// A fixture entry point seeds a genuine persisted second timer without relying
// on wall-clock races to stop the executable at that particular revision.
const SEED: &str = r#"
pub(super) fn seed_for_fixture() {
    let mut journal = journal::Journal::open("orders.db", IDENTITY).unwrap();
    let mut workflows = recover(&mut journal).unwrap();
    submit(&mut journal, &mut workflows, "parked", b"7").unwrap();
    let parked = workflows.remove("parked").unwrap();
    let State::Parked { frame, operation_id } = parked.head.state else { panic!("not parked") };
    let pending = parked.pending.unwrap();
    assert!(pending.due_unix_ns <= unix_ns().unwrap());
    let next = commit_step(
        &mut journal, "parked", parked.revision, &completion_id(&operation_id),
        &pending.payload, parked.head.warnings, crate::resume(&frame),
    ).unwrap();
    assert_eq!(next.revision, 2);
    assert!(next.pending.is_some());
}
}
fn main() -> std::process::ExitCode {
    if std::env::args().nth(1).as_deref() == Some("seed-for-fixture") {
        durable_driver::seed_for_fixture();
        return std::process::ExitCode::SUCCESS;
    }
    durable_driver::main()
}
"#;

fn build_timer(work: &Path, deploy: &Path, version: u32, max: i64) -> PathBuf {
    let entry = work.join("entry.tes");
    fs::write(
        &entry,
        format!(
            "use std.time (sleep, nanoseconds)\n\
             \n\
             main(request) : Int[0..{max}] → Int ←\n\
             \x20 first ← sleep(nanoseconds(0))\n\
             \x20 total ← request + 2\n\
             \x20 second ← sleep(nanoseconds(1))\n\
             \x20 total + request\n"
        ),
    )
    .unwrap();
    let linked = Project::load(&entry).unwrap().link().unwrap();
    let mut artifact = linked
        .scalar_plan()
        .unwrap()
        .durable_cpu_artifact("orders", version)
        .unwrap();
    artifact.include_sqlite_journal();
    artifact.rust.push_str("\nmod durable_driver {\n");
    artifact
        .rust
        .push_str(include_str!("../durable/native_driver.rs"));
    artifact.rust.push_str(SEED);
    fs::write(work.join("report.rs"), artifact.rust).unwrap();
    let (bin, output) = compile(work, &artifact.runtime_components)
        .unwrap()
        .unwrap();
    success(&output);
    let installed = deploy.join(format!("orders-v{version}"));
    fs::copy(bin, &installed).unwrap();
    installed
}

fn invoke(bin: &Path, args: &[&str], input: &[u8]) -> Output {
    let mut process = Command::new(bin)
        .current_dir(bin.parent().unwrap())
        .env_clear()
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    process.stdin.take().unwrap().write_all(input).unwrap();
    process.wait_with_output().unwrap()
}

fn success(output: &Output) {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn refused(output: Output, reason: &str) {
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains(reason), "{stderr}");
}

fn identity(descriptor: &serde_json::Value) -> journal::Identity<'_> {
    journal::Identity {
        program: descriptor["program"].as_str().unwrap(),
        state_codec: descriptor["state_codec"].as_str().unwrap(),
    }
}

#[test]
fn generated_timer_worker_migrates_and_recovers_compacted_history() {
    let work = tempfile::tempdir().unwrap();
    let deploy = tempfile::tempdir().unwrap();
    let old = build_timer(work.path(), deploy.path(), 1, 100);
    let narrow = build_timer(work.path(), deploy.path(), 2, 10);
    let new = build_timer(work.path(), deploy.path(), 3, 1000);
    work.close().unwrap();
    let journal = "--journal=orders.db";
    let path = deploy.path().join("orders.db");
    let descriptor = invoke(&old, &["--migration-descriptor"], b"");
    success(&descriptor);
    fs::write(deploy.path().join("v1.json"), &descriptor.stdout).unwrap();
    let source = serde_json::from_slice(&descriptor.stdout).unwrap();

    success(&invoke(&old, &[journal, "--create"], b""));
    success(&invoke(&old, &[journal, "--start=terminal"], b"7"));
    success(&invoke(&old, &["seed-for-fixture"], b""));
    success(&invoke(&old, &[journal, "--checkpoint"], b""));
    let before = journal::Journal::open(&path, identity(&source))
        .unwrap()
        .recover()
        .unwrap();
    assert_eq!(before.intents.len(), 1);
    assert_eq!(before.intents[0].workflow_id, "parked");
    assert_eq!(before.intents[0].operation_id, "second");
    refused(invoke(&new, &[journal], b""), "identity differs");
    refused(
        invoke(&old, &[journal, "--migrate-from=v1.json"], b""),
        "higher schema version",
    );
    refused(
        invoke(&narrow, &[journal, "--migrate-from=v1.json"], b""),
        "incompatible live field",
    );
    assert_eq!(
        journal::Journal::open(&path, identity(&source))
            .unwrap()
            .recover()
            .unwrap(),
        before
    );

    let mut reordered = source.clone();
    reordered["timer_order"].as_array_mut().unwrap().reverse();
    fs::write(
        deploy.path().join("reordered.json"),
        serde_json::to_vec(&reordered).unwrap(),
    )
    .unwrap();
    refused(
        invoke(&new, &[journal, "--migrate-from=reordered.json"], b""),
        "ordered timer identities",
    );

    let connection = rusqlite::Connection::open(&path).unwrap();
    connection
        .execute(
            "UPDATE workflow SET state = X'00' WHERE workflow_id = 'parked'",
            [],
        )
        .unwrap();
    refused(
        invoke(&new, &[journal, "--migrate-from=v1.json"], b""),
        "incompatible driver record format",
    );
    connection
        .execute(
            "UPDATE workflow SET state = ?1 WHERE workflow_id = 'parked'",
            [&before.workflows[0].state],
        )
        .unwrap();
    drop(connection);

    success(&invoke(&new, &[journal, "--migrate-from=v1.json"], b""));
    refused(invoke(&old, &[journal], b""), "identity differs");
    let descriptor = invoke(&new, &["--migration-descriptor"], b"");
    success(&descriptor);
    let target = serde_json::from_slice(&descriptor.stdout).unwrap();
    let after = journal::Journal::open(&path, identity(&target))
        .unwrap()
        .recover()
        .unwrap();
    assert_eq!(
        after.intents, before.intents,
        "pending deadline bytes changed"
    );
    assert_eq!(after.workflows[0].revision, 2);
    assert_ne!(after.workflows[0].state, before.workflows[0].state);
    assert_eq!(
        after.workflows[1], before.workflows[1],
        "terminal output changed"
    );

    let resumed = invoke(&new, &[journal], b"");
    success(&resumed);
    assert_eq!(resumed.stdout, "⟨result: 16⟩\n⟨result: 16⟩\n".as_bytes());
    success(&invoke(&new, &[journal, "--checkpoint"], b""));
    assert_eq!(invoke(&new, &[journal], b"").stdout, resumed.stdout);
    assert_eq!(
        invoke(&new, &[journal, "--start=parked"], b"7").stdout,
        "⟨result: 16⟩\n".as_bytes()
    );
    refused(
        invoke(&new, &[journal, "--start=parked"], b"8"),
        "different bytes",
    );

    rusqlite::Connection::open(path)
        .unwrap()
        .execute(
            "UPDATE retired_command SET payload_digest = zeroblob(32) WHERE workflow_id = 'parked'",
            [],
        )
        .unwrap();
    refused(
        invoke(&new, &[journal], b""),
        "retired timer does not match its completion",
    );
    refused(
        invoke(&new, &[journal, "--checkpoint"], b""),
        "retired timer does not match its completion",
    );
}
