use std::process::Command;
include!("support/contract.rs");

use tessera::parse;

#[test]
fn synthesis_export_and_atomic_failure() {
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_tessera"))
            .arg("synth")
            .args(args)
            .env("TESSERA_LEAN", "/missing")
            .output()
            .unwrap()
    };
    let joint = "examples/specs/top-three-seven.tes";
    let export = run(&[joint, "--certificate"]);
    assert!(export.status.success());
    let text = String::from_utf8(export.stdout).unwrap();
    assert!(text.starts_with("import StableTop\n"));
    assert!(text.contains("Graph.Selection.Certified [(.distinct, 7)]"));
    assert!(text.contains("], 3, .frequency true)"));
    assert!(text.contains("], 7, .frequency true)"));
    assert!(text.contains("Graph.Selection.certified tesseraProof0 rfl"));
    assert!(!text.contains(":= by"));
    let control = run(&[joint, "--certificate", "--branch-proofs"]);
    assert!(control.status.success());
    let text = String::from_utf8(control.stdout).unwrap();
    assert_eq!(text.matches("-- tessera:branch ").count(), 1);
    assert!(text.contains("y0.length = 3 ∧ FrequencyResult true xs y0"));
    assert!(text.contains("y1.length = 7 ∧ FrequencyResult true xs y1"));
    for args in [
        &[joint, "--certify", "--source", "--fresh"][..],
        &[joint, "--certify", "--no-lean"],
        &[joint, "--certificate", "--source"],
        &[joint, "--branch-proofs"],
        &["examples/specs/first-three.tes", "--certificate"],
        &["examples/specs/first-three.tes", "--certify", "--source"],
    ] {
        let out = run(args);
        assert!(!out.status.success() && out.stdout.is_empty(), "{args:?}");
    }
}

#[cfg(unix)]
#[test]
#[ignore = "requires Lean 4.36.0"]
fn synthesis_reuses_terms_across_clients_only_in_shared_worker() {
    let dir = tempfile::tempdir().unwrap();
    let cache = if cfg!(target_os = "linux") {
        // Exceed the Unix socket pathname limit even under a short TMPDIR.
        dir.path().join("long-cache-path".repeat(8)).join("cache")
    } else {
        dir.path().join("cache")
    };
    for (file, fresh, expected) in [
        ("examples/specs/frequency-summary.tes", false, "0/2"),
        ("examples/specs/top-three-seven.tes", false, "1/1"),
        ("examples/specs/top-three-seven.tes", true, "0/1"),
        ("examples/specs/frequency-summary.tes", false, "2/2"),
    ] {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_tessera"));
        cmd.args(["synth", file, "--certify", "--branch-proofs"])
            .env_remove("TESSERA_WORKER")
            .env("TESSERA_CACHE_DIR", &cache);
        if fresh {
            cmd.arg("--fresh");
        }
        let out = cmd.output().unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let text = String::from_utf8(out.stdout).unwrap();
        assert!(
            text.contains(&format!("Selection proofs reused: {expected}.")),
            "{text}\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

#[test]
fn extra_output_clause_blocks_whole_certificate() {
    let s = tessera::synthesize(contract!("../examples/specs/top-three-seven.tes")).unwrap();
    let source = format!("ensures extended distinct\n{}", s.source);
    let graph = parse(&source).unwrap();
    assert!(
        graph
            .checked_certificate()
            .unwrap_err()
            .contains("extended")
    );
    assert!(
        graph
            .selection_certificate()
            .unwrap_err()
            .contains("extended")
    );
}

#[test]
#[ignore = "requires Lean 4.36.0"]
fn certified_source_reparses() {
    let out = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .args([
            "synth",
            "examples/specs/positive-three.tes",
            "--certify",
            "--fresh",
            "--source",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let emitted = parse(&String::from_utf8(out.stdout).unwrap()).unwrap();
    let expected = tessera::synthesize(contract!("../examples/specs/positive-three.tes")).unwrap();
    assert_eq!(
        emitted.selection_certificate().unwrap(),
        expected.graph.selection_certificate().unwrap()
    );
}

#[test]
fn export_is_independent_of_notation_and_lean_installation() {
    let named = parse(include_str!("../examples/day1.tes")).unwrap();
    let glyph = parse(include_str!("../examples/day1-glyph.tes")).unwrap();
    assert_eq!(named.certificate(), glyph.certificate());
    let out = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .args(["plan", "examples/day1.tes", "--certificate"])
        .env("TESSERA_LEAN", "/missing")
        .output()
        .unwrap();
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8(out.stdout).unwrap().trim_end(),
        format!(
            "import StableTop\n{}#print axioms tesseraProof0",
            named.certificate()
        )
    );
    let failed = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .args(["certify", "examples/day1.tes", "--fresh"])
        .env("TESSERA_LEAN", "/missing")
        .output()
        .unwrap();
    assert!(!failed.status.success() && failed.stdout.is_empty());
}

#[test]
#[ignore = "requires Lean 4.36.0"]
fn graph_proof_replays_without_disk_claims() {
    let tmp = tempfile::tempdir().unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .args(["certify", "examples/prefixes.tes"])
        .env("TESSERA_CACHE_DIR", tmp.path().join("private"))
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("4 prefix rewrites") && text.contains("Quot.sound"));
    assert!(
        !std::fs::read_dir(tmp.path().join("private"))
            .unwrap()
            .any(|e| e.unwrap().path().extension().is_some_and(|s| s == "json"))
    );
}
