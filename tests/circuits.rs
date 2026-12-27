use tessera::composite::CircuitLibrary;
use tessera::composite::Program;
const OVERLAP: &str = include_str!("../examples/overlap.tes");
const OTHER: &str = "f(x) ←\n  a ← x → windowSum(8)\n  a + a";

fn compile(source: &str, extra: &str) -> std::process::Output {
    let p = Program::parse(source).unwrap();
    let code = p.rust().unwrap();
    assert!(code.contains("fn shift_values"));
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("native.rs");
    let bin = dir.path().join("native");
    std::fs::write(&src, format!("{code}\n{extra}")).unwrap();
    let build = std::process::Command::new("rustc")
        .args(["--edition=2024", "--test", "-O"])
        .arg(&src)
        .arg("-o")
        .arg(&bin)
        .output()
        .unwrap();
    assert!(
        build.status.success(),
        "{}",
        String::from_utf8_lossy(&build.stderr)
    );
    let out = std::process::Command::new(bin)
        .args(["--nocapture", "--test-threads=1"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    out
}

#[test]
fn compiled_circuits_agree_with_checked_graph() {
    for source in [
        OVERLAP,
        &OVERLAP.replace("16", "32").replace("(8)", "(16)"),
        &OVERLAP.replace("total + change", "total - change"),
        "f(x) ←\n  a ← x → windowSum(8)\n  a - a",
    ] {
        compile(
            source,
            r#"
#[test]
fn compare(){
    for n in 0..100{
        let xs=(0..n).map(|i|(i*31%47) as i64-21).collect::<Vec<_>>();
        assert_eq!(kernel(&xs),checked(&xs));
        assert_eq!(kernel(&vec![i64::MIN;n]),checked(&vec![i64::MIN;n]));
    }
    let mut xs=[0;32];
    xs[0]=i64::MAX;
    assert_eq!(kernel(&xs),checked(&xs));
    xs[1]=1;
    assert!(kernel(&xs).is_none());
}
"#,
        );
    }
    compile(
        &format!("f : Vec Int[0..255] n → Vec Int _\n{OVERLAP}"),
        r#"
#[test]
fn typed(){assert!(kernel(&[256;32]).is_none()); assert!(kernel(&[3;32]).is_some());}
"#,
    );
}

#[test]
#[ignore = "single CPU native benchmark"]
fn circuit_trial() {
    let out = compile(
        OVERLAP,
        include_str!("../performance/agents/native_trial.rs"),
    );
    print!("{}", String::from_utf8(out.stdout).unwrap());
}

#[test]
fn transfer_without_search() {
    let mut lib = CircuitLibrary::default();
    let cold = Program::parse_with_circuits(OTHER, &mut lib, 0).unwrap();
    assert!(!cold.explain().contains("Shift circuit"));
    Program::parse_with_circuits(OVERLAP, &mut lib, 2048).unwrap();
    let mut restored = CircuitLibrary::load(&lib.save()).unwrap();
    let warm = Program::parse_with_circuits(OTHER, &mut restored, 0).unwrap();
    assert!(warm.explain().contains("reused and rechecked"));
    for xs in [&[3; 100][..], &[i64::MAX; 8], &[], &[i64::MAX / 12; 8]] {
        assert_eq!(warm.run(xs), cold.reference(xs));
    }
    let mut corrupt = CircuitLibrary::load("[[[2,-1],[4,1]]]").unwrap();
    let rejected = Program::parse_with_circuits(OTHER, &mut corrupt, 0).unwrap();
    assert!(!rejected.explain().contains("reused"));
    for bad in ["[[[0,1]]]", "[[[3,2]]]", "[[[64,1]]]", "[[]]"] {
        assert!(CircuitLibrary::load(bad).is_err());
    }
}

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
    // The shared windows run on words, and the exact result comes after them.
    let exact = p.reference(&xs).unwrap();
    assert_eq!(exact, "⟨result: [0]⟩");
    assert_eq!(p.run(&xs).unwrap(), exact);
    let bad = Program::parse(&OVERLAP.replace("windowSum(16)", "windowSum(15)")).unwrap();
    assert!(!bad.explain().contains("Shift circuit"));
    assert_eq!(bad.run(&xs), bad.reference(&xs));
}

#[test]
#[ignore = "requires Lean"]
fn replay_circuit_and_reject_corruption() {
    let mut lib = CircuitLibrary::default();
    let proof = Program::algebra(&[
        Program::parse_with_circuits(OVERLAP, &mut lib, 2048).unwrap(),
        Program::parse_with_circuits(OTHER, &mut lib, 0).unwrap(),
    ])
    .unwrap();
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
