use tessera::{Graph, learn, parse};

fn program(tail: &str) -> Graph {
    parse(&format!(
        "requires input length ≥ 3\nf(x) ← x → sort → take 3{tail}"
    ))
    .unwrap()
}

#[test]
fn savings_require_safe_uses() {
    let mut corpus = ["", " → sum", " → product", " → reverse"]
        .map(program)
        .into_iter()
        .collect::<Vec<_>>();
    for _ in 0..8 {
        corpus.push(parse("f(x) ← x → sort → take 3").unwrap());
        corpus.push(
            parse(
                "requires input length ≥ 3\nf(x) ←\n  y ← x → sort\n  ⟨all:y ∥ first:y → take 3⟩",
            )
            .unwrap(),
        );
    }
    assert!(learn(&corpus).unwrap().helpers.is_empty());
    corpus.push(program(" → positive"));
    let d = learn(&corpus).unwrap();
    assert_eq!(d.helpers.len(), 1);
    let h = &d.helpers[0];
    assert_eq!((h.uses, h.cost, h.saved), (5, 9, 1));
    assert_eq!(d.before - d.after, 1);
    assert!(h.source.contains("requires input length ≥ 3"));
    assert!(h.source.contains("ensures result smallest-of input"));
    let s = d
        .library()
        .unwrap()
        .synthesize(include_str!("../examples/smallest-three.spec"))
        .unwrap();
    assert!(s.source.ends_with("xs → learned1"));
}

#[test]
fn overlapping_savings_are_never_counted_twice() {
    let mut corpus: Vec<_> = (0..10).map(|_| program(" → reverse")).collect();
    corpus.extend(
        (0..10).map(|_| parse("requires input length ≥ 2\nf(x) ← x → sort → take 2").unwrap()),
    );
    let d = learn(&corpus).unwrap();
    assert_eq!(d.helpers.len(), 2);
    assert_eq!(d.before, 70);
    assert_eq!(d.after, 20 + 10 + 9);
    corpus.reverse();
    let other = learn(&corpus).unwrap();
    for (a, b) in d.helpers.iter().zip(&other.helpers) {
        assert_eq!(a.source, b.source);
        assert_eq!(a.uses, 10);
    }
}
