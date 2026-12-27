use std::process::Command;
include!("support/contract.rs");

use tessera::{Library, parse};

const FAMILY: &str = "requires input length ≥ k
ensures result length = k
ensures result smallest-of input
ensures result nondecreasing

smallest(k, xs) ← xs → sort → take(k)";

#[test]
fn discovery_pools_only_matching_safe_uses() {
    let mut corpus = vec![];
    for k in 2..=5 {
        for _ in 0..2 {
            corpus.push(
                parse(&format!(
                    "requires input length ≥ {k}\nf(x) ← x → sort → take {k}"
                ))
                .unwrap(),
            );
        }
        corpus.push(parse(&format!("f(x) ← x → sort → take {k}")).unwrap());
        corpus.push(
            parse(&format!(
                "requires input length ≥ {k}\nf(x) ← x → reverse → take {k}"
            ))
            .unwrap(),
        );
    }
    assert!(tessera::learn(&corpus).unwrap().helpers.is_empty());
    for k in 2..=5 {
        corpus.push(
            parse(&format!(
                "requires input length ≥ {k}\nf(x) ← x → sort → take {k}"
            ))
            .unwrap(),
        );
    }
    let d = tessera::learn(&corpus).unwrap();
    assert_eq!(d.helpers.len(), 1);
    let h = &d.helpers[0];
    assert_eq!(h.quotas, [2, 3, 4, 5]);
    assert_eq!((h.uses, h.cost, h.saved), (12, 10, 2));
    assert_eq!(h.source, FAMILY.replace("smallest(", "learned1("));
    let s = d
        .library()
        .unwrap()
        .synthesize(contract!("../examples/specs/smallest-seven.tes"))
        .unwrap();
    assert_eq!(s.helpers, ["learned1"]);
    assert!(s.source.contains("learned1(xs) ← xs → sort → take(7)"));
}

#[test]
fn binds_only_from_target_and_rechecks() {
    let mut lib = Library::default();
    lib.add("low", FAMILY).unwrap();
    for k in [7, 13, 0, 1, 17] {
        let goal = contract!("../examples/specs/smallest-three.tes").replace('3', &k.to_string());
        let s = lib.synthesize(&goal).unwrap();
        if k > 0 {
            assert_eq!(s.helpers, ["low"]);
            assert!(
                s.source
                    .contains(&format!("low(xs) ← xs → sort → take({k})"))
            );
            assert!(s.graph.run(vec![1; k - 1], false).is_err());
        }
        assert!(parse(&s.source).unwrap().run(vec![1; k], false).is_ok());
    }
    let s = lib
        .synthesize("ensures result permutation-of input\nensures result nondecreasing")
        .unwrap();
    assert!(s.helpers.is_empty());
}

#[test]
fn rejects_mismatched_parameters_and_false_contracts() {
    for bad in [
        FAMILY.replace("take(k)", "take(2)"),
        FAMILY.replace("≥ k", "≥ 2"),
        FAMILY.replace("= k", "= 2"),
        FAMILY.replace("smallest-of", "largest-of"),
        FAMILY.replace("take(k)", "take(k) → take(k)"),
    ] {
        assert!(Library::default().add("bad", &bad).is_err(), "{bad}");
    }
}

#[test]
fn learning_withholds_templates_if_requested_lean_check_fails() {
    for skip in [false, true] {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_tessera"));
        cmd.env("TESSERA_LEAN", "/missing/lean").args([
            "learn",
            "corpus/quotas",
            "--source",
            "learned1",
        ]);
        if skip {
            cmd.arg("--no-lean");
        }
        let out = cmd.output().unwrap();
        assert_eq!(out.status.success(), skip);
        if skip {
            assert!(String::from_utf8_lossy(&out.stdout).contains("learned1(k, xs)"));
        } else {
            assert!(out.stdout.is_empty());
            assert!(String::from_utf8_lossy(&out.stderr).contains("Lean: unconfirmed"));
        }
    }
}

#[test]
#[ignore = "requires Lean 4.36.0"]
fn exported_template_checks_new_claims_and_reuses_only_matching_quotas() {
    let cli = || Command::new(env!("CARGO_BIN_EXE_tessera"));
    let dir = tempfile::tempdir().unwrap();
    let template = dir.path().join("family.template");
    let out = cli()
        .args(["learn", "corpus/quotas", "--source", "learned1"])
        .output()
        .unwrap();
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        FAMILY.replace("smallest(", "learned1(")
    );
    std::fs::write(&template, out.stdout).unwrap();
    let mut check = cli();
    check.args(["check", "--fresh", "--explain-reuse"]);
    for k in [7, 13] {
        let goal = dir.path().join(format!("low{k}.tes"));
        std::fs::write(
            &goal,
            include_str!("../examples/specs/smallest-seven.tes").replace('7', &k.to_string()),
        )
        .unwrap();
        for (flag, arg, name) in [
            ("--learn", "corpus/quotas".to_string(), "learned1"),
            ("--use", format!("low={}", template.display()), "low"),
        ] {
            let out = cli()
                .arg("synth")
                .arg(&goal)
                .args([flag, &arg, "--source", "--no-lean"])
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
            let text = String::from_utf8(out.stdout).unwrap();
            assert!(text.contains(&format!("{name}(xs) ← xs → sort → take({k})\n")));
            let path = dir.path().join(format!("{name}{k}.tes"));
            std::fs::write(&path, text).unwrap();
            check.arg(path);
        }
    }
    let out = check.output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success(), "{text}");
    assert_eq!(text.matches(" / StableTop.smallest_correct,").count(), 4);
    assert_eq!(text.matches("list model only; 1 reused").count(), 2);
    assert_eq!(
        text.matches("checked StableTop.selection_contract for all k")
            .count(),
        1,
        "{text}"
    );
    assert_eq!(
        text.matches("reused StableTop.selection_contract for all k")
            .count(),
        3,
        "{text}"
    );
}
