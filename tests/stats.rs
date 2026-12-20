use tessera::parse;

#[test]
fn stats_share_mean() {
    let graph = parse(include_str!("../examples/stats.tes")).unwrap();
    let trace = graph.run(vec![1, 2, 3, 4, 5], true).unwrap();
    assert_eq!(trace.matches("Sum %0 ").count(), 1);
    assert!(trace.ends_with("⟨mean: 3, variance: 2⟩"));
    assert_eq!(
        graph.run(vec![2, 3], false).unwrap(),
        "⟨mean: 2.5, variance: 0.25⟩"
    );
}

#[test]
fn scoped_calls() {
    let graph = parse("square(x) ← x²\nmain(x) ← square(square(x))").unwrap();
    assert_eq!(graph.run(vec![2], false).unwrap(), "⟨result: [16]⟩");
    for (program, message) in [
        ("f(x) ← f(x)", "recursive"),
        ("f(x) ← g(x)\ng(x) ← f(x)", "recursive"),
        ("f(x) ← y\nmain(y) ← f(y)", "unknown binding y"),
        ("f(x) ← x\nmain(y) ← f(y,y)", "extra argument 2"),
        ("f(x) ← x\nmain(y) ← f()", "missing arguments"),
    ] {
        assert!(parse(program).err().unwrap().contains(message), "{program}");
    }
}
