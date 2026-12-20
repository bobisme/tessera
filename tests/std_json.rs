use serde_json::{Value, json};
use std::{
    io::Write,
    path::Path,
    process::{Command, Output, Stdio},
};

fn cli(path: &Path, args: &[&str], input: &str) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_tessera"));
    let mut child = command
        .arg(args[0])
        .arg(path)
        .args(&args[1..])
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
    child.wait_with_output().unwrap()
}

fn fixture() -> &'static Path {
    Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/std-json.tes"
    ))
}

fn limits(bytes: usize, depth: usize, nodes: usize, token_bytes: usize) -> Value {
    json!({ "bytes": bytes, "depth": depth, "nodes": nodes, "tokenBytes": token_bytes })
}

fn roundtrip(input: &[u8], limits: Value) -> String {
    let output = cli(fixture(), &["run"], &json!([input, limits]).to_string());
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

fn err(offset: usize, path: &str, code: &str) -> String {
    format!("⟨result: Err(⟨byteOffset: {offset} ∥ path: [{path}] ∥ code: \"{code}\"⟩)⟩")
}

#[test]
fn roundtrip_retains_exact_numbers_order_and_unicode_scalars() {
    let input = r#" {"z": [ null, false, true, -0, 9223372036854775808123, 1.2300E+0009 ],"a":"\uD834\uDD1E\n\u0001\u0065\u0301"} "#;
    let expected = "{\"z\":[null,false,true,-0,9223372036854775808123,1.2300E+0009],\"a\":\"𝄞\\n\\u0001e\u{301}\"}";
    assert_eq!(
        roundtrip(input.as_bytes(), limits(1024, 4, 10, 128)),
        format!("⟨result: Ok({expected:?})⟩")
    );
    for (input, expected) in [
        ("{}", "{}"),
        ("[]", "[]"),
        (r#""\"\\\/\b\t\r\f""#, r#""\"\\/\b\t\r\f""#),
    ] {
        assert_eq!(
            roundtrip(input.as_bytes(), limits(128, 0, 1, 128)),
            format!("⟨result: Ok({expected:?})⟩")
        );
    }
}

#[test]
fn ordered_loops_handle_wide_frames_and_large_output_buffers() {
    let members = (0..1024)
        .rev()
        .map(|i| format!("\"field{i}\":[{i},false]"))
        .collect::<Vec<_>>()
        .join(",");
    let document = format!("{{{members}}}");
    assert_eq!(
        roundtrip(document.as_bytes(), limits(document.len(), 2, 3073, 16)),
        format!("⟨result: Ok({document:?})⟩")
    );
}

#[test]
fn parallel_map_isolates_json_buffers_and_preserves_input_order() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("parallel-json.tes");
    std::fs::write(
        &source,
        r#"use std.json (Error, defaults, decodeText, encode)

roundTrip(text) : String → Result String Error ←
  limits ← defaults()
  value ← decodeText(text, limits)?
  encode(value, limits)

main(inputs) : Seq String → Seq (Result String Error) ←
  parMap(roundTrip, inputs)
"#,
    )
    .unwrap();
    let input: Vec<_> = (0..32)
        .map(|i| {
            if i % 4 == 2 {
                r#"{"a":0,"\u0061":1}"#.into()
            } else {
                format!("{{\"a\":[{i},true],\"b\":-0}}")
            }
        })
        .collect();
    let expected = input
        .iter()
        .enumerate()
        .map(|(i, document)| {
            if i % 4 == 2 {
                r#"Err(⟨byteOffset: 7 ∥ path: [Field("a")] ∥ code: "duplicateKey"⟩)"#.into()
            } else {
                format!("Ok({document:?})")
            }
        })
        .collect::<Vec<String>>()
        .join(", ");
    let output = cli(&source, &["run"], &json!([input]).to_string());
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8(output.stdout).unwrap().trim(),
        format!("⟨result: [{expected}]⟩")
    );
}

