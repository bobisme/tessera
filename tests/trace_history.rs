#![cfg(unix)]

use rustix::fs::{FlockOperation, flock};
use serde_json::Value;
use std::{
    fs::{self, File, Permissions},
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
    process::{Command, Output},
    time::{Duration, SystemTime},
};

const ARTIFACT: u64 = tessera::observe::events::MAX_BYTES as u64;

struct Fixture(tempfile::TempDir);

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join("code.tes"),
            include_str!("../examples/day1.tes"),
        )
        .unwrap();
        fs::write(dir.path().join("input"), "1 2 3").unwrap();
        Self(dir)
    }

    fn store(&self) -> PathBuf {
        self.0.path().join("state/tessera/trace-history")
    }

    fn setup_store(&self) {
        fs::create_dir_all(self.store()).unwrap();
        fs::set_permissions(self.store(), Permissions::from_mode(0o700)).unwrap();
    }

    fn cli(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_tessera"))
            .current_dir(self.0.path())
            .env("XDG_STATE_HOME", self.0.path().join("state"))
            .args(args)
            .output()
            .unwrap()
    }

    fn run(&self, opts: &[&str]) -> Output {
        let mut args = vec!["run", "code.tes", "input"];
        args.extend_from_slice(opts);
        self.cli(&args)
    }

    fn last(&self) -> Value {
        let result = self.cli(&["trace", "last"]);
        assert!(result.status.success(), "{result:?}");
        serde_json::from_slice(&result.stdout).unwrap()
    }

    fn closed(&self, sequence: u64) -> PathBuf {
        self.store()
            .join(format!("tessera-history-{sequence:016x}.json"))
    }

    fn active(&self, key: u64) -> PathBuf {
        self.store()
            .join(format!("tessera-history-{key:032x}.active"))
    }
}

fn private_file(path: &Path, bytes: &[u8]) -> File {
    fs::write(path, bytes).unwrap();
    fs::set_permissions(path, Permissions::from_mode(0o600)).unwrap();
    fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .unwrap()
}

fn make_old(path: &Path) {
    File::open(path)
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_secs(25 * 60 * 60))
        .unwrap();
}

fn error(result: Output, contains: &str) {
    assert!(!result.status.success(), "{result:?}");
    assert!(result.stdout.is_empty(), "{result:?}");
    assert!(
        String::from_utf8_lossy(&result.stderr).contains(contains),
        "{result:?}"
    );
}

#[test]
fn off_by_default_and_last_queries_the_latest_sealed_outcome() {
    let fixture = Fixture::new();
    let ordinary = fixture.run(&[]);
    assert!(ordinary.status.success(), "{ordinary:?}");
    error(fixture.cli(&["trace", "last"]), "no retained trace");
    assert!(!fixture.store().exists());
    assert!(
        fixture
            .run(&["--trace-out", "portable.json"])
            .status
            .success()
    );
    assert!(!fixture.store().exists());
    error(
        fixture.run(&["--trace-history", "--trace-out", "trace.json"]),
        "usage",
    );
    let traced = fixture.run(&["--trace-history"]);
    assert_eq!(traced.status, ordinary.status);
    assert_eq!(traced.stdout, ordinary.stdout);
    assert_eq!(traced.stderr, ordinary.stderr);
    let portable = fixture.cli(&["trace", "query", "portable.json"]);
    assert!(portable.status.success(), "{portable:?}");
    let portable: Value = serde_json::from_slice(&portable.stdout).unwrap();
    let latest = fixture.last();
    for field in ["mode", "static_work", "attempts", "summary"] {
        assert_eq!(latest[field], portable[field], "{field}");
    }
    assert_eq!(
        fs::metadata(fixture.store()).unwrap().permissions().mode() & 0o777,
        0o700
    );
    assert_eq!(
        fs::metadata(fixture.closed(1))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );

    fs::write(fixture.0.path().join("input"), "1 1 2").unwrap();
    let ordinary = fixture.run(&["--json"]);
    let traced = fixture.run(&["--json", "--trace-history"]);
    assert!(!ordinary.status.success());
    assert_eq!(traced.status, ordinary.status);
    assert_eq!(traced.stderr, ordinary.stderr);
    assert_eq!(fixture.last()["summary"]["application"], "failed");
    let typed = fixture.cli(&["trace", "last", "--tessera"]);
    assert!(typed.status.success(), "{typed:?}");
    let typed: Value = serde_json::from_slice(&typed.stdout).unwrap();
    assert!(typed.is_array(), "{typed}");
    assert!(fixture.closed(2).exists());
}

