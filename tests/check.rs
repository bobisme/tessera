use std::io::Write;
use std::process::{Command, Stdio};

fn cli() -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_tessera"));
    c.arg("check");
    c
}

#[test]
fn numeric_conditions_without_lean() {
    let result = cli()
        .env("TESSERA_LEAN", "/missing/lean")
        .args(["examples/stats.tes", "--input", "examples/stats.txt"])
        .output()
        .unwrap();
    assert!(result.status.success());
    let out = String::from_utf8(result.stdout).unwrap();
    for hint in [
        "mean: Real",
        "length(%0) > 0",
        "Sample passed: ⟨mean: 3, variance: 2⟩",
        "no eligible ranking",
    ] {
        assert!(out.contains(hint), "{out}");
    }
}

#[test]
fn missing_checker_and_short_input() {
    let result = cli()
        .env("TESSERA_LEAN", "/missing/lean")
        .arg("examples/day1.tes")
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(
        String::from_utf8(result.stdout)
            .unwrap()
            .contains("Lean: unconfirmed")
    );
    let mut child = cli()
        .args(["examples/day1.tes", "--no-lean", "--input", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(b"2 2 3").unwrap();
    let result = child.wait_with_output().unwrap();
    assert!(!result.status.success());
    let out = String::from_utf8(result.stdout).unwrap();
    assert!(
        out.contains("distinct keys")
            && out.contains("Sample failed: line 3")
            && out.contains("Lean: skipped")
    );
}

#[test]
fn bounded_search_distinguishes_direction() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("edited.tes");
    std::fs::write(
        &path,
        include_str!("../examples/day1.tes").replace("desc", "asc"),
    )
    .unwrap();
    let result = cli()
        .arg(path)
        .args(["--against", "examples/day1.tes", "--no-lean"])
        .output()
        .unwrap();
    assert!(!result.status.success());
    let out = String::from_utf8(result.stdout).unwrap();
    for hint in [
        "Counterexample: [2, 2, 3, 5, 7]",
        "most: Int(30)",
        "most: Int(105)",
    ] {
        assert!(out.contains(hint), "{out}");
    }
}

#[test]
fn compare_domain_and_types() {
    let parse = |source| tessera::parse(source).unwrap();
    let short = parse("f(x) ← x → take 7");
    assert!(
        short
            .compare(&short, None)
            .unwrap_err()
            .contains("inconclusive")
    );
    assert!(
        short
            .compare(&parse("f(x) ← x"), None)
            .unwrap_err()
            .contains("Counterexample: []")
    );
    let real = parse("f(x) ← sum(x) / length(x)");
    let int = parse("f(x) ← sum(x)");
    assert!(
        real.compare(&int, Some(&[3]))
            .unwrap_err()
            .contains("Real(3.0)")
    );
    let left = parse("f(x) ← x → positive");
    let right = parse("f(x) ← x");
    assert!(left.compare(&right, None).unwrap().contains("5461"));
    assert!(
        left.compare(&right, Some(&[-1]))
            .unwrap_err()
            .contains("[-1]")
    );
}

#[test]
#[ignore = "requires Lean 4.36.0"]
fn batch_lean_and_recovery() {
    let mut child = cli()
        .arg("--batch")
        .arg("--explain-reuse")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"examples/day1.tes\nexamples/day1.txt\nexamples/day1-glyph.tes\n")
        .unwrap();
    let result = child.wait_with_output().unwrap();
    assert!(!result.status.success());
    let out = String::from_utf8(result.stdout).unwrap();
    assert_eq!(out.matches("Lean: checked").count(), 2, "{out}");
    assert!(out.contains("Claims: 2 retained, 0 restored, 0 checked"));
    assert!(out.contains("StableTop.correct, checked on revision 1"));
    assert_eq!(out.matches("Status: failed").count(), 1);
    assert!(out.ends_with("Status: requested checks passed\n"));
}
