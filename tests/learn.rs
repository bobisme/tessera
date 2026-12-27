use std::process::Command;
include!("support/contract.rs");

use tessera::{Graph, learn, parse};

#[test]
fn cli_learns_only_from_the_requested_corpus() {
    let cli = || Command::new(env!("CARGO_BIN_EXE_tessera"));
    let raw = cli()
        .args(["learn", "corpus/learning", "--source", "learned1"])
        .output()
        .unwrap();
    assert!(raw.status.success());
    let source = String::from_utf8(raw.stdout).unwrap();
    assert_eq!(
        parse(&source).unwrap().analyze().safety,
        tessera::Safety::Safe
    );
    let empty = cli()
        .args(["learn", "examples", "--source", "learned1"])
        .output()
        .unwrap();
    assert!(!empty.status.success() && empty.stdout.is_empty());
    let target = "examples/specs/smallest-three-desc.tes";
    let generated = cli()
        .args([
            "synth",
            target,
            "--learn",
            "corpus/learning",
            "--source",
            "--no-lean",
        ])
        .output()
        .unwrap();
    let text = String::from_utf8(generated.stdout).unwrap();
    assert!(generated.status.success() && text.ends_with("xs → learned1 → reverse\n"));
    assert_eq!(
        parse(&text).unwrap().run(vec![3, 1, -1, 2], false).unwrap(),
        "⟨result: [2, 1, -1]⟩"
    );
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("broken.tes");
    std::fs::write(&path, "broken").unwrap();
    let out = cli()
        .args(["synth", target, "--source", "--learn"])
        .arg(dir.path())
        .output()
        .unwrap();
    assert!(!out.status.success() && out.stdout.is_empty());
    assert!(String::from_utf8_lossy(&out.stderr).contains("broken.tes"));
    assert_eq!(std::fs::read_to_string(path).unwrap(), "broken");
}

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
        corpus.push(parse("f(x) ← x → sort → take(3)").unwrap());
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
        .synthesize(contract!("../examples/specs/smallest-three.tes"))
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
