use tessera::indexed::Program;
use tessera::indexed::WindowRules;
#[test]
fn matching_readouts_need_no_coordinate_search() {
    for source in [
        "f(x) ← ∑i,j (x[i]-x[j])²",
        "f(x) ← ∑i,j (x[i]²-x[j]²)²",
        "f(x) ← ∑i,j x[i]*x[j]²",
    ] {
        let p = Program::parse(source).unwrap();
        let s = p.discover_windows(4096).unwrap();
        assert_eq!(s.trials(), 0);
        assert_eq!(
            s.windows(&[1, 2, 3], 3).unwrap(),
            p.reference(&[1, 2, 3]).unwrap()
        );
    }
    let p = Program::parse(F).unwrap();
    assert!(p.discover_windows(32).unwrap().trials() > 0);
}
#[test]
fn generalize_exponent_offsets() {
    let p = Program::parse("f(x) ← ∑i,j (x[i]²-x[i])*(x[j]²-x[j])").unwrap();
    let mut rules = WindowRules::default();
    rules.learn(&p.discover_windows(64).unwrap());
    let saved = rules.save();
    let rules = WindowRules::load(&saved).unwrap();
    let other = Program::parse("f(x) ← ∑i,j x[i]*x[j]*(x[i]-x[i]²)*(x[j]-x[j]²)").unwrap();
    let cold = other.discover_windows(1).unwrap();
    let warm = other.search_windows(1, &rules).unwrap();
    assert_eq!((cold.trials(), warm.trials()), (1, 1));
    assert_eq!((cold.lanes(), warm.lanes()), (2, 1));
    let xs = [2, -3, 4, -5, 6, 7];
    assert_eq!(warm.windows(&xs, 3), cold.windows(&xs, 3));
    for bad in ["[[1,3,2]]", "[[0,1,4]]", "[[1,1,2],[1,1,1]]"] {
        assert!(WindowRules::load(bad).is_err());
    }
}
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
fn native_guard_cannot_erase_overflow() {
    let p = Program::parse(F).unwrap();
    let state = p.discover_windows(256).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("generated.rs");
    let bin = dir.path().join("generated");
    let input = [1, 2, 3, -1, -2, 0];
    let answer = state.windows(&input, 3).unwrap();
    std::fs::write(
        &src,
        format!(
            r#"{}
fn main(){{
    assert_eq!(sliding(&{input:?},3),Some(vec!{answer:?}));
    assert_eq!(sliding(&[i64::MIN;3],3),None);
    assert_eq!(sliding(&[],0),None);
    assert_eq!(sliding(&[],1),Some(vec![]));
}}"#,
            state.rust()
        ),
    )
    .unwrap();
    assert!(
        std::process::Command::new("rustc")
            .arg(&src)
            .arg("-o")
            .arg(&bin)
            .status()
            .unwrap()
            .success()
    );
    assert!(std::process::Command::new(bin).status().unwrap().success());
}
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
