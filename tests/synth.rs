use tessera::{Safety, parse, synthesize};
include!("support/contract.rs");

fn cli() -> std::process::Command {
    let mut cli = std::process::Command::new(env!("CARGO_BIN_EXE_tessera"));
    cli.arg("synth");
    cli
}

#[test]
fn guided_search_and_control_emit_identical_source() {
    let run = |extra: &[&str]| {
        let out = cli()
            .args(["examples/specs/positive-three.tes", "--no-lean"])
            .args(extra)
            .output()
            .unwrap();
        assert!(out.status.success());
        String::from_utf8(out.stdout).unwrap()
    };
    assert!(run(&[]).contains("backward steps"));
    assert!(run(&["--enumerate"]).contains("forward enumeration"));
    let source = run(&["--source"]);
    assert!(source.starts_with("requires input"));
    assert_eq!(source, run(&["--enumerate", "--source"]));
}

#[test]
fn emits_only_after_requested_checks() {
    let fixture_three = contract!("../examples/specs/smallest-three.tes");
    use std::{io::Write, process::Stdio};
    for (args, message) in [
        (
            vec!["examples/specs/smallest-three.tes"],
            "Lean: unconfirmed",
        ),
        (vec!["examples/specs/smallest-pair.tes"], "Ambiguous"),
        (
            vec![
                "examples/specs/smallest-three.tes",
                "--no-lean",
                "--input",
                "-",
            ],
            "Sample failed",
        ),
        (vec!["-", "--input", "-"], "usage:"),
    ] {
        let output = cli()
            .args(args)
            .arg("--source")
            .env("TESSERA_LEAN", "/missing/lean")
            .output()
            .unwrap();
        assert!(!output.status.success() && output.stdout.is_empty());
        assert!(String::from_utf8_lossy(&output.stderr).contains(message));
    }
    let mut child = cli()
        .args(["-", "--no-lean", "--source"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(include_bytes!("../examples/specs/smallest-three.tes"))
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        format!("{}\n", synthesize(fixture_three).unwrap().source)
    );
}

#[test]
#[ignore = "requires Lean 4.36.0"]
fn verifies_selected_plan_and_runs_sample() {
    let out = cli()
        .arg("--fresh")
        .args([
            "examples/specs/smallest-three.tes",
            "--input",
            "examples/prefixes.txt",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8(out.stdout).unwrap();
    for part in [
        "f(xs) ← xs → sort → take(3)",
        "All promises inferred",
        "Lean 4.36.0 checked StableTop.smallest_correct",
        "Sample passed: ⟨result: [-2, -1, 0]⟩",
    ] {
        assert!(text.contains(part), "{text}");
    }
}

#[test]
#[ignore = "requires Lean 4.36.0"]
fn synthesized_plans_share_receipts() {
    let dir = tempfile::tempdir().unwrap();
    let mut check = std::process::Command::new(env!("CARGO_BIN_EXE_tessera"));
    check.args(["check", "--fresh", "--explain-reuse"]);
    for k in [0, 1, 2, 3, 4, 16, 17, 64] {
        for kind in ["smallest", "largest"] {
            for order in ["nondecreasing", "nonincreasing"] {
                let header = format!(
                    "requires input length ≥ {k}\nensures result length = {k}\nensures result {kind}-of input\nensures result {order}"
                );
                let path = dir.path().join(format!("{kind}-{k}-{order}.tes"));
                std::fs::write(&path, synthesize(&header).unwrap().source).unwrap();
                check.arg(path);
            }
        }
    }
    let out = check.output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success(), "{text}");
    assert_eq!(text.matches("Status: requested checks passed").count(), 32);
    assert_eq!(text.matches("Lean: checked ordered prefixes").count(), 24);
    assert_eq!(text.matches("list model only; 1 reused").count(), 12);
    assert_eq!(text.matches(" / StableTop.smallest_correct,").count(), 10);
    assert_eq!(text.matches(" / StableTop.reverse_correct,").count(), 14);
}

#[test]
fn shortest_guard_free_programs() {
    let fixture_three = contract!("../examples/specs/smallest-three.tes");
    for (header, body) in [
        (fixture_three.to_owned(), "xs → sort → take(3)"),
        (
            fixture_three.replace("nondecreasing", "nonincreasing"),
            "xs → sort → take(3) → reverse",
        ),
        (
            fixture_three.replace("smallest", "largest"),
            "xs → sort → reverse → take(3) → reverse",
        ),
        (
            fixture_three
                .replace("smallest", "largest")
                .replace("nondecreasing", "nonincreasing"),
            "xs → sort → reverse → take(3)",
        ),
        (
            format!("requires input nondecreasing\n{fixture_three}"),
            "xs → take(3)",
        ),
        ("ensures result length = 0".into(), "xs → take(0)"),
        (
            "ensures result permutation-of input\nensures result nonincreasing".into(),
            "xs → sort → reverse",
        ),
        (
            "requires input length = 1\nensures result permutation-of input".into(),
            "xs",
        ),
    ] {
        let s = synthesize(&header).unwrap();
        assert_eq!(s.source, format!("{}\n\nf(xs) ← {body}", header.trim_end()));
        assert_eq!(parse(&s.source).unwrap().analyze().safety, Safety::Safe);
    }
    let s = synthesize(fixture_three).unwrap();
    assert!(s.graph.plan(false).contains("StableTop.smallest_correct"));
    assert_eq!(
        s.graph.run(vec![9, 1, 4, 1, -3], false).unwrap(),
        "⟨result: [-3, 1, 1]⟩"
    );
    assert!(
        s.graph
            .run(vec![1, 2], false)
            .unwrap_err()
            .contains("requires input")
    );
}

#[test]
fn refuses_to_guess_or_change_the_domain() {
    for (source, reason) in [
        (
            contract!("../examples/specs/smallest-pair.tes"),
            "Ambiguous",
        ),
        (
            "ensures result length = 4\nensures result submultiset-of input",
            "No valid output",
        ),
        (
            "requires input length = 999\nensures result permutation-of input",
            "inconclusive",
        ),
        (
            "requires input length = 0\nrequires input nonempty",
            "Empty input domain",
        ),
        (include_str!("../examples/sort.tes"), "standalone"),
    ] {
        assert!(
            synthesize(source).err().unwrap().contains(reason),
            "{source}"
        );
    }
}
