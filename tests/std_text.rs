#[path = "support/builds.rs"]
mod builds;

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
        ("private-real", "unknown name 'f64FromDecimal'"),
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

/// Length of the ASCII digits at the start of `text`.
fn digits(text: &str) -> usize {
    text.bytes().take_while(u8::is_ascii_digit).count()
}

fn sign(text: &str) -> usize {
    usize::from(text.starts_with(['+', '-']))
}

fn error(offset: usize, code: &str) -> String {
    format!("Err(⟨offset: {offset} ∥ code: {code}()⟩)")
}

/// What `parseInt` should print, from Rust's parser and a separate reading of
/// the documented grammar.
fn expected_int(text: &str) -> String {
    let start = sign(text);
    let end = start + digits(&text[start..]);
    if end == start {
        error(end, "ExpectedDigit")
    } else if end < text.len() {
        error(end, "ExpectedEnd")
    } else {
        text.parse::<i64>()
            .map_or_else(|_| error(0, "OutOfRange"), |n| format!("Ok({n})"))
    }
}

fn expected_real(text: &str) -> String {
    let mut at = sign(text);
    let whole = digits(&text[at..]);
    at += whole;
    let mut fraction = 0;
    if text[at..].starts_with('.') {
        fraction = digits(&text[at + 1..]);
        at += 1 + fraction;
    }
    if whole + fraction == 0 {
        return error(at, "ExpectedDigit");
    }
    if text[at..].starts_with(['e', 'E']) {
        at += 1 + sign(&text[at + 1..]);
        let exponent = digits(&text[at..]);
        at += exponent;
        if exponent == 0 {
            return error(at, "ExpectedDigit");
        }
    }
    if at < text.len() {
        return error(at, "ExpectedEnd");
    }
    let value: f64 = text.parse().unwrap();
    if value.is_finite() {
        // Rust prints the shortest text that identifies one value, so equal
        // text means equal bits.
        format!("Ok({value})")
    } else {
        error(0, "OutOfRange")
    }
}

fn number_inputs() -> Vec<String> {
    let mut inputs: Vec<String> = [
        "",
        "+",
        "-",
        "0",
        "-0",
        "+0",
        "007",
        "12",
        "+12",
        "--1",
        "+-1",
        " 1",
        "1 ",
        "1_000",
        "1,5",
        "12x",
        "x12",
        "0x10",
        "١",
        "１",
        "1١",
        "1é",
        "é",
        "🙂",
        "-🙂",
        "9223372036854775807",
        "9223372036854775808",
        "-9223372036854775808",
        "-9223372036854775809",
        "9223372036854775810",
        "-9223372036854775810",
        "99999999999999999999",
        "99999999999999999999x",
        "00000000000000000000001",
        ".",
        ".5",
        "5.",
        "1.x",
        "1..2",
        "1.2.3",
        "1.5e",
        "1.5e+",
        "1.5ex",
        "1e5",
        "1E5",
        "+1E+2",
        "1e-2",
        "1e2e3",
        "1e2.5",
        "e5",
        "-.5",
        "-5.",
        "5.e1",
        ".e1",
        "-.",
        "1.5é",
        "inf",
        "-inf",
        "infinity",
        "nan",
        "NaN",
        // Overflow: the largest F64, the last text that rounds to it, the halfway point.
        "1.7976931348623157e308",
        "1.7976931348623158e308",
        "1.7976931348623159e308",
        "179769313486231580793728971405301e276",
        "1e308",
        "1e309",
        "-1e309",
        "1e99999999999999999999",
        // Subnormals, and the point below which values round to zero.
        "2.2250738585072014e-308",
        "2.2250738585072011e-308",
        "5e-324",
        "4.9e-324",
        "3e-324",
        "2.4703282292062328e-324",
        "2.4703282292062327e-324",
        "2e-324",
        "-2e-324",
        "1e-99999999999999999999",
        // Halfway cases, ties to even.
        "9007199254740993",
        "9007199254740991",
        "9007199254740995",
        "9007199254740993.0000000000000000000000000000000000000000000001",
        "9007199254740992.9999999999999999999999999999999999999999999999",
        "1.00000000000000011102230246251565404236316680908203125",
        "1.00000000000000011102230246251565404236316680908203124",
        "1.00000000000000011102230246251565404236316680908203126",
        "0.1",
        "0.2",
        "0.30000000000000004",
        "123456789012345678901234567890",
    ]
    .map(String::from)
    .into();
    inputs.extend((1..=400).map(|n| (1.0 / f64::from(n)).to_string()));
    // A fixed xorshift sequence keeps failures reproducible.
    let mut state = 0x9e37_79b9_7f4a_7c15_u64;
    let mut next = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    for _ in 0..1000 {
        let x = f64::from_bits(next());
        if x.is_finite() {
            // Both spellings of any finite F64 must come back unchanged.
            inputs.extend([x.to_string(), format!("{x:e}")]);
        }
        inputs.push((next() as i64).to_string());
        let length = next() % 9;
        let alphabet = b"0123456789019+-..eE x";
        inputs.push(
            (0..length)
                .map(|_| alphabet[next() as usize % alphabet.len()] as char)
                .collect(),
        );
    }
    inputs
}

