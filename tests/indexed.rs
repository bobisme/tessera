use tessera::indexed::Program;
const REPORT: &str = include_str!("../examples/moments.tes");
const DIST: &str = include_str!("../examples/distance.tes");

#[test]
fn discover_centered_plans_and_reject_unsafe_cancellation() {
    for expr in [
        "(x[i]-x[j])²²",
        "(x[i]-x[j])*(x[j]-x[i])",
        "(x[i]-x[j])²+(x[i]-x[j])",
        "(x[j]-x[i])²²-(x[i]-x[j])²",
    ] {
        let source = format!("f(x) ← ∑i,j {expr}");
        let p = Program::parse(&source).unwrap();
        let plan = p.plan().unwrap();
        assert!(plan.explain().contains("centered moments"));
        for origin in [i64::MIN, i64::MAX - 20] {
            for n in 1..20 {
                let xs = (0..n).map(|i| origin + i * 7 % 19).collect::<Vec<_>>();
                assert!(plan.fast(&xs).is_none());
                assert_eq!(plan.centered(&xs).unwrap(), p.reference(&xs).unwrap());
            }
        }
    }
    let p = Program::parse("f(x) ← ∑i,j (x[i]+x[j])-(x[j]+x[i])").unwrap();
    let xs = [i64::MAX; 8];
    assert!(p.plan().unwrap().centered(&xs).is_none());
    assert!(p.run(&xs).is_err());
    let p = Program::parse("f(x) ← ∑i,j x[i]*x[j]").unwrap();
    assert!(p.plan().unwrap().centered(&[1, 2]).is_none());
    let source = include_str!("../examples/dispersion.tes");
    let mixed = tessera::composite::Program::parse(source).unwrap();
    let xs = (0..50_000).map(|i| i64::MAX - i % 2).collect::<Vec<_>>();
    assert_eq!(mixed.run(&xs).unwrap(), "⟨result: 2500000000⟩");
}

#[test]
#[ignore = "requires Lean 4.36.0"]
fn reject_changed_centered_identity() {
    let p = Program::parse(include_str!("../examples/dispersion.tes")).unwrap();
    let script = p.plan().unwrap().lean().unwrap();
    let (before, after) = script.split_once("theorem centered0").unwrap();
    let wrong = format!(
        "{before}theorem centered0{}",
        after.replacen("(6) *", "(7) *", 1)
    );
    assert_ne!(wrong, script);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Shift.lean");
    for (s, ok) in [(script, true), (wrong, false)] {
        std::fs::write(&path, s).unwrap();
        let result = std::process::Command::new("lean")
            .arg(&path)
            .output()
            .unwrap();
        assert_eq!(
            result.status.success(),
            ok,
            "{}",
            String::from_utf8_lossy(&result.stdout)
        );
    }
}

#[test]
fn checked_source() {
    let p = Program::parse(REPORT).unwrap();
    assert_eq!(p.reference(&[1, 2, 3]).unwrap(), [14, 12, 36]);
    assert_eq!(p.reference(&[]).unwrap(), [0, 0, 0]);
    assert!(p.inspect().contains("Sub %0 %1"));
    assert!(p.reference(&[i64::MIN]).unwrap_err().contains("energy"));
    for src in [
        "f(x) ← ∑i x[j]",
        "f(x) ← ∑i,i x[i]",
        "f(x) ← ∑i x[i] + y[i]",
        "f(x) ← ∑i x",
        "f(x) ← ∑i x[i] / x[i]",
        "f(x) ← ∑i,j,k x[i]",
        "f(x) ← ∑i (x[i]",
    ] {
        assert!(Program::parse(src).is_err(), "{src}");
    }
    assert_eq!(
        Program::parse(DIST)
            .unwrap()
            .reference(&[i64::MIN])
            .unwrap(),
        [0]
    );
}

#[test]
fn cli() {
    for action in ["run", "inspect"] {
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_tessera"))
            .args([action, "examples/moments.tes", "examples/stats.txt"])
            .output()
            .unwrap();
        assert!(out.status.success(), "{:?}", out.stderr);
        let text = String::from_utf8(out.stdout).unwrap();
        assert!(
            text.contains("⟨energy: 55, distance: 100, product: 225⟩"),
            "{text}"
        );
        assert_eq!(text.contains("input[j]"), action == "inspect");
    }
}

