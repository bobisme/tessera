#![cfg(unix)]
use std::{
    fs,
    io::Write,
    os::unix::{fs::PermissionsExt, net::UnixStream},
    path::PathBuf,
    process::Command,
    time::{Duration, Instant},
};

#[test]
#[ignore = "requires Lean 4.36.0"]
fn unseen_cutoffs() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("proofs");
    let log = dir.path().join("launches");
    let wrapper = dir.path().join("lean");
    let bin = std::env::var_os("TESSERA_LEAN")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            Command::new("mise")
                .args(["where", "lean@4.36.0"])
                .output()
                .ok()
                .filter(|o| o.status.success())
                .map(|o| {
                    PathBuf::from(String::from_utf8(o.stdout).unwrap().trim()).join("bin/lean")
                })
                .unwrap_or_else(|| "lean".into())
        });
    fs::write(
        &wrapper,
        r#"#!/bin/sh
printf '%s\n' "$1" >> "$TEST_LOG"
exec "$TEST_LEAN" "$@"
"#,
    )
    .unwrap();
    fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o700)).unwrap();
    let launches = || {
        let text = fs::read_to_string(&log).unwrap();
        (
            text.matches("-DwarningAsError=true").count(),
            text.matches("--run").count(),
        )
    };
    let file = |ext: &str| {
        fs::read_dir(&cache)
            .unwrap()
            .map(|e| e.unwrap().path())
            .find(|p| p.extension().is_some_and(|x| x == ext))
            .unwrap()
    };
    let run = |k: usize, mode: &str| {
        let path = dir.path().join(format!("quota{k}.tes"));
        fs::write(
            &path,
            include_str!("../examples/day1.tes").replacen("take(3)", &format!("take({k})"), 1),
        )
        .unwrap();
        let start = Instant::now();
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_tessera"));
        cmd.args(["check", "--explain-reuse"])
            .arg(&path)
            .env("TESSERA_LEAN", &wrapper)
            .env("TESSERA_CACHE_DIR", &cache)
            .env("TEST_LEAN", &bin)
            .env("TEST_LOG", &log)
            .env_remove("TESSERA_WORKER");
        match mode {
            "fresh" => {
                cmd.arg("--fresh");
            }
            "local" => {
                cmd.env("TESSERA_WORKER", "local");
            }
            _ => {}
        }
        let out = cmd.output().unwrap();
        let elapsed = start.elapsed();
        assert!(
            out.status.success() && out.stderr.is_empty(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let text = String::from_utf8(out.stdout).unwrap();
        let expected = if k == 3 || mode == "fresh" {
            "2 checked, 0 inactive, 0 from disk"
        } else {
            "1 checked, 0 inactive, 1 from disk"
        };
        assert!(text.contains(expected), "{text}");
        elapsed
    };
    let cold = run(3, "shared");
    assert_eq!(launches(), (1, 1));
    // An unauthenticated request must not reach the Lean worker.
    UnixStream::connect(file("sock"))
        .unwrap()
        .write_all(&[0; 36])
        .unwrap();
    let mut warm: Vec<Duration> = (4..=14).map(|k| run(k, "shared")).collect();
    warm.sort();
    assert_eq!(launches(), (1, 1));
    let module = run(15, "local");
    assert_eq!(launches(), (1, 2));
    fs::write(file("module"), "corrupt").unwrap();
    run(16, "local");
    assert_eq!(launches(), (2, 3));
    let fresh = run(3, "fresh");
    assert_eq!(launches(), (3, 4));
    std::thread::scope(|scope| {
        scope.spawn(|| run(1, "shared"));
        scope.spawn(|| run(2, "shared"));
    });
    assert_eq!(launches(), (3, 4));
    println!(
        "cold {cold:?}, compiled module {module:?}, unseen median {:?} (11 processes), fresh {fresh:?}",
        warm[5]
    );
}
