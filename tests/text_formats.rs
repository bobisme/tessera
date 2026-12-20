use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Write,
    process::{Command, Stdio},
};

fn run(reports: &[&[u8]], lines: &[&str], positions: &[Value]) -> String {
    let mut child = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .args([
            "run",
            concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/examples/text-format-roundtrips.tes"
            ),
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    write!(
        child.stdin.take().unwrap(),
        "{}",
        json!([reports, lines, positions])
    )
    .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

fn reference_report(input: &[u8]) -> Result<Vec<(String, i64)>, Option<String>> {
    let value: Value = serde_json::from_slice(input).map_err(|_| None)?;
    let rows = value
        .as_array()
        .ok_or_else(|| Some("ExpectedTable()".into()))?;
    let mut seen = BTreeSet::new();
    rows.iter()
        .enumerate()
        .map(|(row, entry)| {
            let Some([key, count]) = entry.as_array().map(Vec::as_slice) else {
                return Err(Some(format!("ExpectedPair({row})")));
            };
            let key = key
                .as_str()
                .ok_or_else(|| Some(format!("ExpectedKey({row})")))?;
            if !seen.insert(key) {
                return Err(Some(format!("DuplicateKey({row})")));
            }
            let count = count
                .as_i64()
                .ok_or_else(|| Some(format!("ExpectedCount({row})")))?;
            Ok((key.to_owned(), count))
        })
        .collect()
}

#[test]
fn word_count_reports_roundtrip_against_serde_json() {
    let reports = [
        b"[]".as_slice(),
        br#" [ ["z",2], ["a",1] ] "#,
        r#"[["β",2],["a",1],["ος’",1]]"#.as_bytes(),
        r#"[["e\u0301",3],["é",4],["\uD834\uDD1E",5],["🙂",6]]"#.as_bytes(),
        br#"[["",-9223372036854775808],["\u0000\"\\",9223372036854775807]]"#,
    ];
    let canonical: Vec<_> = reports
        .iter()
        .map(|report| {
            let sorted: BTreeMap<_, _> = reference_report(report).unwrap().into_iter().collect();
            serde_json::to_string(&sorted.into_iter().collect::<Vec<_>>()).unwrap()
        })
        .collect();
    let reports: Vec<_> = reports
        .into_iter()
        .chain(canonical.iter().map(String::as_bytes))
        .collect();
    let expected = reports
        .iter()
        .zip(canonical.iter().cycle())
        .map(|(report, canonical)| {
            let rows = reference_report(report).unwrap();
            format!("Ok((Map {rows:?}, {canonical:?}))")
        })
        .collect::<Vec<_>>()
        .join(", ");
    assert_eq!(
        run(&reports, &[], &[]),
        format!("⟨reports: [{expected}], lines: [], positions: []⟩")
    );
    let count = reports.len();
    println!(
        "Word-count reports: {count}/{count} decoded values and canonical prints match serde_json."
    );
}

#[test]
fn malformed_word_count_reports_keep_the_row_field_or_json_location() {
    let schema_cases = [
        ("{}", "ExpectedTable()"),
        (r#"[["β",1],0]"#, "ExpectedPair(1)"),
        (r#"[["β",1],["x",2,3]]"#, "ExpectedPair(1)"),
        (r#"[["β",1],[false,2]]"#, "ExpectedKey(1)"),
        (r#"[["β",1],["x",false]]"#, "ExpectedCount(1)"),
        (r#"[["x",1e0]]"#, "ExpectedCount(0)"),
        (r#"[["x",2.0]]"#, "ExpectedCount(0)"),
        (r#"[["x",9223372036854775808]]"#, "ExpectedCount(0)"),
        (r#"[["x",-9223372036854775809]]"#, "ExpectedCount(0)"),
        (r#"[["β",1],["\u03b2",2]]"#, "DuplicateKey(1)"),
    ];
    let syntax_cases = [
        (b"[[\"x\", \xff]]".as_slice(), 7, 1, "invalidUtf8"),
        (br#"[["x", 1,]]"#, 9, 2, "syntax"),
        (br#"[["x",01]]"#, 7, 1, "syntax"),
        (br#"[["\uD800",1]]"#, 3, 0, "invalidScalar"),
    ];
    let schema = schema_cases.iter().map(|(input, expected)| {
        assert_eq!(
            reference_report(input.as_bytes()),
            Err(Some(expected.to_string()))
        );
        format!("Err({expected})")
    });
    let syntax = syntax_cases.iter().map(|(input, offset, field, code)| {
        assert_eq!(reference_report(input), Err(None));
        format!(
            "Err(Json(⟨byteOffset: {offset} ∥ path: [Element(0), Element({field})] ∥ code: {code:?}⟩))"
        )
    });
    let expected = schema.chain(syntax).collect::<Vec<_>>().join(", ");
    let reports = schema_cases
        .iter()
        .map(|(input, _)| input.as_bytes())
        .chain(syntax_cases.iter().map(|(input, ..)| *input))
        .collect::<Vec<_>>();
    assert_eq!(
        run(&reports, &[], &[]),
        format!("⟨reports: [{expected}], lines: [], positions: []⟩")
    );
    let schema_count = schema_cases.len();
    let syntax_count = syntax_cases.len();
    println!(
        "Word-count errors: {schema_count}/{schema_count} schema row/fields match the serde_json-based decoder; {syntax_count}/{syntax_count} rejected JSON cases match the pinned byte/path/code."
    );
}

fn reference_line(text: &str) -> Result<(&str, i64, i64, &str), &'static str> {
    let name = |s: &str| !s.is_empty() && !s.contains([' ', '\t', '\r', '\n']);
    let signed = |s: &str| {
        s.starts_with(['+', '-'])
            .then(|| s.parse::<i64>().ok())
            .flatten()
    };
    let (head, rest) = text.split_once(" is ").ok_or("name")?;
    if !name(head) {
        return Err("name");
    }
    let (dx, rest) = rest.split_once(',').ok_or("dx")?;
    let dx = signed(dx).ok_or("dx")?;
    let (dy, base) = rest.split_once(" from ").ok_or("dy")?;
    let dy = signed(dy).ok_or("dy")?;
    if !name(base) {
        return Err("base");
    }
    Ok((head, dx, dy, base))
}

#[test]
fn relative_positions_roundtrip_against_rust_string_and_integer_parsing() {
    let lines = [
        "B is +17,-161 from A",
        "🙂 is +0,-0 from e\u{301}",
        "β! is +0006,-0010 from Χ",
        "e\u{301} is -9223372036854775808,+9223372036854775807 from é",
        "𝄞 is +42,+1 from 裏",
    ];
    let mut positions = Vec::new();
    let mut expected_lines = Vec::new();
    let mut expected_positions = Vec::new();
    for text in lines {
        let (name, dx, dy, base) = reference_line(text).unwrap();
        positions.push(json!({ "name": name, "dx": dx, "dy": dy, "base": base }));
        let record = format!("⟨name: {name:?} ∥ dx: {dx} ∥ dy: {dy} ∥ base: {base:?}⟩");
        let canonical = format!("{name} is {dx:+},{dy:+} from {base}");
        expected_lines.push(format!("Ok(({record}, {canonical:?}))"));
        expected_positions.push(format!("Ok({record})"));
    }
    assert_eq!(
        run(&[], &lines, &positions),
        format!(
            "⟨reports: [], lines: [{}], positions: [{}]⟩",
            expected_lines.join(", "),
            expected_positions.join(", ")
        )
    );
    let count = lines.len();
    println!(
        "Position sentences: {count}/{count} text-to-value and {count}/{count} value-to-text round trips match Rust."
    );
}

#[test]
fn malformed_position_sentences_point_to_a_field_and_unicode_scalar() {
    let cases = [
        (" B is +17,-161 from A", "name", 0, "invalidName"),
        ("🙂 iz +17,-161 from A", "name", 3, "expectedLiteral"),
        ("B is 1,+2 from A", "dx", 5, "expectedSign"),
        ("B is +,+2 from A", "dx", 6, "expectedDigit"),
        ("B is +１,+2 from A", "dx", 6, "expectedDigit"),
        ("B is +1", "dx", 7, "expectedLiteral"),
        (
            "e\u{301} is +9223372036854775808,+1 from A",
            "dx",
            25,
            "integerOverflow",
        ),
        (
            "β is +1,-9223372036854775809 from A",
            "dy",
            27,
            "integerOverflow",
        ),
        ("🙂 is +2,+x from Χ", "dy", 9, "expectedDigit"),
        ("B is +1,+2 fro", "dy", 14, "expectedLiteral"),
        ("B is +1,+2 from ", "base", 16, "invalidName"),
        ("B is +1,+2 from A B", "base", 17, "invalidName"),
    ];
    let expected = cases
        .iter()
        .map(|(text, field, offset, code)| {
            assert_eq!(reference_line(text), Err(*field));
            format!("Err(⟨field: {field:?} ∥ runeOffset: {offset} ∥ code: {code:?}⟩)")
        })
        .collect::<Vec<_>>()
        .join(", ");
    let lines = cases.iter().map(|(text, ..)| *text).collect::<Vec<_>>();
    let positions = [
        json!({ "name": "", "dx": 0, "dy": 0, "base": "A" }),
        json!({ "name": "A", "dx": 0, "dy": 0, "base": "🙂\tB" }),
    ];
    assert_eq!(
        run(&[], &lines, &positions),
        format!(
            "⟨reports: [], lines: [{expected}], positions: [Err(⟨field: \"name\" ∥ runeOffset: 0 ∥ code: \"invalidName\"⟩), Err(⟨field: \"base\" ∥ runeOffset: 1 ∥ code: \"invalidName\"⟩)]⟩"
        )
    );
    let parsed = cases.len();
    let printed = positions.len();
    println!(
        "Position errors: {parsed}/{parsed} rejected fields match Rust and exact scalar/code fixtures; {printed}/{printed} invalid print values identify the offending field."
    );
}