#[test]
fn incremental_replay() {
    let p = Program::parse(REPORT).unwrap();
    let plan = p.plan().unwrap();
    let mut xs: Vec<i64> = (0..71).map(|x| x * 17 % 31 - 15).collect();
    for k in [1, 2, 11, 71, 72] {
        let direct: Vec<_> = xs.windows(k).map(|w| p.reference(w).unwrap()).collect();
        assert_eq!(plan.windows(&xs, k).unwrap(), direct);
    }
    assert!(plan.windows(&xs, 0).is_err());
    let mut live = plan.live(xs.clone());
    for i in 0..128 {
        let j = i * 37 % xs.len();
        xs[j] = i as i64;
        assert_eq!(live.replace(j, xs[j]), p.reference(&xs));
    }
    assert!(live.replace(71, 1).is_err());
    assert!(live.replace(0, i64::MAX).is_err());
    assert_eq!(live.values(), p.reference(&xs));
    let distance = Program::parse(DIST).unwrap();
    let plan = distance.plan().unwrap();
    let mut live = plan.live(vec![0]);
    assert_eq!(live.replace(0, i64::MIN).unwrap(), [0]);
    assert_eq!(live.replace(0, 7).unwrap(), [0]);
    assert_eq!(
        plan.windows(&[1, i64::MAX, 2, 3], 1).unwrap(),
        vec![vec![0]; 4]
    );
    assert!(
        plan.windows(&[1, 1, i64::MIN], 2)
            .unwrap_err()
            .starts_with("window 1:")
    );
}

#[test]
fn generated_expressions_and_guards() {
    let mut sources = Vec::new();
    for x in ["v[i]", "v[j]"] {
        for y in ["v[i]", "v[j]"] {
            for op in ["+", "-", "×"] {
                sources.push(format!("({x}{op}{y})"));
            }
        }
    }
    for a in &sources {
        for b in &sources {
            for op in ["+", "-", "×"] {
                let p = Program::parse(&format!("f(v) ← ∑i,j {a}{op}{b}")).unwrap();
                for n in 0..9 {
                    let xs: Vec<_> = (0..n).map(|i| ((i * 37 + n) % 15) - 7).collect();
                    assert_eq!(
                        p.plan().unwrap().fast(&xs).unwrap(),
                        p.reference(&xs).unwrap()
                    );
                }
            }
        }
    }
    let p = Program::parse(DIST).unwrap();
    for xs in [
        vec![i64::MIN],
        vec![i64::MAX, i64::MIN],
        vec![i64::MAX; 4],
        vec![1 << 31, 0],
    ] {
        assert!(p.plan().unwrap().fast(&xs).is_none());
        assert_eq!(p.run(&xs), p.reference(&xs));
    }
    let p = Program::parse("f(v) ← ∑i v[i]²²²²²²").unwrap();
    assert!(p.plan().is_none());
    assert_eq!(p.run(&[1, 0, -1]).unwrap(), [2]);
}

#[test]
fn emitted_kernel() {
    let p = Program::parse(REPORT).unwrap();
    let plan = p.plan().unwrap();
    assert!(plan.explain().contains("2*S0*S2"));
    let mut code = plan.rust();
    assert_eq!(code.matches("for &x in xs").count(), 1);
    code.push_str("fn main(){\n");
    for n in 0..48 {
        let xs: Vec<i64> = (0..n).map(|i| (i * 13 + n) % 31 - 15).collect();
        code.push_str(&format!(
            "assert_eq!(kernel(&{xs:?}),Some({:?}));\n",
            p.reference(&xs).unwrap()
        ));
    }
    code.push_str("assert!(kernel(&[i64::MIN]).is_none());}");
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(tmp.path().join("kernel.rs"), code).unwrap();
    assert!(
        std::process::Command::new("rustc")
            .current_dir(tmp.path())
            .args(["-O", "kernel.rs"])
            .status()
            .unwrap()
            .success()
    );
    assert!(
        std::process::Command::new(tmp.path().join("kernel"))
            .status()
            .unwrap()
            .success()
    );
}

#[test]
#[ignore = "needs Lean 4.36 on PATH"]
fn lean_rejects_changed_coefficient() {
    let p = Program::parse(REPORT).unwrap();
    let code = p.plan().unwrap().lean().unwrap();
    let wrong = code.replacen("(2) * (total xs", "(3) * (total xs", 1);
    assert_ne!(code, wrong);
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("Test.lean");
    for (text, pass) in [(code, true), (wrong, false)] {
        std::fs::write(&path, text).unwrap();
        let result = std::process::Command::new("lean")
            .arg(&path)
            .output()
            .unwrap();
        assert_eq!(
            result.status.success(),
            pass,
            "{}",
            String::from_utf8_lossy(&result.stdout)
        );
    }
    let mixed=Program::parse("f(v) ← ⟨mixed: ∑i,j (v[i]*v[j]+v[i])*(v[j]-v[i]) ∥ zero: ∑i v[i]-v[i] ∥ unary: ∑i v[i]+v[i]² ∥ repeated: ∑i,j v[i]⟩").unwrap();
    std::fs::write(&path, mixed.plan().unwrap().lean().unwrap()).unwrap();
    assert!(
        std::process::Command::new("lean")
            .arg(path)
            .status()
            .unwrap()
            .success()
    );
}
