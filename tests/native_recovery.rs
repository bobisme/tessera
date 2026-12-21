#![cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]

use serde_json::Value;
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Output, Stdio},
};

#[path = "support/clean_cpu.rs"]
mod clean_cpu;

fn build(source: &Path, binary: &Path, flags: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_tessera"))
        .arg("build")
        .arg(source)
        .arg("-o")
        .arg(binary)
        .args(["--json", "--dependency-inventory"])
        .args(flags)
        .output()
        .unwrap()
}

const DURABLE: &[&str] = &[
    "--profile",
    "durable",
    "--workflow",
    "orders",
    "--schema-version",
    "1",
];

#[test]
fn durable_build_requires_unambiguous_policy_and_eligible_source() {
    let dir = tempfile::tempdir().unwrap();
    let app = dir.path().join("worker");
    for flags in [
        &DURABLE[..2],
        &DURABLE[..4],
        &DURABLE[2..],
        &[
            "--profile",
            "durable",
            "--workflow",
            "orders",
            "--schema-version",
            "0",
        ],
        &[DURABLE, &["--target", "cuda"]].concat(),
        &[DURABLE, &["--profile", "simulation"]].concat(),
        &[DURABLE, &["--train", "missing"]].concat(),
    ] {
        let result = build(Path::new("tests/fixtures/durable/timers.tes"), &app, flags);
        assert_eq!(result.status.code(), Some(1), "{flags:?}: {result:?}");
        assert!(!app.exists() && result.stdout.is_empty());
        let error: Value = serde_json::from_slice(&result.stderr).unwrap();
        assert_ne!(error["class"], "host_abort");
    }
    let rejected = build(
        Path::new("tests/fixtures/durable/reject-socket.tes"),
        &app,
        DURABLE,
    );
    assert_eq!(rejected.status.code(), Some(1));
    let failure: Value = serde_json::from_slice(&rejected.stderr).unwrap();
    assert_eq!(failure["class"], "unsupported_target");
    assert!(!app.exists());
}

#[test]
#[ignore = "requires bubblewrap, user namespaces and the offline native SQLite build"]
fn durable_worker_recovers_in_clean_cpu_namespace() {
    let sources = tempfile::tempdir().unwrap();
    let deploy = tempfile::tempdir().unwrap();
    let store = tempfile::tempdir().unwrap();
    let source = sources.path().join("orders.tes");
    fs::write(&source, include_str!("fixtures/durable/timers.tes")).unwrap();
    let app = deploy.path().join("worker");
    let result = build(&source, &app, DURABLE);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let inventory: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(inventory["profile"], "durable");
    assert_eq!(inventory["storage"][0]["provider"], "sqlite");
    assert!(
        !inventory["system_libraries"]
            .to_string()
            .contains("libsqlite")
    );
    sources.close().unwrap();
    let run = |args: &[&str], input: &[u8]| {
        let mut child = clean_cpu::command_with_storage(&app, &inventory, store.path())
            .arg("--journal=/data/orders.db")
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(input).unwrap();
        child.wait_with_output().unwrap()
    };
    assert!(!run(&[], b"").status.success());
    assert!(!store.path().join("orders.db").exists());
    let provisioned = run(&["--create"], b"");
    assert!(provisioned.status.success(), "{provisioned:?}");
    assert!(!run(&["--create"], b"").status.success());
    let started = run(&["--start=order-1"], b"7");
    assert!(started.status.success(), "{started:?}");
    assert!(
        String::from_utf8_lossy(&started.stdout).contains("17"),
        "{started:?}"
    );
    assert!(run(&[], b"").status.success());
    assert!(run(&["--start=order-1"], b"7").status.success());
    assert!(!run(&["--start=order-1"], b"8").status.success());
}
