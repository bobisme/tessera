use serde_json::{Value, json};
use std::{
    io::Write,
    path::PathBuf,
    process::{Command, Output, Stdio},
};

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(format!("text-{name}.tes"))
}

fn invoke(name: &str, input: &Value) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .arg("run")
        .arg(fixture(name))
        .arg("-")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    write!(child.stdin.take().unwrap(), "{input}").unwrap();
    child.wait_with_output().unwrap()
}

fn run(name: &str, input: Value) -> String {
    let output = invoke(name, &input);
    assert!(
        output.status.success(),
        "{input}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().into()
}

fn assert_entry_error(name: &str, input: Value, expected: &str) {
    let output = invoke(name, &input);
    assert_eq!(output.status.code(), Some(1), "{input}");
    assert!(output.stdout.is_empty(), "{input}");
    assert_eq!(
        String::from_utf8(output.stderr).unwrap().trim(),
        format!("entry returned {expected}"),
        "{input}",
    );
}

fn assert_fields(output: &str, fields: &[&str]) {
    for field in fields {
        assert!(output.contains(field), "missing {field:?} in {output}");
    }
}

#[test]
fn scalar_and_grapheme_boundaries_are_byte_offsets() {
    let output = run("search", json!(["e\u{301}\r\n👩‍💻🇯🇵", "\u{301}", 5, 16]));
    assert_fields(
        &output,
        &[
            "scalars: [0, 1, 3, 4, 5, 9, 12, 16, 20, 24]",
            "graphemes: [0, 3, 5, 16, 24]",
            "found: Some(⟨start: 1 ∥ end: 3⟩)",
            r#"slice: Ok("👩\u{200d}💻")"#,
        ],
    );
    let output = run("search", json!(["", "", 0, 0]));
    assert_fields(
        &output,
        &[
            "scalars: [0]",
            "graphemes: [0]",
            "found: Some(⟨start: 0 ∥ end: 0⟩)",
            r#"slice: Ok("")"#,
        ],
    );
    for (start, end) in [(-1, 0), (1, 1), (0, 1), (2, 0), (0, i64::MAX)] {
        let output = run("search", json!(["é", "e\u{301}", start, end]));
        assert_fields(&output, &["found: None", "slice: Err(InvalidRange())"]);
    }
    let output = run("search", json!(["é", "", 2, 2]));
    assert_fields(&output, &[r#"slice: Ok("")"#]);
}

#[test]
fn trim_uses_unicode_whitespace_and_keeps_the_interior() {
    for (source, expected) in [
        ("\u{85}\u{a0}λ\u{a0}x\u{3000}\r\n", r#"trimmed: "λ\u{a0}x""#),
        ("\t \u{200b}\u{feff}\n", r#"trimmed: "\u{200b}\u{feff}""#),
        ("\u{3000}\u{85}", r#"trimmed: """#),
    ] {
        assert_fields(&run("search", json!([source, "", 0, 0])), &[expected]);
    }
}

#[test]
fn literal_edits_preserve_empty_fields_and_never_rescan_replacements() {
    for (input, split, replaced) in [
        (
            json!(["aaaaa", "aa", "aa!", 7]),
            r#"split: Ok(["", "", "a"])"#,
            r#"replaced: Ok("aa!aa!a")"#,
        ),
        (
            json!(["🙂a🙂", "🙂", "", 1]),
            r#"split: Ok(["", "a", ""])"#,
            r#"replaced: Ok("a")"#,
        ),
        (
            json!(["e\u{301}", "\u{301}", "🌱", 4]),
            r#"split: Ok(["e", ""])"#,
            "replaced: Err(ByteError(CapacityExceeded()))",
        ),
        (
            json!(["é", "e\u{301}", "", 2]),
            r#"split: Ok(["é"])"#,
            r#"replaced: Ok("é")"#,
        ),
        (
            json!(["", "é", "", 0]),
            r#"split: Ok([""])"#,
            r#"replaced: Ok("")"#,
        ),
        (
            json!(["a", "", "b", -1]),
            "split: Err(EmptyNeedle())",
            "replaced: Err(EmptyNeedle())",
        ),
    ] {
        assert_fields(&run("edit", input), &[split, replaced]);
    }
}

#[test]
fn normalization_distinguishes_canonical_and_compatibility_forms() {
    let output = run("edit", json!(["e\u{301} ﬁ ① 각", "/", "-", 512]));
    assert_fields(
        &output,
        &[
            r#"nfc: "é ﬁ ① 각""#,
            r#"nfd: "e\u{301} ﬁ ① 각""#,
            r#"nfkc: "é fi 1 각""#,
            r#"nfkd: "e\u{301} fi 1 각""#,
        ],
    );
}

#[test]
fn builders_fork_and_format_full_width_integers_with_byte_limits() {
    for (input, expected) in [
        (
            json!([41, "é", "🙂", "ß", i64::MIN]),
            r#"Ok(("", "é", "é🙂", "éß", Ok("-9223372036854775808:-9223372036854775808")))"#,
        ),
        (
            json!([4, "", "", "", 0]),
            r#"Ok(("", "", "", "", Ok("0:+0")))"#,
        ),
        (
            json!([3, "é", "a", "b", 0]),
            r#"Ok(("", "é", "éa", "éb", Err(ByteError(CapacityExceeded()))))"#,
        ),
    ] {
        assert_eq!(run("builder", input), format!("⟨result: {expected}⟩"));
    }
    for (input, expected) in [
        (
            json!([2, "é", "a", "", 0]),
            "Err(ByteError(CapacityExceeded()))",
        ),
        (
            json!([-1, "", "", "", 0]),
            "Err(ByteError(InvalidCapacity()))",
        ),
    ] {
        assert_entry_error("builder", input, expected);
    }
}

#[test]
fn incremental_utf8_is_validated_before_building_and_normalizing() {
    let source = "e\u{301}🙂";
    let chunks = source.bytes().map(|byte| vec![byte]).collect::<Vec<_>>();
    assert_eq!(
        run("utf8-builder", json!([7, chunks])),
        r#"⟨result: Ok("é🙂")⟩"#,
    );
    for (input, expected) in [
        (
            json!([7, [[101, 204], [], [129, 240], [159], [153]]]),
            "Err(ByteError(TruncatedUtf8(3)))",
        ),
        (
            json!([7, [[101, 204], [129, 240], [159], [255]]]),
            "Err(ByteError(InvalidUtf8(3)))",
        ),
        (
            json!([2, [[101, 204], [255]]]),
            "Err(ByteError(CapacityExceeded()))",
        ),
    ] {
        assert_entry_error("utf8-builder", input, expected);
    }
}

#[test]
fn builder_constructor_and_unicode_primitives_are_private() {
    for (name, diagnostic) in [
        ("private-builder", "private name 'TextBuilder'"),
        ("private-primitive", "unknown name 'unicodeNormalize'"),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_tessera"))
            .arg("type")
            .arg(fixture(name))
            .output()
            .unwrap();
        assert!(!output.status.success());
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(stderr.contains(diagnostic), "{stderr}");
    }
}
