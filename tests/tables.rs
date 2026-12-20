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

fn cli(command: &str, path: &Path, input: &str) -> String {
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
fn cli_runs_and_inspects_insertion_order_and_unicode_frequencies() {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/deterministic-tables.tes");
    let input = r#"["éλe\u0301éλ",["beta","alpha","beta"]]"#;
    let expected = r#"⟨counts: Map [('é', 2), ('λ', 2), ('e', 1), ('\u{301}', 1)], tokens: Map [("beta", 2), ("alpha", 1)], equal: true, original: [("b", 1), ("a", 2)], replaced: [("b", 3), ("a", 2)], moved: [("a", 2), ("b", 3)], sameSet: true, items: ["a", "b"], sorted: "[[\"a\",2],[\"b\",1]]", sortedItems: "[\"a\",\"b\"]"⟩"#;
    assert_eq!(cli("run", &path, input).trim(), expected);
    assert!(cli("inspect", &path, input).trim().ends_with(expected));
    assert!(cli("type", &path, "").contains("counts: Map Rune Int"));
    assert!(cli("reference", &path, "").contains("## `tables`"));
}

#[test]
fn typed_json_uses_exact_product_keys_and_checks_lookups() {
    let program = r#"
f : Map (String, Int) String × Set ⟨flag: Bool ∥ key: Bytes⟩ → (String, Bool, Int, Int)
f(m, s) ← (mapGet(("x", 1), m), containsKey(⟨flag: true ∥ key: encodeUtf8("x")⟩, s), length(m), length(s))
"#;
    let input = r#"[[[["x",1],"old"],[["x",1],"new"]],[{"key":[120],"flag":true},{"flag":true,"key":[120]}]]"#;
    assert_eq!(run(program, input), r#"⟨result: ("new", true, 1, 1)⟩"#);
    let err = Program::parse(program)
        .unwrap()
        .run_scalars("[[],[]]", false)
        .unwrap_err();
    assert_eq!(err.class, FailureClass::Precondition);
    assert_eq!(err.operation.as_deref(), Some("mapGet"));
    assert!(err.message.contains("key is absent"));

    let program = "f : Map String (Vec Int 2) × Vec Int _ → Map String (Vec Int 2)\nf(m, xs) ← mapInsert(\"x\", xs, m)";
    let program = Program::parse(program).unwrap();
    assert!(program.run_scalars("[[],[1,2]]", false).is_ok());
    let err = program.run_scalars("[[],[1]]", false).unwrap_err();
    assert_eq!(err.class, FailureClass::Precondition);
    assert_eq!(err.operation.as_deref(), Some("mapInsert"));
    assert!(err.message.contains("shape [1] does not match"));
}

#[test]
fn sorted_serialization_is_explicit_and_recursive() {
    let source = r#"
f : Map Int (Map Bytes Real) × Map Int (Map Bytes Real) → (Bool, Bool, String)
f(a, b) ← (a = b, serializeSorted(a) = serializeSorted(b), serializeSorted(a))
"#;
    let input = "[[[10,[[[3],-0.0],[[2],1.0]]],[2,[]]],[[2,[]],[10,[[[2],1.0],[[3],0.0]]]]]";
    assert_eq!(
        run(source, input),
        "⟨result: (true, true, \"[[2,[]],[10,[[[2],1.0],[[3],0.0]]]]\")⟩"
    );
    let source = "f : Set (Bool, String) → String\nf(xs) ← serializeSorted(xs)";
    assert_eq!(
        run(
            source,
            r#"[[[true,"z"],[false,"β"],[false,"a"],[true,"a"]]]"#
        ),
        r#"⟨result: "[[false,\"a\"],[false,\"β\"],[true,\"a\"],[true,\"z\"]]"⟩"#
    );
}

#[test]
fn constructors_use_output_context_for_empty_collections() {
    let source = "f : () → ⟨m: Map String Int ∥ s: Set Int ∥ n: Map Rune Int⟩\nf() ← ⟨m: mapFromEntries([]) ∥ s: setFromItems([]) ∥ n: frequencies(\"\")⟩";
    assert_eq!(run(source, ""), "⟨m: Map [], s: Set [], n: Map []⟩");
}

#[test]
fn table_key_types_are_checked_statically() {
    for source in [
        "f : Map Real Int → Bool\nf(x) ← x = x",
        "f : Set (String, F32) → Int\nf(x) ← length(x)",
        "f : Seq (Map String (Set Real)) → Int\nf(x) ← length(x)",
        "f : () → Map Real Int\nf() ← mapFromEntries([(0.0, 1)])",
    ] {
        assert!(
            describe(source).unwrap_err().contains("not a hashable key"),
            "{source}"
        );
    }
    let source = "f : Map Int Int → Bool\nf(x) ← containsKey(true, x)";
    assert!(
        describe(source)
            .unwrap_err()
            .contains("expects key Int, got Bool")
    );
}