#[test]
fn expiry_and_orphan_cleanup_on_read_and_collector_startup() {
    let fixture = Fixture::new();
    assert!(fixture.run(&["--trace-history"]).status.success());
    make_old(&fixture.closed(1));
    let orphan = fixture.active(0);
    private_file(&orphan, b"partial");
    error(
        fixture.cli(&["trace", "query", fixture.closed(1).to_str().unwrap()]),
        "trace last",
    );
    error(
        fixture.cli(&[
            "trace",
            "export",
            fixture.closed(1).to_str().unwrap(),
            "--to",
            "expired-export.json",
        ]),
        "trace last",
    );
    assert!(!fixture.0.path().join("expired-export.json").exists());
    error(fixture.cli(&["trace", "last"]), "no retained trace");
    assert!(!fixture.closed(1).exists());
    assert!(!orphan.exists());

    fixture.run(&["--trace-history"]);
    make_old(&fixture.closed(1));
    private_file(&orphan, b"partial");
    let next = fixture.run(&["--trace-history"]);
    assert!(next.status.success() && next.stderr.is_empty(), "{next:?}");
    assert!(!orphan.exists());
    assert!(fixture.closed(1).exists());
    assert!(!fixture.closed(2).exists());
    assert_eq!(fixture.last()["summary"]["application"], "ok");
}

#[test]
fn quota_evicts_oldest_closed_snapshots_and_never_evicts_active_runs() {
    let fixture = Fixture::new();
    fixture.setup_store();
    for sequence in 1..=16 {
        private_file(&fixture.closed(sequence), b"")
            .set_len(ARTIFACT)
            .unwrap();
    }
    let recorded = fixture.run(&["--trace-history"]);
    assert!(
        recorded.status.success() && recorded.stderr.is_empty(),
        "{recorded:?}"
    );
    assert!(!fixture.closed(1).exists());
    assert!(fixture.closed(2).exists());
    assert!(fixture.closed(17).exists());
    assert_eq!(fixture.last()["summary"]["application"], "ok");

    let mut running = Vec::new();
    for key in 0..16 {
        let file = private_file(&fixture.active(key), b"not a published trace");
        flock(&file, FlockOperation::NonBlockingLockExclusive).unwrap();
        running.push(file);
    }
    let ordinary = fixture.run(&[]);
    let refused = fixture.run(&["--trace-history"]);
    assert_eq!(refused.status, ordinary.status);
    assert_eq!(refused.stdout, ordinary.stdout);
    assert!(
        String::from_utf8_lossy(&refused.stderr).contains("quota exhausted"),
        "{refused:?}"
    );
    assert!(!fixture.closed(17).exists());
    assert!((0..16).all(|key| fixture.active(key).exists()));
    error(fixture.cli(&["trace", "last"]), "no retained trace");
    drop(running);
    let recovered = fixture.run(&["--trace-history"]);
    assert!(
        recovered.status.success() && recovered.stderr.is_empty(),
        "{recovered:?}"
    );
    assert_eq!(fixture.last()["summary"]["application"], "ok");
    assert!((0..16).all(|key| !fixture.active(key).exists()));
}

#[test]
fn only_the_owner_can_use_the_store_and_unpublished_data_is_never_selected() {
    let fixture = Fixture::new();
    fixture.setup_store();
    let baseline = fixture.run(&[]);
    fs::set_permissions(fixture.store(), Permissions::from_mode(0o750)).unwrap();
    let refused = fixture.run(&["--trace-history"]);
    assert_eq!(refused.status, baseline.status);
    assert_eq!(refused.stdout, baseline.stdout);
    assert!(
        String::from_utf8_lossy(&refused.stderr).contains("not private"),
        "{refused:?}"
    );
    error(fixture.cli(&["trace", "last"]), "not private");
    fs::set_permissions(fixture.store(), Permissions::from_mode(0o700)).unwrap();
    assert!(fixture.run(&["--trace-history"]).status.success());

    let stage = private_file(&fixture.active(0), b"{");
    flock(&stage, FlockOperation::NonBlockingLockExclusive).unwrap();
    assert_eq!(fixture.last()["summary"]["application"], "ok");
    assert!(fixture.active(0).exists());
    let closed = fixture.closed(1);
    fs::set_permissions(&closed, Permissions::from_mode(0o640)).unwrap();
    error(fixture.cli(&["trace", "last"]), "not private");
    fs::set_permissions(&closed, Permissions::from_mode(0o600)).unwrap();
    symlink(&closed, fixture.closed(2)).unwrap();
    error(fixture.cli(&["trace", "last"]), "not private");
    fs::remove_file(fixture.closed(2)).unwrap();

    let moved = fixture.0.path().join("moved");
    fs::rename(fixture.store(), &moved).unwrap();
    symlink(&moved, fixture.store()).unwrap();
    error(fixture.cli(&["trace", "last"]), "not private");
}
