use std::io::Write;
use std::process::{Command, Stdio};

fn cli() -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_tessera"));
    c.arg("check");
    c
}

#[test]
fn program_guarantees_and_failure_witnesses() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("trial.tes");
    for (body, search, success, hints) in [
        (
            "x → sort → take 2 → take 3",
            false,
            false,
            ["no input can succeed", "has at most 2"],
        ),
        (
            "x → sort → take 2",
            false,
            true,
            [
                "length = 2, nonempty, nondecreasing",
                "Remaining runtime conditions",
            ],
        ),
        (
            "x → positive → sort",
            true,
            true,
            ["elements > 0", "No failure in 1555"],
        ),
        (
            "x / length(x)",
            true,
            true,
            ["no unresolved", "No failure in 1555"],
        ),
        (
            "sum(x) / length(x)",
            true,
            false,
            ["Failure witness: []", "division by zero"],
        ),
        (
            "x²",
            true,
            false,
            [
                "Failure witness: [-9223372036854775808]",
                "overflow at index 0",
            ],
        ),
    ] {
        std::fs::write(&file, format!("f(x) ← {body}")).unwrap();
        let mut command = cli();
        command.arg(&file).arg("--no-lean");
        if search {
            command.arg("--find-failure");
        }
        let result = command.output().unwrap();
        let out = String::from_utf8(result.stdout).unwrap();
        assert_eq!(result.status.success(), success, "{body}: {out}");
        for hint in hints {
            assert!(out.contains(hint), "{body}: {out}");
        }
    }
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
        "no eligible prefix",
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
        .arg("--fresh")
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

#[test]
fn reports_lines_as_written_below_a_spec() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("report.tes");
    let source = "\
# A comment, so that nothing starts on line 1.
pub report(xs)
  spec
    requires xs length ≥ 3
    requires xs nonempty
  ←
    total ← sum xs
    ⟨ total: total
      counts: frequencies xs → keysByCount(desc) → take 3 ⟩
";
    std::fs::write(&file, source).unwrap();
    let result = cli()
        .args(["--no-lean", "--find-failure"])
        .arg(&file)
        .output()
        .unwrap();
    let out = String::from_utf8(result.stdout).unwrap();
    for expected in [
        "assumed: line 4: requires input length ≥ 3",
        "assumed: line 5: requires input nonempty",
        "\n  line 7, %1: Sum of",
        "\n  line 9, %",
        "Failure witness: [0, 0, 0]\n  line 9: take 3",
    ] {
        assert!(out.contains(expected), "{expected}\n{out}");
    }
}

#[test]
fn names_the_file_of_a_condition_in_an_imported_helper() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("totals.tes"),
        "# Totals\n\npub total(xs) ← sum xs\n",
    )
    .unwrap();
    let file = dir.path().join("report.tes");
    std::fs::write(&file, "use totals (total)\n\npub report(xs) ← total(xs)\n").unwrap();
    let result = cli().arg("--no-lean").arg(&file).output().unwrap();
    let out = String::from_utf8(result.stdout).unwrap();
    assert!(out.contains("totals.tes:line 3, %1: Sum of"), "{out}");
}
