use std::time::{Duration, Instant};
include!("support/contract.rs");

use tessera::{Library, Safety};

#[test]
fn compare_searches() {
    let fixture_pos = contract!("../examples/specs/positive-three.tes");
    for wide in [false, true] {
        let mut lib = Library::default();
        if wide {
            // Competing permutation helpers preserve length and pass every
            // call boundary. Only the direction and remaining depth prune them.
            for (name, body) in [
                ("turn", "reverse"),
                ("twice", "reverse → reverse"),
                ("ordered", "sort"),
                ("again", "sort → sort"),
                ("turned", "reverse → sort"),
                ("repeat", "reverse → sort → sort"),
                ("stable", "sort → reverse → reverse"),
                ("reset", "sort → reverse → sort"),
            ] {
                lib.add(
                    name,
                    &format!("ensures result permutation-of input\nf(x) ← x → {body}"),
                )
                .unwrap();
            }
        }
        let mut paths = [0; 2];
        let mut elapsed = [Duration::ZERO; 2];
        let mut steps = 0;
        let mut targets = 0;
        for k in [2, 3, 7, 17] {
            for filtered in [false, true] {
                for kind in ["smallest", "largest"] {
                    for order in ["nondecreasing", "nonincreasing"] {
                        let mut header = fixture_pos
                            .replace('3', &k.to_string())
                            .replace("smallest", kind)
                            .replace("nonincreasing", order);
                        if !filtered {
                            header = header
                                .replace("positive-count", "length")
                                .replace("positive-input", "input");
                        }
                        let mut source = None;
                        for i in [targets % 2, 1 - targets % 2] {
                            let start = Instant::now();
                            let s = if i == 0 {
                                lib.enumerate(&header)
                            } else {
                                lib.synthesize(&header)
                            }
                            .unwrap();
                            elapsed[i] += start.elapsed();
                            paths[i] += s.candidates;
                            steps += s.search.transitions;
                            assert_eq!(s.search.transitions > 0, i == 1);
                            assert_eq!(s.graph.analyze().safety, Safety::Safe);
                            assert_eq!(s.graph.contract_sites().len(), 1, "{}", s.source);
                            if let Some(previous) = source.replace(s.source.clone()) {
                                assert_eq!(previous, s.source);
                            }
                        }
                        targets += 1;
                    }
                }
            }
        }
        println!(
            "wide={wide}: {targets} targets, forward/guided paths {paths:?}, {steps} backward steps, elapsed {elapsed:?}"
        );
        assert!(paths[1] < paths[0]);
    }
}

#[test]
fn optimistic_depth_cannot_bypass_call_requirement() {
    let fixture_pos = contract!("../examples/specs/positive-three.tes");
    let mut lib = Library::default();
    lib.add(
        "restricted",
        &format!(
            "requires input distinct\n{fixture_pos}\nf(x) ← x → positive → sort → take 3 → reverse"
        ),
    )
    .unwrap();
    let s = lib.synthesize(fixture_pos).unwrap();
    assert!(s.helpers.is_empty());
    assert_eq!(s.search.stages, 4);
    assert_eq!(s.search.depths_skipped, 0);
    assert_eq!(s.source, lib.enumerate(fixture_pos).unwrap().source);
    for header in [
        fixture_pos.replace('3', "1"),
        format!("requires input distinct\n{fixture_pos}"),
        "ensures result length = 0".into(),
    ] {
        let s = lib.synthesize(&header).unwrap();
        assert_eq!(s.search.transitions, 0);
        assert_eq!(s.source, lib.enumerate(&header).unwrap().source);
    }
}

#[test]
#[ignore = "requires Lean 4.36.0"]
fn expanded_proof() {
    let fixture_pos = contract!("../examples/specs/positive-three.tes");
    let mut lib = Library::default();
    let body = format!("{}sort → take 3", "reverse → ".repeat(12));
    lib.add(
        "low",
        &format!(
            "{} \nf(x) ← x → {body}",
            contract!("../examples/specs/smallest-three.tes").trim_end()
        ),
    )
    .unwrap();
    let s = lib.synthesize(fixture_pos).unwrap();
    assert_eq!(s.source, lib.enumerate(fixture_pos).unwrap().source);
    assert!(
        s.source.ends_with("xs → positive → low → reverse"),
        "{}",
        s.source
    );
    assert_eq!(s.graph.contract_sites().len(), 2);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("expanded.tes");
    std::fs::write(&path, s.source).unwrap();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_tessera"))
        .args(["check", "--fresh", "--explain-reuse"])
        .arg(path)
        .output()
        .unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(
        out.status.success() && text.matches("/ composed selection proof,").count() == 2,
        "{text}"
    );
}
