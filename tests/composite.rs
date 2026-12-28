#[path = "support/builds.rs"]
mod builds;

use tessera::composite::Program;
use tessera::composite::Workload;
const ANALYZE: &str = include_str!("../examples/analyze.tes");

#[test]
fn cached_fallback_and_visible_producers() {
    let p =
        Program::parse("f(x) ←\n  y ← x → positive\n  ⟨x: x ∥ y: y ∥ z: ∑i,j y[i]*y[j]⟩").unwrap();
    let xs = [0, -7, 3, 1, 2, 5, 3];
    let ranges = vec![0..7, 0..6, 1..7, 1..1];
    assert_eq!(
        p.ranges(&xs, &ranges, 4096).unwrap(),
        ranges
            .iter()
            .map(|r| p.reference(&xs[r.clone()]).unwrap())
            .collect::<Vec<_>>()
    );
    let ranked = Program::parse(
        "f(x) ←\n  y ← x → sort\n  ⟨whole: y ∥ few: y → reverse → take(2) ∥ total: ∑i x[i]⟩",
    )
    .unwrap();
    assert_eq!(ranked.run(&xs), ranked.reference(&xs));
    let d = Program::parse("f(x) ← ∑i,j (x[i]-x[j])²").unwrap();
    let huge = [i64::MAX; 5];
    assert_eq!(
        d.ranges(&huge, &[0..5, 1..5, 0..4], 4096).unwrap(),
        vec!["⟨result: 0⟩"; 3]
    );
    let overflow = Program::parse("f(x) ← ⟨total: sum(x) ∥ d: ∑i x[i] - x[i]⟩").unwrap();
    let bad = [i64::MAX, 1, -1];
    let cached = overflow.live(
        bad.to_vec(),
        Workload {
            reads: 100,
            edits: 2,
            bytes: 4096,
        },
    );
    assert_eq!(cached.values(), overflow.reference(&bad));
    assert_eq!(
        cached.values().unwrap(),
        "⟨total: 9223372036854775807, d: 0⟩"
    );
}

#[test]
fn build_and_run() {
    use std::process::Command;
    let dir = tempfile::tempdir().unwrap();
    for backend in builds::backends() {
        let binary = dir.path().join(backend);
        let result = Command::new(env!("CARGO_BIN_EXE_tessera"))
            .args(["build", "--backend", backend, "examples/analyze.tes", "-o"])
            .arg(&binary)
            .output()
            .unwrap();
        assert!(result.status.success(), "{:?}", result.stderr);
        let out = Command::new(&binary)
            .stdin(std::fs::File::open("examples/stats.txt").unwrap())
            .output()
            .unwrap();
        assert!(out.status.success());
        assert_eq!(
            String::from_utf8(out.stdout).unwrap().trim(),
            Program::parse(ANALYZE)
                .unwrap()
                .reference(&[1, 2, 3, 4, 5])
                .unwrap()
        );
        assert!(!Command::new(&binary).output().unwrap().status.success());
    }
}

