use std::{
    io::Write,
    path::Path,
    process::{Command, Stdio},
};
use tessera::{FailureClass, composite::Program, types::describe};

fn run(source: &str, input: &str) -> String {
    Program::parse(source)
        .unwrap()
        .run_scalars(input, false)
        .unwrap()
        .0
}

fn cli(command: &str, name: &str, input: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    let mut child = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .arg(command)
        .arg(path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn cli_distinguishes_whole_equality_from_masks() {
    let fixture = "typed-comparisons.tes";
    let input = "[[[-0.0,2],[3,4]],[[0.0,5],[3,2]]]";
    let expected = "⟨same: false, different: true, equal: [[true, false], [true, false]], less: [[false, true], [false, false]], tuple: true⟩";
    assert_eq!(cli("run", fixture, input).trim(), expected);
    assert!(cli("inspect", fixture, input).trim().ends_with(expected));
    let text = cli("type", fixture, "");
    let page = cli("reference", fixture, "");
    assert!(page.contains("## `compare`") && page.contains("equal: Matrix Bool 2 2"));
    for label in [
        "same: Bool",
        "equal: Matrix Bool 2 2",
        "less: Matrix Bool 2 2",
    ] {
        assert!(text.contains(label), "{text}");
    }
}

#[test]
fn whole_equality_observes_shape_even_when_there_are_no_cells() {
    let source = "f : Matrix Int 0 3 × Matrix Int 0 4 → Bool\nf(a, b) ← a = b";
    assert_eq!(run(source, "[[],[]]"), "⟨result: false⟩");
    let source = "f : Vec F32 _ × Vec F32 _ → Bool\nf(a, b) ← a = b";
    assert_eq!(run(source, "[[-0.0],[0.0]]"), "⟨result: true⟩");
    assert_eq!(run(source, "[[-0.0],[0.0,0.0]]"), "⟨result: false⟩");
    let source = "f : Seq (Seq Int) × Seq (Seq Int) → Bool\nf(a, b) ← a = b";
    assert_eq!(run(source, "[[[1],[2,3]],[[1],[2,3]]]"), "⟨result: true⟩");
    assert_eq!(run(source, "[[[1],[2,3]],[[1,2],[3]]]"), "⟨result: false⟩");
}

#[test]
fn masks_broadcast_by_trailing_axes_and_are_not_conditions() {
    let outer = "f : Matrix Int _ 1 × Vec Int _ → Matrix Bool _ _\nf(a, b) ← a < b";
    assert_eq!(
        run(outer, "[[[1],[3]],[1,2,4]]"),
        "⟨result: [[false, true, true], [false, false, true]]⟩"
    );
    let source = "f : Matrix Int 2 2 × Vec Int 2 → Matrix Bool 2 2\nf(a, b) ← equalEach(a, b)";
    assert_eq!(
        run(source, "[[[1,2],[2,1]],[1,1]]"),
        "⟨result: [[true, false], [false, true]]⟩"
    );
    let source = "f : Vec Int _ × Vec Int _ → Vec Bool _\nf(a, b) ← equalEach(a, b)";
    let error = Program::parse(source)
        .unwrap()
        .run_scalars("[[1,2],[1,2,3]]", false)
        .unwrap_err();
    assert_eq!(error.class, FailureClass::Precondition);
    assert_eq!(error.operation.as_deref(), Some("equalEach"));
    assert!(
        error
            .message
            .contains("cannot broadcast shapes [2] and [3]")
    );
    assert!(error.declaration.is_some());
    let source = "f : Matrix Int 0 3 × Matrix Int 1 3 → Matrix Bool 0 3\nf(a, b) ← a >= b";
    assert_eq!(run(source, "[[],[[1,2,3]]]"), "⟨result: []⟩");
    for body in ["if a < b then true else false", "a < b < a"] {
        let source = format!("f : Vec Int 2 × Vec Int 2 → Bool\nf(a, b) ← {body}");
        assert!(describe(&source).unwrap_err().contains("needs scalar Bool"));
    }
}

#[test]
fn products_compare_structurally_and_tuple_order_is_lexicographic() {
    let src = "f : () → (Bool, Bool, Bool, Bool)\nf() ← (⟨a: (1, 'α')⟩ = ⟨a: (1, 'α')⟩, (1, 99) < (2, 0), (1, \"β\") < (1, \"α\"), \"e\\u{301}\" = \"é\")";
    assert_eq!(run(src, ""), "⟨result: (true, true, false, false)⟩");
    for (body, expected) in [
        ("(1,) = (1, 2)", "same kind"),
        ("⟨a: 1 ∥ b: 2⟩ = ⟨b: 2 ∥ a: 1⟩", "same kind"),
        ("(1, true) < (1, false)", "ordering needs numbers"),
        ("⟨x: 1⟩ < ⟨x: 2⟩", "explicit sort keys"),
    ] {
        let source = format!("f : () → Bool\nf() ← {body}");
        assert!(
            describe(&source).unwrap_err().contains(expected),
            "{source}"
        );
    }
    // Lexicographic order skips comparisons, not evaluation of tuple members.
    let p = Program::parse("f : () → Bool\nf() ← (1, 2.0) < (2, 1.0 ÷ 0.0)").unwrap();
    assert!(
        p.run_scalars("", false)
            .unwrap_err()
            .message
            .contains("division by zero")
    );
}

#[test]
fn stable_sort_uses_explicit_keys_and_distinct_uses_typed_key_identity() {
    for precision in ["Real", "F32"] {
        let program =
            format!("f : Seq Int × Vec {precision} _ → Seq Int\nf(xs, keys) ← sortBy(keys, xs)");
        assert_eq!(
            run(&program, "[[1,2,3,4],[0.0,-0.0,-1.0,0.0]]"),
            "⟨result: [3, 1, 2, 4]⟩"
        );
    }
    let input = r#"[[{"id":["b",2],"active":true},{"id":["a",1],"active":false},{"active":true,"id":["b",2]},{"id":["c",3],"active":true}],[2,1,2,1]]"#;
    let output = cli("run", "typed-keys.tes", input);
    assert_eq!(
        output.trim(),
        "⟨sorted: [⟨id: (\"a\", 1) ∥ active: false⟩, ⟨id: (\"c\", 3) ∥ active: true⟩, ⟨id: (\"b\", 2) ∥ active: true⟩, ⟨id: (\"b\", 2) ∥ active: true⟩], unique: [⟨id: (\"b\", 2) ∥ active: true⟩, ⟨id: (\"a\", 1) ∥ active: false⟩, ⟨id: (\"c\", 3) ∥ active: true⟩], first: \"a\"⟩"
    );
    let src = "f : Seq Bytes → Seq Bytes\nf(xs) ← distinct(xs)";
    assert_eq!(
        run(src, "[[[0,255],[0],[0,255]]]"),
        "⟨result: [[0, 255], [0]]⟩"
    );
    let src = "f : Seq (Int, String) → Seq (Int, String)\nf(xs) ← sort(xs)";
    assert_eq!(
        run(src, r#"[[[2,"a"],[1,"b"],[1,"a"]]]"#),
        "⟨result: [(1, \"a\"), (1, \"b\"), (2, \"a\")]⟩"
    );
    let src = "f : Seq String × Vec Int _ → Seq String\nf(xs, keys) ← sortBy(keys, xs)";
    let error = Program::parse(src)
        .unwrap()
        .run_scalars(r#"[["a"],[]]"#, false)
        .unwrap_err();
    assert_eq!(error.class, FailureClass::Precondition);
    assert!(error.message.contains("0 keys for 1 items"));
}

#[test]
fn unsupported_key_kinds_are_rejected_without_evaluating() {
    for kind in ["Real", "F32", "(Int, F32)", "⟨part: Real⟩", "Seq Real"] {
        let src = format!("f : Seq ({kind}) → Seq ({kind})\nf(xs) ← distinct(xs)");
        assert!(
            describe(&src).unwrap_err().contains("not a hashable key"),
            "{src}"
        );
    }
    for kind in ["Secret Int", "(Int → Int)", "Handle"] {
        let src = format!("f : Seq ({kind}) → Bool\nf(xs) ← xs = xs");
        assert!(describe(&src).is_err(), "{src}");
        let src = format!("f : Seq ({kind}) → Seq ({kind})\nf(xs) ← distinct(xs)");
        assert!(describe(&src).is_err(), "{src}");
    }
}
