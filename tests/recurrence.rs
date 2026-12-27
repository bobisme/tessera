use tessera::composite::Program;
use tessera::composite::Workload;
const SMOOTH: &str = include_str!("../examples/smooth.tes");

#[test]
fn every_scan_depth_and_typed_edits() {
    for depth in 1..=6 {
        let pipeline = " → windowSum 31".repeat(depth);
        let p = Program::parse(&format!("f(x) ← x{pipeline}")).unwrap();
        assert!(
            p.explain()
                .contains(&format!("Sparse candidate at n=1024: order {depth}."))
        );
        let xs = (0..1024).map(|i| i * 47 % 331 - 165).collect::<Vec<_>>();
        assert_eq!(p.run(&xs), p.reference(&xs));
    }
    let p = Program::parse(&format!("smooth : Vec Int[0..255] n → Vec Int _\n{SMOOTH}")).unwrap();
    let mut live = p.live(
        vec![3; 512],
        Workload {
            reads: 10,
            edits: 300,
            bytes: 8192,
        },
    );
    assert_eq!(live.recurrence(), Some((3, 4)));
    assert!(live.edit(256, -1).is_err());
    assert!(live.edit(0, 256).is_err());
    assert_eq!(live.values(), p.reference(&[3; 512]));
}

#[test]
fn rolling_segments_preserve_non_linear_boundaries_and_errors() {
    let xs = (0..1024).map(|i| i * 73 % 251 - 125).collect::<Vec<_>>();
    for body in [
        "windowSum 7 → abs → windowSum 19 → lagDiff 4",
        "sign → windowSum 17 → abs → sign → windowSum 9",
        "windowSum 1 → abs → windowSum 4 → abs",
        "windowSum 15 → lagDiff 1 → abs → windowSum 5",
    ] {
        let p = Program::parse(&format!("f(x) ← x → {body}")).unwrap();
        assert!(p.explain().contains("Regions at n="));
        for input in [&xs[..], &[], &[i64::MIN], &[i64::MAX; 30], &xs[..12]] {
            assert_eq!(p.run(input), p.reference(input), "{body}");
        }
    }
    let sparse = Program::parse(
        "f(x) ← x → windowSum(15) → lagDiff(1) → windowSum(15) → lagDiff(1) → windowSum(15) → lagDiff(1)",
    )
    .unwrap();
    assert!(sparse.explain().contains("Selected at n=1024: d0:4"));
    assert_eq!(sparse.run(&xs), sparse.reference(&xs));
    let rolling = Program::parse("f(x) ← x → windowSum(7) → windowSum(4)").unwrap();
    assert!(rolling.explain().contains("Selected at n=1024: rolling"));
    assert_eq!(rolling.run(&xs), rolling.reference(&xs));
}

#[test]
fn workload_changes_the_selected_representation() {
    let p = Program::parse(SMOOTH).unwrap();
    let hints = Workload {
        reads: 10000,
        edits: 1,
        bytes: 8192,
    };
    assert_eq!(p.live(vec![1; 512], hints).recurrence(), Some((0, 91)));
    let read_once = Workload {
        reads: 1,
        edits: 0,
        ..hints
    };
    assert_eq!(p.live(vec![1; 512], read_once).recurrence(), None);
    let mixed = Program::parse("f(x) ← x → lagDiff(2) → windowSum(19) → windowSum(17)").unwrap();
    let mut xs = vec![0; 256];
    let mut live = mixed.live(
        xs.clone(),
        Workload {
            reads: 5,
            edits: 500,
            ..hints
        },
    );
    assert!(live.recurrence().is_some());
    for (i, x) in xs.iter_mut().enumerate() {
        *x = i as i64 - 128;
        live.edit(i, *x).unwrap();
    }
    assert_eq!(live.values(), mixed.reference(&xs));
}

