use tessera::parse;

const EX: &str = include_str!("../examples/contract.tes");

#[test]
fn runtime_and_inspection() {
    let g = parse(EX).unwrap();
    let bad = parse(&EX.replace("sort", "reverse")).unwrap();
    for inspect in [false, true] {
        assert!(
            g.run(vec![4, 1, 2, 2], inspect)
                .unwrap()
                .contains("[1, 2, 2]")
        );
        assert!(
            g.run(vec![0, 1, 2], inspect)
                .unwrap_err()
                .contains("line 2: requires")
        );
        assert!(
            bad.run(vec![1, 2, 3], inspect)
                .unwrap_err()
                .contains("line 4: ensures")
        );
    }
    assert!(g.find_failure().is_ok());
}

#[test]
fn typed_and_reviewed() {
    for clause in [
        "ensures missing positive",
        "ensures result distinct",
        "requires x positive",
        "requires input length = -1",
        "ensures result bogus",
    ] {
        assert!(parse(&format!("{clause}\nf ← sum")).is_err(), "{clause}");
    }
    let g = parse(EX).unwrap();
    for source in [
        EX.replace("ensures result positive", ""),
        format!("requires input distinct\n{EX}"),
    ] {
        assert!(
            parse(&source)
                .unwrap()
                .compare(&g, None)
                .unwrap_err()
                .contains("review required")
        );
    }
}
