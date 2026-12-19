use tessera::composite::Program;
use tessera::composite::Workload;
const SMOOTH: &str = include_str!("../examples/smooth.tes");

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
    assert!(live.edit(150, i64::MAX).is_err());
    assert_eq!(live.values(), p.reference(&xs));
    let mut live = p.live(vec![0; 512], hints);
    live.edit(0, i64::MAX).unwrap();
    assert_eq!(live.recurrence(), None);
    assert!(live.edit(1, 1).is_err());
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
    xs[499] = i64::MAX;
    assert_eq!(smooth.run(&xs), smooth.reference(&xs));
    xs[498] = 1;
    assert!(smooth.run(&xs).is_err());
    assert_eq!(smooth.run(&xs), smooth.reference(&xs));
    let p = Program::parse("f(x) ← x → windowSum 2 → lagDiff 400").unwrap();
    assert!(p.run(&[i64::MAX, 1]).is_err());
}