#[test]
fn numbers_match_rust_in_the_interpreter_and_native_code() {
    let inputs = number_inputs();
    let expected: Vec<String> = inputs
        .iter()
        .map(|text| format!("({}, {})", expected_int(text), expected_real(text)))
        .collect();
    let input = json!([inputs]);
    let output = run("numbers", input.clone());
    let check = |output: &str, backend: &str| {
        let found = output
            .strip_prefix("⟨result: [")
            .and_then(|rest| rest.strip_suffix("]⟩"))
            .unwrap();
        // Split between items, which all start with `(Ok(` or `(Err(`.
        let found = found
            .replace(", (Ok(", "\n(Ok(")
            .replace(", (Err(", "\n(Err(");
        let found: Vec<&str> = found.lines().collect();
        assert_eq!(found.len(), inputs.len(), "{backend}");
        for ((text, found), expected) in inputs.iter().zip(found).zip(&expected) {
            assert_eq!(found, expected, "{backend}: {text:?}");
        }
    };
    check(&output, "interpreter");

    let dir = tempfile::tempdir().unwrap();
    for backend in builds::backends() {
        let binary = dir.path().join(backend);
        let built = Command::new(env!("CARGO_BIN_EXE_tessera"))
            .args(["build", "--backend", backend])
            .arg(fixture("numbers"))
            .arg("-o")
            .arg(&binary)
            .output()
            .unwrap();
        assert!(
            built.status.success(),
            "{}",
            String::from_utf8_lossy(&built.stderr)
        );
        let mut child = Command::new(&binary)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        write!(child.stdin.take().unwrap(), "{input}").unwrap();
        let native = child.wait_with_output().unwrap();
        assert!(native.status.success());
        check(String::from_utf8(native.stdout).unwrap().trim(), backend);
    }
}

#[test]
fn json_numbers_convert_with_the_same_rules() {
    for (input, expected) in [
        ("-12", "⟨result: Ok((Ok(-12), Ok(-12)))⟩"),
        (
            "1.0",
            "⟨result: Ok((Err(⟨offset: 1 ∥ code: ExpectedEnd()⟩), Ok(1)))⟩",
        ),
        (
            "1e400",
            "⟨result: Ok((Err(⟨offset: 1 ∥ code: ExpectedEnd()⟩), Err(⟨offset: 0 ∥ code: OutOfRange()⟩)))⟩",
        ),
    ] {
        assert_eq!(run("json-numbers", json!([input])), expected);
    }
}

/// JSON input must reach the program as the nearest F64. The default parser in
/// serde_json was off by one unit in the last place for about one in six values.
#[test]
fn json_input_reads_reals_exactly() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("main.tes");
    std::fs::write(&file, "main(xs: Seq F64) → Seq F64 ← xs\n").unwrap();
    let mut texts = vec![
        "6.55288592398131e-22".to_owned(),
        "4.4462105605076063e-13".into(),
    ];
    texts.extend(
        number_inputs()
            .into_iter()
            .filter(|text| serde_json::from_str::<Value>(text).is_ok_and(|x| x.is_f64()))
            .filter(|text| text.parse::<f64>().is_ok_and(f64::is_finite)),
    );
    assert!(texts.len() > 1000);
    let expected: Vec<String> = texts
        .iter()
        .map(|text| text.parse::<f64>().unwrap().to_string())
        .collect();
    let mut child = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .arg("run")
        .arg(&file)
        .arg("-")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    write!(child.stdin.take().unwrap(), "[[{}]]", texts.join(",")).unwrap();
    let output = String::from_utf8(child.wait_with_output().unwrap().stdout).unwrap();
    assert_eq!(
        output.trim(),
        format!("⟨result: [{}]⟩", expected.join(", "))
    );
}
