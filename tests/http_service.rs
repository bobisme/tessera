use std::{
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

use serde_json::json;

#[path = "http_service/transport.rs"]
mod transport;

const PACKAGE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/examples/packages/http-service"
);

fn run(path: &Path, input: &str, entry: Option<&str>) -> String {
    let mut command = Command::new(env!("CARGO_BIN_EXE_tessera"));
    command
        .arg("run")
        .arg(path)
        .arg("-")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(entry) = entry {
        command.args(["--only", entry]);
    }
    let mut child = command.spawn().unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

fn workload(input: &str, entry: Option<&str>) -> String {
    run(&Path::new(PACKAGE).join("src/workload.tes"), input, entry)
}

#[test]
fn handler_summarizes_json_and_rejects_invalid_documents() {
    for (input, status, body) in [
        ("{}", 200, "object"),
        ("[0,true]", 200, "array"),
        ("null", 200, "scalar"),
        ("{", 400, "invalid JSON"),
        (r#"{"a":1,"a":2}"#, 400, "invalid JSON"),
    ] {
        assert_eq!(
            run(
                Path::new(PACKAGE),
                &json!([input.as_bytes()]).to_string(),
                None
            ),
            format!("⟨result: ⟨status: {status} ∥ body: {:?}⟩⟩", body.as_bytes())
        );
    }
}

#[test]
fn limits_count_utf8_bytes_and_oversize_framing_never_reaches_the_handler() {
    for (suffix, expected) in [("", 200), ("x", 400)] {
        let input = format!("\"{}{suffix}\"", "é".repeat(31));
        let output = run(
            Path::new(PACKAGE),
            &json!([input.as_bytes()]).to_string(),
            None,
        );
        assert!(
            output.contains(&format!("status: {expected} ∥")),
            "{output}"
        );
    }
    assert_eq!(workload("", Some("oversized")), "⟨result: true⟩");
}

#[test]
fn withheld_work_separates_fifo_wait_body_wait_and_handler_time() {
    for hold in [0, 20, 60] {
        let output = workload(&hold.to_string(), None);
        let fifth_queue = hold + 2;
        assert_eq!(
            output,
            format!(
                "⟨result: Some(⟨saturated: ⟨working: 4 ∥ queued: 16 ∥ accepting: false ∥ stopped: false⟩ \
                 ∥ resumedAccepting: true ∥ queued21: true \
                 ∥ first: Some(⟨id: 1 ∥ status: 200 ∥ queueTicks: 0 ∥ bodyWaitTicks: {hold} ∥ handlerTicks: 2⟩) \
                 ∥ fifth: Some(⟨id: 5 ∥ status: 400 ∥ queueTicks: {fifth_queue} ∥ bodyWaitTicks: 0 ∥ handlerTicks: 2⟩) \
                 ∥ closed: 20 ∥ stopped: true⟩)⟩"
            )
        );
    }
}

#[test]
fn deadline_order_partial_write_and_bounded_shutdown_release_connections() {
    for order in ["false", "true"] {
        assert_eq!(workload(order, Some("deadlineRace")), "⟨result: true⟩");
    }
    for fixture in ["partialWrite", "shutdown"] {
        assert_eq!(workload("", Some(fixture)), "⟨result: true⟩", "{fixture}");
    }
}

#[test]
fn queue_machine_records_rejections_and_close_before_read() {
    assert_eq!(workload("", Some("machineHistory")), "⟨result: true⟩");
}
