use tessera::composite::Program;
const OVERLAP: &str = include_str!("../examples/overlap.tes");

#[test]
fn branching_circuits_preserve_shapes_and_source_errors() {
    let p = Program::parse(OVERLAP).unwrap();
    let plan = p.explain();
    assert!(
        plan.contains("Shift circuit") && !plan.contains("factors []"),
        "{plan}"
    );
    for w in 2..=32 {
        for op in ["+", "-"] {
            let src = format!(
                "f(x) ←\n  a ← x → windowSum {}\n  b ← x → windowSum {w} → lagDiff {w}\n  a {op} b",
                w * 2
            );
            let p = Program::parse(&src).unwrap();
            for n in [0, 1, w, 2 * w - 1, 2 * w, 201] {
                let xs = (0..n)
                    .map(|i| ((i * i + 37 * w) % 139) as i64 - 69)
                    .collect::<Vec<_>>();
                assert_eq!(p.run(&xs), p.reference(&xs), "{src}");
            }
        }
    }
    let mut xs = [0; 16];
    xs[0] = i64::MAX;
    xs[1] = 1;
    assert!(p.reference(&xs).is_err());
    assert_eq!(p.run(&xs), p.reference(&xs));
    let bad = Program::parse(&OVERLAP.replace("windowSum 16", "windowSum 15")).unwrap();
    assert!(!bad.explain().contains("Shift circuit"));
    assert_eq!(bad.run(&xs), bad.reference(&xs));
}

#[test]
#[ignore = "requires Lean"]
fn replay_circuit_and_reject_corruption() {
    let proof = Program::algebra(&[Program::parse(OVERLAP).unwrap()]).unwrap();
    let wrong = proof.replace("def r0 : Kernel := [0,", "def r0 : Kernel := [1,");
    assert_ne!(wrong, proof);
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("Circuit.lean");
    for (text, ok) in [(proof, true), (wrong, false)] {
        std::fs::write(&file, text).unwrap();
        let output = std::process::Command::new("lean")
            .arg("-DwarningAsError=true")
            .arg(&file)
            .output()
            .unwrap();
        assert_eq!(
            output.status.success(),
            ok,
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
    }
}
