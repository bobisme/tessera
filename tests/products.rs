use std::{fs, path::Path, process::Command};
use tessera::language::Language;
use tessera::{Value, composite::Program, parse, types::describe};

#[test]
fn pair_checks_keep_empty_members_and_record_identity() {
    for (lhs, rhs) in [
        ("sum xs", "⟨result: sum xs⟩"),
        ("(xs,)", "(xs, ())"),
        ("()", "⟨⟩"),
    ] {
        let a = parse(&format!("f(xs) ← {lhs}")).unwrap();
        let b = parse(&format!("f(xs) ← {rhs}")).unwrap();
        assert!(a.pair_request(&b).unwrap_err().contains("layouts differ"));
        assert!(a.pair_request(&a).is_ok());
    }
}

#[test]
fn repeated_product_bindings_have_bounded_layout_expansion() {
    let mut source = String::from("f(xs) ←\n  p0 ← (xs,)\n");
    for i in 0..30 {
        source.push_str(&format!("  p{} ← (p{i}, p{i})\n", i + 1));
    }
    source.push_str("  p30\n");
    assert!(
        parse(&source)
            .err()
            .unwrap()
            .contains("expanded product layout")
    );
}

#[test]
fn products_flow_through_helpers_patterns_and_projections() {
    let body = "make(xs) ← ⟨items: (xs, (sum(xs), length(xs))) ∥ unit: ()⟩
select(p) ← p.items
f(xs) ←
  pair ← make(xs) → select
  (items, (total, _)) ← pair
  ⟨result: (items, pair.1.1) ∥ report: ⟨total: total ∥ unit: make(xs).unit⟩⟩";
    let graph = parse(body).unwrap();
    let output = graph.run_with(vec![4, 7], false, Clone::clone).unwrap();
    assert_eq!(
        output.fields,
        vec![
            (
                "result".into(),
                Value::Tuple(vec![Value::Vector(vec![4, 7]), Value::Int(2)].into())
            ),
            (
                "report".into(),
                Value::Record(vec![
                    ("total".into(), Value::Int(11)),
                    ("unit".into(), Value::Tuple([].into()))
                ])
            ),
        ]
    );
    assert!(
        describe(body).unwrap().starts_with(
            "Vec Int n → ⟨result: (Vec Int n, Int) ∥ report: ⟨total: Int ∥ unit: ()⟩⟩"
        )
    );
    let mixed = Program::parse(body).unwrap();
    assert_eq!(
        mixed.run(&[4, 7]).unwrap(),
        graph.run(vec![4, 7], false).unwrap()
    );
    assert!(
        mixed
            .inspect(&[4, 7])
            .unwrap()
            .contains("report: ⟨total: 11 ∥ unit: ()⟩")
    );
    assert!(
        tessera::syntax_tree::parse(body, Language::Today)
            .problems
            .is_empty()
    );
}

#[test]
fn product_order_kind_arity_and_labels_are_checked() {
    for (source, reason) in [
        ("f(xs) ← ⟨x: xs ∥ x: xs⟩", "duplicate field x"),
        ("f(xs) ← (xs,).1", "no field 1"),
        ("f(xs) ← ⟨x: xs⟩.0", "no field 0"),
        (
            "f(xs) ←\n  ⟨b: y ∥ a: x⟩ ← ⟨a: xs ∥ b: xs⟩\n  x",
            "field order",
        ),
        ("f(xs) ←\n  (v, v) ← (xs, xs)\n  v", "duplicate binding v"),
        ("f(xs) ←\n  (v, _) ← (xs,)\n  v", "arity"),
        (
            "f : Vec Int n → ⟨a: Int ∥ b: Int⟩\nf(xs) ← ⟨b: sum xs ∥ a: length xs⟩",
            "expected ⟨a: Int ∥ b: Int⟩",
        ),
        (
            "f : Vec Int n → (Vec Int n, F64)\nf(xs) ← (xs, sum xs)",
            "inferred (Vec Int n, Int)",
        ),
        (
            "f : Vec Int n → ⟨x: Int ∥ x: Int⟩\nf(xs) ← ⟨x: sum xs⟩",
            "duplicate field x",
        ),
        (
            "f : Vec Int n → Int\nf(xs) ← ⟨result: sum xs⟩",
            "inferred ⟨result: Int⟩",
        ),
    ] {
        let error = describe(source).unwrap_err();
        assert!(error.contains(reason), "{source}\n{error}");
    }
    let source = "f : Vec Int n → ⟨x: (Vec Int n,) ∥ unit: Unit⟩
f(xs) ←
  v ← ⟨x: (xs,) ∥ unit: ()⟩
  ⟨x: x ∥ unit: _⟩ ← v
  ⟨x: x ∥ unit: ()⟩";
    assert_eq!(
        Program::parse(source).unwrap().run(&[8]).unwrap(),
        "⟨x: ([8],), unit: ()⟩"
    );
}

