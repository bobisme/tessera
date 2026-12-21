use std::{path::Path, process::Command};
use tessera::{FailureClass, composite::Program};

#[test]
fn text_values_run_and_inspect_through_the_cli() {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/text-values.tes");
    let run = |cmd| {
        let result = Command::new(env!("CARGO_BIN_EXE_tessera"))
            .arg(cmd)
            .arg(&source)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{cmd}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        String::from_utf8(result.stdout).unwrap()
    };
    let expected = "⟨runes: 5, bytes: 15, rune: 'ん', byte: 129, part: \"んに\", clusters: 1, cluster: \"e\\u{301}\", normalized: false, roundTrip: true⟩";
    assert_eq!(run("run").trim(), expected);
    let inspection = run("inspect");
    assert!(inspection.contains(" : Rune = 'ん'"), "{inspection}");
    assert!(inspection.contains(" : Byte = 129"), "{inspection}");
    assert!(inspection.trim_end().ends_with(expected), "{inspection}");
    let types = run("type");
    assert!(
        types.starts_with("() → ⟨runes: Int ∥ bytes: Int"),
        "{types}"
    );
    assert!(types.contains(" : Seq String = graphemes"), "{types}");
}

#[test]
fn strict_decode_returns_a_byte_offset_and_lossy_decode_is_explicit() {
    let plan = Program::parse(
        "f : Bytes → ⟨result: Result String Utf8Error ∥ offset: Int ∥ lossy: String ∥ fallback: String⟩\n\
         f(b) ←\n  \
           decoded ← decodeUtf8 b\n  \
           offset ← if isOk(decoded) then -1 else utf8ErrorOffset(decoded)\n  \
           ⟨result: decoded ∥ offset: offset ∥ lossy: decodeUtf8Lossy(b) ∥ fallback: decoded → utf8Or(\"missing\")⟩",
    )
    .unwrap();
    for (input, expected) in [
        (
            "[[206,187]]",
            "result: Ok(\"λ\"), offset: -1, lossy: \"λ\", fallback: \"λ\"",
        ),
        (
            "[[206,187,255,97,255]]",
            "result: Err(Utf8Error(byteOffset: 2)), offset: 2, lossy: \"λ�a�\", fallback: \"missing\"",
        ),
        (
            "[[97,226,130]]",
            "result: Err(Utf8Error(byteOffset: 1)), offset: 1, lossy: \"a�\", fallback: \"missing\"",
        ),
        (
            "[[]]",
            "result: Ok(\"\"), offset: -1, lossy: \"\", fallback: \"\"",
        ),
    ] {
        assert_eq!(
            plan.run_scalars(input, false).unwrap().0,
            format!("⟨{expected}⟩"),
        );
    }
    for input in ["[[256]]", "[[-1]]", "[\"λ\"]", "[[1.5]]"] {
        let failure = plan.run_scalars(input, false).unwrap_err();
        assert_eq!(failure.class, FailureClass::Precondition);
        assert!(failure.message.contains("expected Bytes"), "{failure}");
    }
    assert!(plan.rust().unwrap().contains("value_ops::decode_utf8(b)"));
    assert_eq!(
        plan.gpu_rust_with_failure("cuda").unwrap_err().class,
        FailureClass::UnsupportedTarget,
    );
}

#[test]
fn mixed_argument_errors_do_not_echo_text_or_byte_payloads() {
    let plan = Program::parse("f : String × Int → Rune\nf(s, i) ← s[i]").unwrap();
    for (raw, position) in [
        (r#"[["private-value"], 0]"#, 1),
        (r#"["abc", "private-value"]"#, 2),
    ] {
        let error = plan.run_scalars(raw, false).unwrap_err();
        assert_eq!(error.class, FailureClass::Precondition);
        assert!(error.message.contains(&format!("argument {position}:")));
        assert!(!error.message.contains("private-value"));
    }
    let bytes = Program::parse("f : Bytes → Int\nf(b) ← length b").unwrap();
    let error = bytes.run_scalars("[[65,66,99999]]", false).unwrap_err();
    assert!(!error.message.contains("99999"));
}

#[test]
fn indexing_and_slicing_use_the_collection_units() {
    let source = "f : String × Int × Int → String\nf(s, a, b) ← slice(a, b, s)";
    let plan = Program::parse(source).unwrap();
    let run = |input| plan.run_scalars(input, false).map(|(out, _)| out);
    assert_eq!(run(r#"["é🙂a", 1, 2]"#).unwrap(), "⟨result: \"🙂\"⟩");
    assert_eq!(run(r#"["é🙂a", 3, 3]"#).unwrap(), "⟨result: \"\"⟩");
    assert_eq!(run(r#"["", 0, 0]"#).unwrap(), "⟨result: \"\"⟩");
    for input in [
        r#"["é🙂a", -1, 1]"#,
        r#"["é🙂a", 2, 1]"#,
        r#"["é🙂a", 0, 4]"#,
        r#"["", 9223372036854775807, 9223372036854775807]"#,
    ] {
        assert_eq!(run(input).unwrap_err().class, FailureClass::Bounds);
    }
    let byte = Program::parse("f : Bytes → Byte\nf(b) ← b[0]").unwrap();
    assert_eq!(
        byte.run_scalars("[[]]", false).unwrap_err().class,
        FailureClass::Bounds,
    );
    assert_eq!(
        byte.run_scalars("[[255]]", false).unwrap().0,
        "⟨result: 255⟩"
    );
    let clusters = Program::parse("f : String → Int\nf(s) ← length(graphemes(s))").unwrap();
    assert_eq!(
        clusters.run_scalars(r#"["👩‍💻🇯🇵e\u0301"]"#, false).unwrap().0,
        "⟨result: 3⟩",
    );
}

#[test]
fn literal_lowering_preserves_multiline_bytes_and_type_boundaries() {
    let plan = Program::parse(concat!(
        "f : () → Bool\r\n",
        "f() ←\r\n",
        "  text ←\r\n",
        "    \"\"\"\r\n",
        "    x#y  \r\n",
        "    \"\"\"\r\n",
        "  text = \"x#y  \\r\\n\"",
    ))
    .unwrap();
    assert_eq!(plan.run_scalars("", false).unwrap().0, "⟨result: true⟩");
    for (source, expected) in [
        ("f : () → Rune\nf() ← '\\u{d800}'", "Unicode scalar"),
        ("f : () → Rune\nf() ← 'ab'", "scalar"),
        ("f : () → String\nf() ← 'é'", "inferred result: Rune"),
        ("f : () → Bool\nf() ← 'é' = \"é\"", "same kind"),
        ("f : () → Rune\nf() ← \"é\"[1.0]", "Int offsets"),
        (
            "f : () → String\nf() ← f\"{item}\"",
            "requires a local binding",
        ),
    ] {
        let error = Program::parse(source).err().expect("invalid program");
        assert!(error.contains(expected), "{source}: {error}");
    }
}