#[test]
fn reports_the_first_bad_byte_and_only_decoded_path_parts() {
    for (input, offset, path, code) in [
        (
            br#"{"a":1,"\u0061":2}"#.as_slice(),
            7,
            r#"Field("a")"#,
            "duplicateKey",
        ),
        (
            br#"{"\uD834\uDD1E":1,"\uD834\uDD1e":2}"#,
            18,
            r#"Field("𝄞")"#,
            "duplicateKey",
        ),
        (
            br#"{"a":[0,{"z":"\uD800"}]}"#,
            14,
            r#"Field("a"), Element(1), Field("z")"#,
            "invalidScalar",
        ),
        (br#""\uDC00""#, 1, "", "invalidScalar"),
        (br#"{"a":[0,]}"#, 8, r#"Field("a"), Element(1)"#, "syntax"),
        (
            b"{\"a\":\"\xc3\xa9\xff\"}",
            8,
            r#"Field("a")"#,
            "invalidUtf8",
        ),
        (
            b"{\"a\":\"\xed\xa0\x80\"}",
            6,
            r#"Field("a")"#,
            "invalidUtf8",
        ),
        (b"\"x\xe2\x82", 2, "", "invalidUtf8"),
        (b"[\xff]", 1, "Element(0)", "invalidUtf8"),
        (b"\"x\x01\"", 2, "", "syntax"),
        (b"[?\"\xff\"", 1, "Element(0)", "syntax"),
        (b"{}x\xff", 2, "", "trailingData"),
        (br#"{"a": "#, 6, r#"Field("a")"#, "unexpectedEnd"),
        (b"01", 1, "", "syntax"),
        (b"-01", 2, "", "syntax"),
        (b"1.", 2, "", "unexpectedEnd"),
        (b"1e+]", 3, "", "syntax"),
        (b"+2", 0, "", "syntax"),
        (b"NaN", 0, "", "syntax"),
        (b"\x0bnull", 0, "", "syntax"),
    ] {
        assert_eq!(
            roundtrip(input, limits(128, 8, 100, 128)),
            err(offset, path, code),
            "{input:?}"
        );
    }
}

#[test]
fn enforces_each_limit_at_an_exact_boundary() {
    for (input, budgets, offset, path, code) in [
        ("[0] ", limits(3, 1, 2, 1), 3, "", "byteLimit"),
        (" [0]", limits(2, 1, 2, 1), 2, "", "byteLimit"),
        (
            "[[0]]",
            limits(128, 1, 5, 32),
            2,
            "Element(0), Element(0)",
            "depthLimit",
        ),
        (
            r#"{"a":0}"#,
            limits(128, 3, 1, 32),
            5,
            r#"Field("a")"#,
            "nodeLimit",
        ),
        (r#"{"long":1}"#, limits(128, 3, 8, 3), 4, "", "tokenLimit"),
        ("\"é\"", limits(128, 3, 8, 2), 2, "", "tokenLimit"),
        ("\"é\"", limits(2, 3, 8, 32), 2, "", "byteLimit"),
        ("true", limits(128, 3, 8, 3), 3, "", "tokenLimit"),
        ("", limits(0, 129, 0, 0), 0, "", "invalidLimits"),
    ] {
        assert_eq!(
            roundtrip(input.as_bytes(), budgets),
            err(offset, path, code)
        );
    }
    assert_eq!(
        roundtrip(b"[0]", limits(3, 1, 2, 1)),
        "⟨result: Ok(\"[0]\")⟩"
    );
    assert_eq!(roundtrip(b"[]", limits(2, 0, 1, 0)), "⟨result: Ok(\"[]\")⟩");
    let deep = format!("{}0{}", "[".repeat(128), "]".repeat(128));
    assert_eq!(
        roundtrip(deep.as_bytes(), limits(257, 128, 129, 1)),
        format!("⟨result: Ok({deep:?})⟩")
    );
}

#[test]
fn public_constructors_and_encoder_bounds_work_without_decoding() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("encoder.tes");
    std::fs::write(
        &source,
        "
use std.json as json

encode(limits) : json.Limits → Result String json.Error ←
  token ← json.decimal(\"1e9999999999\")?
  object ← mapFromEntries([(\"z\", json.Text(\"\\u{1}\")), (\"a\", json.Number(token))])
  json.encode(json.Object(object), limits)

main(limits) : json.Limits → ⟨result: Result String json.Error⟩ ←
  ⟨result: encode(limits)⟩
",
    )
    .unwrap();
    for (budgets, expected) in [
        (
            limits(128, 2, 3, 32),
            "⟨result: Ok(\"{\\\"z\\\":\\\"\\\\u0001\\\",\\\"a\\\":1e9999999999}\")⟩".into(),
        ),
        (limits(128, 2, 3, 4), err(9, r#"Field("z")"#, "tokenLimit")),
        (limits(8, 2, 3, 32), err(8, r#"Field("z")"#, "byteLimit")),
        (limits(128, 0, 3, 32), err(5, r#"Field("z")"#, "depthLimit")),
        (limits(128, 1, 2, 32), err(18, r#"Field("a")"#, "nodeLimit")),
    ] {
        let output = cli(&source, &["run"], &json!([budgets]).to_string());
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(String::from_utf8(output.stdout).unwrap().trim(), expected);
    }
}

#[test]
fn codec_rejects_classified_inputs_and_does_not_export_internal_constructors() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("checked.tes");
    for (program, diagnostic) in [
        (
            "use std.json as json\nmain(data) : Secret json.Json → Result String json.Error ← json.encode(data, json.defaults())",
            "Secret",
        ),
        (
            "use std.json as json\nmain() : () → json.DecimalToken ← json.RawDecimal(\"NaN\")",
            "private",
        ),
        (
            "main(data) : String → String ← jsonToken(data)",
            "jsonToken",
        ),
    ] {
        std::fs::write(&source, program).unwrap();
        let output = cli(&source, &["type"], "");
        assert!(!output.status.success(), "{program}");
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(stderr.contains(diagnostic), "{stderr}");
    }
    let plan = cli(fixture(), &["plan", "--primitives"], "");
    assert!(
        plan.status.success(),
        "{}",
        String::from_utf8_lossy(&plan.stderr)
    );
    let text = String::from_utf8(plan.stdout).unwrap();
    assert!(
        text.contains("jsonLook") && text.contains("jsonToken") && text.contains("jsonQuote"),
        "{text}"
    );
}

#[test]
fn decimal_constructor_validates_without_implicit_conversion() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("decimal.tes");
    std::fs::write(
        &source,
        "
use std.json as json

main(text) : String → ⟨result: Result String json.Error⟩ ←
  value ← match json.decimal(text)
    Ok(token) → Ok(json.decimalSpelling(token))
    Err(error) → Err(error)
  ⟨result: value⟩
",
    )
    .unwrap();
    for (input, expected) in [
        ("-0.00E-009", "⟨result: Ok(\"-0.00E-009\")⟩".into()),
        (" 1", err(0, "", "expectedNumber")),
        ("true", err(0, "", "expectedNumber")),
        ("0x10", err(1, "", "trailingData")),
        ("-Infinity", err(1, "", "syntax")),
    ] {
        let output = cli(&source, &["run"], &json!([input]).to_string());
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(String::from_utf8(output.stdout).unwrap().trim(), expected);
    }
}