#[test]
#[ignore = "needs Lean 4.36 on PATH"]
fn kernel_checks_every_order_and_rejects_a_changed_tap() {
    let programs = [
        SMOOTH,
        "f(x) ← x → lagDiff(3) → windowSum(9) → lagDiff(1)",
        "f(x) ← x → windowSum(7) → abs → windowSum(19) → lagDiff(4) → sign",
    ]
    .map(|s| Program::parse(s).unwrap());
    let proof = Program::algebra(&programs).unwrap();
    let wrong = proof.replacen(
        "def weights3 : Kernel := [1,",
        "def weights3 : Kernel := [2,",
        1,
    );
    assert_ne!(proof, wrong);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Replay.lean");
    for (text, valid) in [(proof, true), (wrong, false)] {
        std::fs::write(&path, text).unwrap();
        let output = std::process::Command::new("lean")
            .arg("-DwarningAsError=true")
            .arg(&path)
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&output.stdout);
        assert_eq!(output.status.success(), valid, "{log}");
        if valid {
            assert_eq!(log.matches("depends on axioms").count(), 28);
        }
    }
}

#[test]
fn sparse_edits_and_guard_recovery() {
    let p = Program::parse(SMOOTH).unwrap();
    let mut xs = vec![1; 512];
    let hints = Workload {
        reads: 10,
        edits: 1000,
        bytes: 8192,
    };
    let mut live = p.live(xs.clone(), hints);
    assert_eq!(live.recurrence(), Some((3, 4)));
    assert_eq!(
        p.live(xs.clone(), Workload { bytes: 0, ..hints })
            .recurrence(),
        None
    );
    for j in 0..1000 {
        let i = j * 127 % 512;
        xs[i] = (j % 91) as i64 - 45;
        live.edit(i, xs[i]).unwrap();
        if j % 100 == 0 {
            assert_eq!(live.values(), p.reference(&xs));
        }
    }
    assert!(live.edit(512, 0).is_err());
    let old = std::mem::replace(&mut xs[150], i64::MAX);
    live.edit(150, i64::MAX).unwrap();
    assert_eq!(live.recurrence(), None);
    assert_eq!(live.values(), p.reference(&xs));
    xs[150] = old;
    live.edit(150, old).unwrap();
    assert_eq!(live.recurrence(), Some((3, 4)));
    assert_eq!(live.values(), p.reference(&xs));
    let mut live = p.live(vec![0; 512], hints);
    live.edit(0, i64::MAX).unwrap();
    assert_eq!(live.recurrence(), None);
    live.edit(1, 1).unwrap();
    let mut far = vec![0; 512];
    (far[0], far[1]) = (i64::MAX, 1);
    assert_eq!(live.values(), p.reference(&far));
    live.edit(1, 0).unwrap();
    live.edit(0, 0).unwrap();
    assert_eq!(live.recurrence(), Some((3, 4)));
    assert_eq!(live.values(), p.reference(&[0; 512]));
}

#[test]
fn higher_differences_match_ordered_windows() {
    let smooth = Program::parse(SMOOTH).unwrap();
    assert!(smooth.explain().contains("order 3: 4 taps"));
    for a in [1, 2, 7, 31] {
        for b in [1, 3, 19, 31] {
            for last in ["lagDiff 1", "lagDiff 9", "windowSum 31"] {
                let p = Program::parse(&format!(
                    "f(x) ← x → windowSum {a} → windowSum {b} → {last}"
                ))
                .unwrap();
                for n in [0, 1, 30, 90, 91, 92, 224, 503] {
                    let xs = (0..n).map(|i| i * 17 % 53 - 26).collect::<Vec<_>>();
                    assert_eq!(p.run(&xs), p.reference(&xs));
                }
            }
        }
    }
    let mut xs = vec![0; 500];
    for magnitude in [i64::MAX / 31i64.pow(3), i64::MAX / 31i64.pow(3) / 8] {
        xs.fill(magnitude);
        assert_eq!(smooth.run(&xs), smooth.reference(&xs));
    }
    xs.fill(0);
    xs[499] = i64::MAX;
    assert_eq!(smooth.run(&xs), smooth.reference(&xs));
    xs[498] = 1;
    assert!(smooth.run(&xs).is_ok());
    assert_eq!(smooth.run(&xs), smooth.reference(&xs));
    let p = Program::parse("f(x) ← x → windowSum(2) → lagDiff(400)").unwrap();
    assert_eq!(p.run(&[i64::MAX, 1]), p.reference(&[i64::MAX, 1]));
}
