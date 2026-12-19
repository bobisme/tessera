use tessera::composite::Program;
const SMOOTH: &str = include_str!("../examples/smooth.tes");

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
