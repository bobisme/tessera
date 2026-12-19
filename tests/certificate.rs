use std::process::Command;
use tessera::parse;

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
