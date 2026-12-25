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
fn std_text_bytes_and_collections_work_through_imports() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/std-text.tes");
    let run = |input: &str| cli("run", &path, input);
    let sample = r#"["A a b!",[206,187,255]]"#;
    let result = run(sample);
    assert!(
        result.contains(r#"tokens: ["a", "a", "b!"], counts: [("a", 2), ("b!", 1)]"#),
        "{result}"
    );
    assert!(result.contains(r#"encoded: [65, 32, 97, 32, 98, 33], decoded: Err(Utf8Error(byteOffset: 2)), fallback: "bad UTF-8", lossy: "λ�""#), "{result}");
    assert!(cli("inspect", &path, sample).contains(result.trim()));
    assert!(cli("type", &path, "").contains("counts: Seq (String, Int)"));

    // Final sigma ignores the intervening accent, but not a following cased letter.
    // U+0130 expands; NBSP and NEL split; zero-width space and BOM do not.
    let result = run(r#"[" Β β\u00a0A\u0085ΟΣ\u0301 ΟΣ\u0301Α İ x\u200By\uFEFF",[206,187]]"#);
    assert!(
        result.contains(r#"counts: [("β", 2), ("a", 1), ("ος\u{301}", 1), ("οσ\u{301}α", 1), ("i\u{307}", 1), ("x\u{200b}y\u{feff}", 1)]"#),
        "{result}"
    );
    assert!(
        result.contains(r#"decoded: Ok("λ"), fallback: "λ", lossy: "λ""#),
        "{result}"
    );

    let result = run(r#"["e\u0301 é e\u0301 👩‍💻🇯🇵",[]]"#);
    assert!(
        result.contains(r#"counts: [("e\u{301}", 2), ("é", 1), ("👩\u{200d}💻🇯🇵", 1)]"#),
        "{result}"
    );
    assert!(
        result.contains(
            r#"clusters: ["e\u{301}", " ", "é", " ", "e\u{301}", " ", "👩\u{200d}💻", "🇯🇵"]"#
        ),
        "{result}"
    );
    for whitespace in ["", "\u{2003}\t\n\r\u{202f}"] {
        let input = serde_json::json!([whitespace, []]).to_string();
        let result = run(&input);
        assert!(result.contains("tokens: [], counts: []"), "{result}");
    }
}

#[test]
fn std_collections_wrappers_preserve_order_and_argument_positions() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/std-collections.tes");
    assert_eq!(
        cli("run", &path, "").trim(),
        r#"⟨result: ([("a", 5), ("b", 3)], 5, ["a", "β"], true, "[[\"a\",2],[\"b\",3]]")⟩"#
    );
}

#[test]
fn std_word_count_example_and_cuda_diagnostic_use_lowered_primitives() {
    let example = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/std-word-count.tes");
    assert_eq!(
        cli("run", &example, r#"["b! A b!"]"#).trim(),
        r#"⟨result: Map [("b!", 2), ("a", 1)]⟩"#
    );
    let directory = tempfile::tempdir().unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .arg("build")
        .arg(example)
        .arg("-o")
        .arg(directory.path().join("word-count"))
        .args(["--target", "cuda", "--json"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    let failure: serde_json::Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(failure["class"], "unsupported_target");
    assert_eq!(failure["operation"], "unicodeLower");
    assert!(
        failure["declaration"]["file"]
            .as_str()
            .unwrap()
            .ends_with("/1/text.tes")
    );
}

#[test]
fn native_unicode_lower_matches_interpreter_in_context() {
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("lower.tes");
    let binary = directory.path().join("lower");
    std::fs::write(
        &source,
        "use std.text (lower)\nmain(text) : String → String ← lower(text)\n",
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .args(["build", "--backend", "rust"])
        .arg(&source)
        .arg("-o")
        .arg(&binary)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    for (text, lower) in [
        ("", ""),
        (
            "Σ ΟΣ\u{345} ΟΣ\u{345}Α \u{345}Σ",
            "σ ος\u{345} οσ\u{345}α \u{345}σ",
        ),
        ("AΣ’B AΣ’ B 1Σ AΣ1ß ΣΣΣ", "aσ’b aς’ b 1σ aς1ß σσς"),
        (
            "İ I É E\u{301} 👩‍💻\u{200b}\u{feff}",
            "i\u{307} i é e\u{301} 👩‍💻\u{200b}\u{feff}",
        ),
    ] {
        let input = serde_json::json!([text]).to_string();
        let mut native = Command::new(&binary)
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        native
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        let native = native.wait_with_output().unwrap();
        assert!(
            native.status.success() && native.stderr.is_empty(),
            "{native:?}"
        );
        let interpreted = cli("run", &source, &input);
        assert_eq!(interpreted.trim(), format!("⟨result: {lower:?}⟩"));
        assert_eq!(native.stdout, interpreted.as_bytes());
    }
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
f : Map Int (Map Bytes F64) × Map Int (Map Bytes F64) → (Bool, Bool, String)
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
        "f : Map F64 Int → Bool\nf(x) ← x = x",
        "f : Set (String, F32) → Int\nf(x) ← length(x)",
        "f : Seq (Map String (Set F64)) → Int\nf(x) ← length(x)",
        "f : () → Map F64 Int\nf() ← mapFromEntries([(0.0, 1)])",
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
