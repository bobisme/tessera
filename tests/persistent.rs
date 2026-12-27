#![cfg(unix)]
use std::{fs, process::Command, time::Instant};

#[test]
fn fresh_requires_verification() {
    for (cmd, path) in [
        ("check", "examples/day1.tes"),
        ("synth", "examples/specs/top-three-seven.tes"),
        ("learn", "corpus/quotas"),
    ] {
        for flags in [["--no-lean", "--fresh"], ["--fresh", "--no-lean"]] {
            let output = Command::new(env!("CARGO_BIN_EXE_tessera"))
                .args([cmd, path])
                .args(flags)
                .output()
                .unwrap();
            assert!(!output.status.success() && output.stdout.is_empty());
            assert!(String::from_utf8_lossy(&output.stderr).contains("usage:"));
        }
    }
}

#[test]
#[ignore = "requires Lean 4.36.0"]
fn independent_processes() {
    let tmp = tempfile::tempdir().unwrap();
    let cache = tmp.path().join("proofs");
    let cli = || {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_tessera"));
        cmd.env("TESSERA_CACHE_DIR", &cache);
        cmd
    };
    let run = |args: &[&str]| {
        let start = Instant::now();
        let out = cli().args(args).output().unwrap();
        let elapsed = start.elapsed();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        (String::from_utf8(out.stdout).unwrap(), elapsed)
    };
    let check = |path: &str| run(&["check", "--explain-reuse", path]);
    let day = "examples/day1.tes";
    let (text, cold) = check(day);
    assert!(
        text.contains("2 checked, 0 inactive, 0 from disk"),
        "{text}"
    );
    let mut warm = vec![];
    for _ in 0..11 {
        let (text, duration) = check("examples/day1-other.tes");
        assert!(
            text.contains("0 checked, 0 inactive, 2 from disk"),
            "{text}"
        );
        warm.push(duration);
    }
    warm.sort();
    let edit = tmp.path().join("edit.tes");
    fs::write(
        &edit,
        include_str!("../examples/day1.tes").replacen("take(3)", "take(5)", 1),
    )
    .unwrap();
    let (text, mixed) = check(edit.to_str().unwrap());
    assert!(
        text.contains("1 checked, 0 inactive, 1 from disk"),
        "{text}"
    );
    let (text, replay) = run(&["check", day, "--fresh", "--explain-reuse"]);
    assert!(text.contains("2 checked, 0 inactive, 0 from disk"));
    println!(
        "Day 1 wall time: cold {cold:?}, warm median {:?} (11 launches), mixed {mixed:?}, fresh {replay:?}",
        warm[5]
    );
    let hits = check(day).0;
    let receipt = fs::read_dir(&cache)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|p| {
            p.extension().is_some_and(|ext| ext == "json")
                && hits.contains(p.file_stem().unwrap().to_str().unwrap())
        })
        .unwrap();
    let mut doc: serde_json::Value = serde_json::from_slice(&fs::read(&receipt).unwrap()).unwrap();
    doc["receipt"]["axioms"] = serde_json::json!([]);
    fs::write(&receipt, doc.to_string()).unwrap();
    assert!(check(day).0.contains("1 checked, 0 inactive, 1 from disk"));
    assert!(check(day).0.contains("0 checked, 0 inactive, 2 from disk"));
    assert!(
        !cli()
            .args(["check", day])
            .env("TESSERA_LEAN", tmp.path().join("missing"))
            .output()
            .unwrap()
            .status
            .success()
    );
    for args in [
        ["synth", "examples/specs/top-three-seven.tes"],
        ["learn", "corpus/quotas"],
    ] {
        run(&args);
        let text = run(&args).0;
        assert!(text.contains("reused from disk:"), "{text}");
    }
}
