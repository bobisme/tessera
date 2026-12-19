use tessera::indexed::Program;
#[test]
#[ignore = "requires Lean"]
fn certified_state_and_mutation() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Slide.lean");
    for source in [F, "f(x) ← ∑i,j (x[i]-x[j])²", "f(x) ← ∑i,j x[i]-x[j]"] {
        let p = Program::parse(source).unwrap();
        let proof = p.discover_windows(256).unwrap().lean().unwrap();
        let wrong = proof.replace("= some (0", "= some (1");
        assert_ne!(proof, wrong);
        for (text, ok) in [(proof, true), (wrong, false)] {
            std::fs::write(&path, text).unwrap();
            let output = std::process::Command::new("lean")
                .arg("-DwarningAsError=true")
                .arg(&path)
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
}
const F: &str = "f(x) ← ∑i,j x[i]*x[j] + x[i]²*x[j] + x[i]*x[j]² + x[i]²*x[j]²";
#[test]
fn discover_without_factored_source() {
    let p = Program::parse(F).unwrap();
    assert_eq!(p.discover_windows(0).unwrap().lanes(), 2);
    let state = p.discover_windows(100).unwrap();
    assert_eq!(state.lanes(), 1);
    assert!(state.explain().contains("sum(1*x^1 + 1*x^2)"));
}
#[test]
fn preserve_order_and_windows() {
    for src in [
        F,
        "f(x) ← ∑i,j (x[i]-x[j])²",
        "f(x) ← ∑i,j x[i]²*x[j]-x[j]²*x[i]",
        "f(x) ← ∑i,j (x[i]²-x[i])*(x[j]²-x[j])",
    ] {
        let p = Program::parse(src).unwrap();
        let state = p.discover_windows(256).unwrap();
        for xs in [
            vec![],
            vec![1, 2, 3, i64::MAX, 0],
            vec![0, i64::MIN],
            (0..67).map(|i| i * 7919 % 23 - 11).collect(),
        ] {
            for w in [0, 1, 2, 5, 13, 80] {
                let expected = p
                    .plan()
                    .unwrap()
                    .windows(&xs, w)
                    .map(|v| v.into_iter().flatten().collect());
                assert_eq!(state.windows(&xs, w), expected, "{src} {w}");
            }
        }
    }
}