#[test]
fn native() {
    use std::{fmt::Write, fs, process::Command};
    let dir = tempfile::tempdir().unwrap();
    let mut sources = Vec::new();
    for (i, src) in [
        ANALYZE,
        include_str!("../examples/separable.tes"),
        "f(x) ← ⟨v: x / x ∥ s: ∑i,j x[i]*x[j]⟩",
        "f(x) ← ⟨v: x → sort ∥ top: x → sort → take(17) ∥ d: ∑i,j (x[i]-x[j])²⟩",
        "f(x) ← ⟨n: length(x/x) ∥ e: ∑i x[i]²⟩",
        "f(x) ← ⟨a: ∑i,j (x[i]-x[j])² ∥ n: length(x)⟩",
        "f(x) ←\n  y ← x → positive\n  ⟨peak: y → sort → reverse → take(1) ∥ e: ∑i y[i]² ∥ pair: ∑i,j y[i]*y[j]⟩",
        "f(x) ←\n  y ← x → positive\n  ⟨hi: y → sort → reverse → take(2) ∥ sum: sum(y) ∥ n: length(y)⟩",
        "f(x) ←\n  y ← x → positive\n  ⟨hi: y → sort → reverse → take(3) ∥ values: y⟩",
        "f(x) ← x → windowSum(7) → lagDiff(1) → positive → length",
        "f(x) ← x → windowSum(3) → lagDiff(2) → abs → sum",
        "f(x) ← x → lagDiff(2) → windowSum(3) → sum",
        "f(x) ← x → lagDiff(3) → lagDiff(5) → abs → sum",
        "f(x) ← x → scanSum → sign → sum",
        "f(x) ← x → rowSum(4) → sort → reverse → take(2) → sum",
        "f(x) ← x → frequencies → keysByCount(desc) → length",
        "f(x) ← x → frequencies → keysByCount(asc) → take(3)",
        "f(x) ← ⟨a: sum(x × (x → reverse)) ∥ b: sum((x - (x → reverse))²)⟩",
        "f(x) ←\n  y ← x → lagDiff(2) → abs\n  ⟨n: length(y) ∥ s: sum(y) ∥ p: ∑i y[i]² ∥ q: ∑i,j y[i]*y[j]⟩",
        "f(x) ← x → windowSum(4) → lagDiff(1) → take(0)",
        "f(x) ← x → sign → abs → sum",
        "f(x) ← x → lagDiff(3) → abs → windowSum(7) → sum",
        "f(x) ← x → scanSum → abs → sort → reverse → take(5)",
        "f(x) ← x → windowSum(16) → positive → sort → take(5) → sum",
        "f(x) ← x → lagDiff(1) → frequencies → keysByCount(desc) → take(4)",
        "f(x) ← x → abs → frequencies → keysByCount(asc) → take(3) → product",
        "f(x) ← x → sign → sum",
        "f(x) ← ∑i,j (sign(x[i])-sign(x[j]))²",
        "f(x) ← x → lagDiff(9) → lagDiff(5) → abs → sum",
        "f(x) ← x → sort → lagDiff(1) → positive → take(3)",
        "f(x) ← x → windowSum(202) → sort → reverse → take(1)",
        include_str!("../examples/trends.tes"),
        "f(x) ← x → sign → frequencies → keysByCount(desc) → length",
        "f(x) ← x → positive",
        "f(x) ← sum((x - (x → reverse))²)",
    ]
    .iter()
    .enumerate()
    {
        let p = Program::parse(src).unwrap();
        let mut code = p.rust().unwrap();
        let mut inputs = vec![
            vec![],
            vec![0],
            vec![1, 2, 3],
            vec![i64::MAX; 5],
            vec![i64::MIN],
            vec![i64::MIN, 1],
            vec![i64::MAX, 1, -1],
            vec![i64::MAX,1,-1,0,0,0,0,0],
            vec![i64::MIN,0,0,i64::MAX,1,2,3,4],
            vec![7,-7,7,3,3,0,1,-7,1,2,3,4],
        ];
        for n in [5, 10, 18, 34, 70, 127] {
            inputs.push((0..n).map(|x| x * 19 % 37 - 17).collect());
        }
        if i>=9{
            for n in 128..144{
                inputs.push((0..n).map(|x|x*x*17%73-35).collect());
            }
            for (at,v) in [(0,i64::MAX),(127,i64::MIN),(134,129),(134,i64::MAX)]{
                let mut x=vec![1;135];x[at]=v;inputs.push(x);
            }
            inputs.push((0..521).map(|i|i%17-9).collect());
        }
        writeln!(code, "#[test] fn compare_{i}(){{").unwrap();
        if matches!(i,0|6|7) {
            assert!(p.explain().contains("fused positive"));
            code.push_str(r#"
            let mut seed=17u64;
            for n in 0..180 {
                let mut xs:Vec<i64>=(0..n).map(|_|{
                    seed=seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                    (seed>>48) as i64-30917
                }).collect();
                for shift in [0,1,2] {
                    if shift==1 {xs.fill(5);}
                    if shift==2 && n>=3 {xs.fill(i64::MIN);xs[..3].fill(7);}
                    let oracle=checked(&xs);
                    assert_eq!(kernel(&xs),oracle);
                    if oracle.is_some() {
                        assert_eq!(candidate::<0>(&xs),oracle);
                        assert_eq!(candidate::<1>(&xs),oracle);
                        assert_eq!(candidate::<2>(&xs),oracle);
                        assert_eq!(candidate::<3>(&xs),oracle);
                    }
                }
            }
            for value in [i32::MAX as i64,i32::MAX as i64+1,1<<53,i64::MAX] {
                let mut xs=[value;83];
                assert_eq!(kernel(&xs),checked(&xs));
                xs[82]=1;
                assert_eq!(kernel(&xs),checked(&xs));
            }
            "#);
        }else if i==8{assert!(!p.explain().contains("fused positive"));}
        for xs in inputs {
            let expected = p.reference(&xs).ok();
            // The kernel stops where a number needs more than 64 bits, and the
            // reference goes on.
            let large = xs.iter().any(|x| x.unsigned_abs() > 1 << 31);
            writeln!(code, "let got=kernel(&{xs:?});assert!(got.as_deref()=={expected:?}||{large}&&got.is_none(),\"{{got:?}}\");").unwrap();
        }
        writeln!(code, "}}").unwrap();
        fs::write(dir.path().join(format!("m{i}.rs")), code).unwrap();
        sources.push(format!("mod m{i};"));
    }
    fs::write(dir.path().join("all.rs"), sources.join("\n")).unwrap();
    assert!(
        Command::new("rustc")
            .current_dir(dir.path())
            .args(["--edition", "2024", "--test", "-O", "-Adead_code", "all.rs"])
            .status()
            .unwrap()
            .success()
    );
    assert!(
        Command::new(dir.path().join("all"))
            .status()
            .unwrap()
            .success()
    );
}

#[test]
fn offline_training_checks_variants() {
    let rank = Program::parse("f(x) ← x → scanSum → sort → take(4)").unwrap();
    let paired = Program::parse("f(x) ← sum((x - (x → reverse))²)").unwrap();
    let keys =
        Program::parse("f(x) ← x → sign → frequencies → keysByCount(desc) → length").unwrap();
    assert!(keys.explain().contains("cardinality ≤ min(n,3)"));
    let xs: Vec<_> = (0..143).map(|i| i * 37 % 71 - 34).collect();
    let batch = [&rank, &paired, &keys].map(|p| (p, xs.as_slice()));
    let selected = Program::train(&batch).unwrap();
    assert_eq!(selected.len(), batch.len());
    for ((program, _), plan) in batch.iter().zip(selected) {
        assert!(
            program
                .candidates()
                .unwrap()
                .iter()
                .any(|(p, _)| *p == plan)
        );
    }
}

#[test]
fn feature_updates_and_windows() {
    let p=Program::parse("f(x) ←\n  y ← x → abs → sign → positive\n  ⟨n: length(y) ∥ q: ∑i,j y[i]*y[j] ∥ r: y → sort → reverse → take(2)⟩").unwrap();
    let mut x = (0..64).map(|i| i % 9 - 5).collect::<Vec<_>>();
    let mut live = p.live(
        x.clone(),
        Workload {
            reads: 1000,
            edits: 64,
            bytes: 10000,
        },
    );
    assert_eq!(live.indexes(), 1);
    for i in 0..64 {
        x[i] = i as i64 % 3 - 1;
        assert_eq!(live.replace(i, x[i]), p.reference(&x));
    }
    let old = std::mem::replace(&mut x[1], i64::MIN);
    assert_eq!(live.replace(1, i64::MIN), p.reference(&x));
    x[1] = old;
    assert_eq!(live.replace(1, old), p.reference(&x));
    let q = Program::parse("f(x) ←\n  y ← x → sign → abs\n  ∑i y[i]").unwrap();
    x[17] = i64::MIN;
    let ranges = [0..64, 0..32, 11..50, 2..38];
    assert_eq!(
        q.ranges(&x, &ranges, 10000),
        ranges.iter().map(|r| q.reference(&x[r.clone()])).collect()
    );
    let r = Program::parse("f(x) ← x → windowSum(9) → lagDiff(1) → positive → length").unwrap();
    assert!(r.explain().contains("=> [Stage(Lag(9)), Map(Positive)]"));
    for op in ["rowSum", "lagDiff", "windowSum"] {
        assert!(Program::parse(&format!("f(x) ← x → {op} 0")).is_err());
    }
}

#[test]
#[ignore = "needs Lean 4.36 on PATH"]
fn frozen_identities() {
    let programs = include_str!("../performance/frozen/cases.txt")
        .lines()
        .map(|row| {
            let body = row.split('\t').nth(1).unwrap().replace("; ", "\n  ");
            Program::parse(&format!("report(x) ←\n  {body}")).unwrap()
        })
        .collect::<Vec<_>>();
    assert_eq!(programs.len(), 50);
    let lean = Program::algebra(&programs).unwrap();
    assert_eq!(lean.matches("theorem field").count(), 14);
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("Algebra.lean");
    for (text, valid) in [
        (&lean, true),
        (
            &lean.replace("box x i w - x i + x (i+w)", "box x i w + x i + x (i+w)"),
            false,
        ),
    ] {
        std::fs::write(&file, text).unwrap();
        let out = std::process::Command::new("lean")
            .arg(&file)
            .output()
            .unwrap();
        assert_eq!(
            out.status.success(),
            valid,
            "{}",
            String::from_utf8_lossy(&out.stdout)
        );
    }
}

#[test]
fn cli() {
    for cmd in ["run", "inspect", "plan"] {
        let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_tessera"));
        command.args([cmd, "examples/analyze.tes"]);
        if cmd != "plan" {
            command.arg("examples/stats.txt");
        }
        let out = command.output().unwrap();
        assert!(out.status.success());
        let stdout = String::from_utf8(out.stdout).unwrap();
        assert!(stdout.contains(if cmd == "plan" {
            "share S0..S2"
        } else {
            "variance: 2, distance: 100"
        }));
    }
}

#[test]
fn transforms() {
    let p = Program::parse(include_str!("../examples/separable.tes")).unwrap();
    assert_eq!(p.explain().matches("→ abs").count(), 1);
    for n in 0..55 {
        let xs = (0..n).map(|i| (i * 19) % 41 - 20).collect::<Vec<i64>>();
        let (mut a, mut b, mut c) = (0, 0, 0);
        for &x in &xs {
            for &y in &xs {
                a += x.abs() * y.abs();
                b += (x.abs() - y.abs()).pow(2);
                c += x.signum() * y.signum();
            }
        }
        assert_eq!(
            p.run(&xs).unwrap(),
            format!("⟨magnitude: {a}, spread: {b}, direction: {c}⟩")
        );
    }
    assert_eq!(p.run(&[i64::MIN]), p.reference(&[i64::MIN]));
    let square = format!("magnitude: {}", 1_u128 << 126);
    assert!(p.run(&[i64::MIN]).unwrap().contains(&square));
    assert!(Program::parse("f(x) ← ∑i,j abs(x[i]) * x[j]").is_err());
}

/// An index over words may not answer once a number needs more than 64 bits.
#[test]
fn edits_and_ranges_beyond_64_bits_match_the_reference() {
    let far = [
        i64::MIN,
        i64::MAX,
        i64::MIN + 1,
        1 << 62,
        -1,
        0,
        1,
        3037000500,
        -7,
        7,
    ];
    let mut seed = 7_u64;
    let mut pick = |n: usize| {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (seed >> 33) as usize % n
    };
    let mut large = 0;
    for source in [
        "f(x) ←\n  y ← x → abs → sign → positive\n  ⟨n: length(y) ∥ q: ∑i,j y[i]*y[j] ∥ r: y → sort → reverse → take(2)⟩",
        "f(x) ← ⟨s: sum(x) ∥ e: ∑i x[i]² ∥ d: ∑i,j (x[i] - x[j])²⟩",
        "f(x) ←\n  y ← x → abs\n  ⟨a: y → sort → take(3) ∥ b: y → sort → reverse → take(3) ∥ c: sum(y)⟩",
        "f(x) ← x → positive → sort → reverse → take(2)",
        "f(x) ← x → lagDiff(1) → windowSum(2) → sum",
        "f(x) ← x → scanSum → abs → sort → reverse → take(2)",
        "f(x) ← x → windowSum(4) → lagDiff(1)",
    ] {
        let p = Program::parse(source).unwrap();
        let mut xs: Vec<_> = (0..40).map(|i| i % 9 - 3).collect();
        let hints = Workload {
            reads: 1000,
            edits: 200,
            bytes: 100_000,
        };
        let mut live = p.live(xs.clone(), hints);
        for _ in 0..200 {
            let (at, old) = (pick(40), xs.clone());
            xs[at] = far[pick(far.len())];
            let expected = p.reference(&xs);
            assert_eq!(live.replace(at, xs[at]), expected, "{source} {xs:?}");
            assert_eq!(p.run(&xs), expected, "{source} {xs:?}");
            match expected {
                Ok(text) => {
                    large += usize::from(
                        text.split(|c: char| !c.is_ascii_digit())
                            .any(|n| n.len() > 19),
                    )
                }
                Err(_) => xs = old,
            }
            let start = pick(20);
            let ranges = [0..40, start..start + 20, 0..start, start..40];
            let each = ranges.iter().map(|r| p.reference(&xs[r.clone()]));
            let each: Result<Vec<_>, _> = each.collect();
            assert_eq!(
                p.ranges(&xs, &ranges, 100_000).ok(),
                each.ok(),
                "{source} {xs:?}"
            );
        }
    }
    assert!(large > 300, "{large}");
}

#[test]
fn ranges_and_edits() {
    let mut xs = (0..81).map(|i| i * 9 % 19 - 8).collect::<Vec<i64>>();
    let ranges = (0..30).map(|i| i..81 - i).collect::<Vec<_>>();
    for src in [
        ANALYZE,
        "f(x) ← ∑i,j (x[i]-x[j])²",
        "f(x) ←\n  y ← x → positive\n  ⟨e: ∑i y[i]² ∥ d: ∑i,j y[i]*y[j]⟩",
    ] {
        let p = Program::parse(src).unwrap();
        let direct = ranges
            .iter()
            .map(|r| p.reference(&xs[r.clone()]))
            .collect::<Result<Vec<_>, _>>();
        for bytes in [0, 100000] {
            assert_eq!(p.ranges(&xs, &ranges, bytes), direct);
        }
        assert!(p.ranges(&xs, &[0..82, 0..1], 10000).is_err());
    }
    let p = Program::parse(ANALYZE).unwrap();
    let hints = Workload {
        reads: 500,
        edits: 120,
        bytes: 100000,
    };
    let mut live = p.live(xs.clone(), hints);
    assert_eq!(live.indexes(), 1);
    assert_eq!(
        p.live(xs.clone(), Workload { bytes: 0, ..hints }).indexes(),
        0
    );
    assert_eq!(
        p.live(xs.clone(), Workload { reads: 1, ..hints }).indexes(),
        0
    );
    for i in 0..120 {
        let j = i * 43 % xs.len();
        xs[j] = i as i64 % 28 - 10;
        assert_eq!(live.replace(j, xs[j]), p.reference(&xs));
    }
    let old = std::mem::replace(&mut xs[0], i64::MAX);
    assert_eq!(live.replace(0, i64::MAX), p.reference(&xs));
    xs[0] = old;
    assert_eq!(live.replace(0, old), p.reference(&xs));
    assert!(live.replace(99, 0).is_err());
    let mut short = p.live(vec![1, 2, 3], hints);
    assert!(short.replace(0, -1).is_err());
    assert_eq!(short.values(), p.reference(&[1, 2, 3]));
}

#[test]
fn mixed_reference() {
    let p = Program::parse(ANALYZE).unwrap();
    let xs = [-10, 0, 1, 2, 3, 4, 5];
    assert_eq!(
        p.run(&xs).unwrap(),
        "⟨count: 5, mean: 3, variance: 2, distance: 100, largest: [5, 4, 3]⟩"
    );
    assert_eq!(p.reference(&xs), p.run(&xs));
    assert!(p.inspect(&xs).unwrap().contains("input[j]"));
    assert!(p.explain().contains("share S0..S2"));
    for input in [
        vec![],
        vec![1],
        vec![2, 2],
        vec![i64::MAX, 1],
        vec![i64::MAX; 3],
        vec![0, -1],
    ] {
        assert_eq!(p.run(&input), p.reference(&input));
    }
    for bad in [
        "f(x) ← ∑i y[i]",
        "f(x) ← ∑i x[j]",
        "f(x) ←\n  a ← sum(x)\n  ∑i a[i]",
        "requires input length ≥ 1\nf(x) ← ∑i x[i]",
    ] {
        assert!(Program::parse(bad).is_err(), "{bad}");
    }
    assert!(tessera::parse(ANALYZE).is_err());
}

#[test]
fn generated_mixed() {
    for k in [0, 1, 5, 17, 33, 128] {
        for order in ["", " → reverse"] {
            let p=Program::parse(&format!("f(x) ← ⟨total: sum(x) ∥ a: ∑i,j x[i] * x[j] ∥ b: ∑i x[i]² ∥ ranked: x → sort{order} → take {k}⟩")).unwrap();
            for n in [0, 1, 2, 5, 17, 33, 66, 128] {
                let xs = (0..n).map(|i| i * 73 % 39 - 19).collect::<Vec<_>>();
                assert_eq!(p.run(&xs), p.reference(&xs), "{n} {k} {order}");
            }
        }
    }
}