#[test]
fn projecting_never_skips_members_and_failures_are_left_to_right() {
    for (product, wanted) in [
        (
            "⟨first: xs → take 4 ∥ second: xs → take 3 ∥ keep: length xs⟩.keep",
            4,
        ),
        (
            "⟨first: xs → take 3 ∥ second: xs → take 4 ∥ keep: length xs⟩.keep",
            3,
        ),
        ("(xs → take 4, xs → take 3, length xs).2", 4),
        ("(xs → take 3, xs → take 4, length xs).2", 3),
    ] {
        let source = format!("f(xs) ← {product}");
        let graph = parse(&source).unwrap();
        for inspect in [false, true] {
            let Err(failure) = graph.run_with_failure(vec![], inspect, Clone::clone) else {
                panic!("{source} succeeded");
            };
            assert_eq!(
                failure.counts.as_ref().unwrap().permitted,
                wanted,
                "{source}"
            );
            let mixed = Program::parse(&source).unwrap();
            let failure = mixed.run_with_failure(&[], inspect).unwrap_err();
            assert_eq!(
                failure.counts.as_ref().unwrap().permitted,
                wanted,
                "{source}"
            );
        }
    }
}

#[test]
fn cpu_array_execution_and_generated_rust_preserve_products() {
    let source = "f : Vec F32 n → (F32, ⟨values: Vec F32 n ∥ unit: Unit⟩)
f(xs) ←
  a ← ⟨values: xs ∥ unit: ()⟩
  (sum a.values, a)";
    let program = Program::parse(source).unwrap();
    let expected = "⟨result: (3, ⟨values: [1, 2] ∥ unit: ()⟩)⟩";
    assert_eq!(program.run_f32(&[1., 2.], "").unwrap(), expected);
    assert!(
        program
            .inspect_f32(&[1., 2.], "")
            .unwrap()
            .ends_with(expected)
    );
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for (name, code, expected) in [
        ("arrays", program.rust().unwrap(), expected),
        (
            "integer",
            Program::parse("f(xs) ← (sum(xs), ⟨items: xs⟩)")
                .unwrap()
                .rust()
                .unwrap(),
            "⟨result: (3, ⟨items: [1, 2]⟩)⟩",
        ),
    ] {
        let src = format!("{name}.rs");
        fs::write(root.join(&src), code).unwrap();
        let built = Command::new("rustc")
            .current_dir(root)
            .args(["--edition=2024", &src])
            .output()
            .unwrap();
        assert!(
            built.status.success(),
            "{}",
            String::from_utf8_lossy(&built.stderr)
        );
        fs::write(root.join("input"), "1 2").unwrap();
        let output = Command::new(root.join(name))
            .stdin(fs::File::open(root.join("input")).unwrap())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), expected);
    }
}

fn cli(root: &Path, args: &[&str]) -> Result<String, String> {
    let result = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .current_dir(root)
        .args(args)
        .output()
        .unwrap();
    if result.status.success() {
        Ok(String::from_utf8(result.stdout).unwrap())
    } else {
        Err(String::from_utf8(result.stderr).unwrap())
    }
}

#[test]
fn module_aliases_are_transparent_through_namespaces_and_reexports() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(
        root.join("ops.tes"),
        "pub type Stats ← ⟨total: Int ∥ count: Int⟩
pub summarize(xs: Vec Int n) → Stats ← ⟨total: sum(xs) ∥ count: length(xs)⟩
pub ordered(r: Stats) → (Int, Int) ← (r.total, r.count)",
    )
    .unwrap();
    fs::write(
        root.join("api.tes"),
        "pub use ops (Stats as Summary, summarize as calculate, ordered)",
    )
    .unwrap();
    fs::write(root.join("input"), "1 2 3").unwrap();
    let main = root.join("main.tes");
    fs::write(
        &main,
        "use api as a
use api (Summary as S)
type Local ← S
main(xs: Vec Int n) → ⟨s: a.Summary ∥ t: (Int, Int) ∥ copy: Local⟩ ←
  summary ← a.calculate(xs)
  ⟨total: total ∥ count: _⟩ ← summary
  ⟨s: summary ∥ t: ⟨total: total ∥ count: length(xs)⟩ → a.ordered ∥ copy: summary⟩",
    )
    .unwrap();
    let result = cli(root, &["run", "main.tes", "input"]).unwrap();
    assert_eq!(
        result.trim(),
        "⟨s: ⟨total: 6 ∥ count: 3⟩, t: (6, 3), copy: ⟨total: 6 ∥ count: 3⟩⟩"
    );
    assert!(cli(root, &["type", "main.tes"]).unwrap().contains(
        "⟨s: ⟨total: Int ∥ count: Int⟩ ∥ t: (Int, Int) ∥ copy: ⟨total: Int ∥ count: Int⟩⟩"
    ));
    assert!(
        cli(root, &["exports", "api.tes"])
            .unwrap()
            .contains("pub type Summary")
    );
    assert!(
        cli(root, &["exports", "api.tes", "--expanded", "--json"])
            .unwrap()
            .contains(": Vec Int n → ⟨total: Int ∥ count: Int⟩")
    );
    fs::write(
        &main,
        "use ops (ordered)
main(xs) ← ⟨count: length(xs) ∥ total: sum(xs)⟩ → ordered",
    )
    .unwrap();
    assert!(
        cli(root, &["run", "main.tes", "input"])
            .unwrap_err()
            .contains("expects ⟨total: Int ∥ count: Int⟩")
    );
    fs::write(
        &main,
        "type Start ← Next\ntype Next ← (Start,)\nmain(xs) ← xs",
    )
    .unwrap();
    assert!(
        cli(root, &["type", "main.tes"])
            .unwrap_err()
            .contains("cycle")
    );
}
