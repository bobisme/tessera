use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Output, Stdio},
};
use tessera::language::Language;
use tessera::modules::Project;

const SOURCE: &str = include_str!("fixtures/codec_record.tes");
const INPUT: &str = r#"{"point":[2.5,null],"first":{"note":"hello","active":true},"last":-7}"#;
const WIRE: &str = include_str!("fixtures/codec_record_v3.json");

fn cli(args: &[&str], input: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .args(args)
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

fn success(out: Output) -> String {
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn executes_ordered_codecs_under_type_and_local_renaming() {
    let dir = tempfile::tempdir().unwrap();
    let lib = dir.path().join("records.tes");
    let renamed = dir.path().join("renamed.tes");
    fs::write(&lib, SOURCE).unwrap();
    fs::write(
        &renamed,
        SOURCE.replace("Details", "Information").replace(
            "repeat(codec: Entry) → Entry ← codec",
            "repeat(payload: Entry) → Entry ← payload",
        ),
    )
    .unwrap();
    let expected: Value = serde_json::from_str(INPUT).unwrap();
    let formatted = tessera::format::format(
        &SOURCE.replace("  codec 3", "    codec   3"),
        Language::Today,
    )
    .unwrap();
    assert!(formatted.contains("\n  codec 3\n"), "{formatted}");
    Project::from_stdin(formatted).unwrap();
    for path in [&lib, &renamed] {
        let path = path.to_str().unwrap();
        assert_eq!(
            success(cli(&["codec", "encode", path, "Entry"], INPUT)).trim(),
            WIRE.trim_end()
        );
        let output = success(cli(&["codec", "decode", path, "Entry"], WIRE));
        assert_eq!(serde_json::from_str::<Value>(&output).unwrap(), expected);
    }

    // A public re-export keeps the derived schema with its definition.
    let bridge = dir.path().join("bridge.tes");
    fs::write(&bridge, "pub use records (Entry as Item)\n").unwrap();
    assert_eq!(
        success(cli(
            &["codec", "encode", bridge.to_str().unwrap(), "Item"],
            INPUT
        ))
        .trim(),
        WIRE.trim_end()
    );
}

#[test]
fn validates_wire_and_logical_inputs_without_echoing_values() {
    let project = Project::from_stdin(SOURCE.into()).unwrap();
    let schema = project
        .interface_item(Path::new("-"), "Entry", false, false)
        .unwrap()
        .codec
        .unwrap();
    for bad in [
        INPUT.replace("\"last\":-7", "\"last\":1,\"last\":2"),
        INPUT.replace("\"note\":\"hello\"", "\"note\":42"),
        INPUT.replace("\"note\":\"hello\"", "\"note\":\"hello\",\"note\":\"bye\""),
        INPUT.replace("\"last\":-7", "\"last\":9223372036854775808"),
        INPUT.replace("\"last\":-7", "\"unknown\":\"do not echo\""),
        INPUT.replace("\"point\":[2.5,null]", "\"point\":[2.5]"),
        INPUT.replace("2.5", "1e999"),
    ] {
        let error = schema.encode_json(&bad).unwrap_err();
        assert!(!error.contains("do not echo"), "{error}");
    }
    for (bad, expected) in [
        (WIRE.replacen("[3,", "[4,", 1), "version 3"),
        (WIRE.replace(r#"["last",-7],"#, ""), "one wire entry"),
        (
            WIRE.replace(
                r#"["active",true],["note","hello"]"#,
                r#"["note","hello"],["active",true]"#,
            ),
            "declaration order",
        ),
        (
            WIRE.replace(r#"["last",-7]"#, r#"["last","private payload"]"#),
            "expected Int",
        ),
    ] {
        let error = schema.decode_json(&bad).unwrap_err();
        assert!(error.contains(expected), "{error}");
        assert!(!error.contains("private payload"), "{error}");
    }
    for number in [
        "-0.0",
        "1.0000000000000002",
        "5e-324",
        "1.7976931348623157e308",
    ] {
        let data = INPUT.replace("2.5", number);
        let encoded = schema.encode_json(&data).unwrap();
        let decoded = schema.decode_json(&encoded.to_string()).unwrap();
        assert_eq!(
            decoded["point"][0].as_f64().unwrap().to_bits(),
            number.parse::<f64>().unwrap().to_bits()
        );
    }
}

#[test]
fn exports_and_reference_share_ordered_schema_and_declaration_sites() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("schema.tes");
    fs::write(&file, SOURCE).unwrap();
    let path = file.to_str().unwrap();
    let result = success(cli(&["exports", path, "--json"], ""));
    let items: Vec<Value> = serde_json::from_str(&result).unwrap();
    let item = items.iter().find(|item| item["name"] == "Entry").unwrap();
    let schema = &item["codec"];
    assert_eq!(schema["version"], 3);
    assert_eq!(schema["request"]["span"]["line"], 4);
    let fields = schema["fields"].as_array().unwrap();
    assert_eq!(
        fields
            .iter()
            .map(|field| &field["name"])
            .collect::<Vec<_>>(),
        [&json!("last"), &json!("first"), &json!("point")]
    );
    assert_eq!(
        fields[0]["declaration"]["span"],
        json!({"text":"last","line":3,"start":22,"end":26})
    );
    let active = &fields[1]["fields"][0];
    assert_eq!(active["declaration"]["span"]["line"], 0);
    assert_eq!(active["declaration"]["span"]["text"], "active");
    let reference = success(cli(&["reference", path], ""));
    assert!(reference.contains("codec 3 (ordered-json/1) ⟨last: Int ∥ first: ⟨active: Bool ∥ note: String⟩ ∥ point: (F64, Unit)⟩"));
}

#[test]
fn rejects_missing_codecs_and_nested_restricted_types_at_both_sites() {
    for (source, primary, expected, request) in [
        (
            "pub type Entry ← ⟨field: Seq Int⟩\n  codec 1\n",
            "-:1:30:",
            "missing public field codec",
            "-:2:3:",
        ),
        (
            "type Hidden ← Int\npub type Entry ← ⟨field: (Int, ⟨inner: Hidden⟩)⟩\n  codec 1\n",
            "-:2:",
            "private type path",
            "-:3:3:",
        ),
        (
            "pub opaque type Token ← HiddenToken(Int)\npub type Entry ← ⟨field: ⟨inner: Token⟩⟩\n  codec 1\n",
            "-:2:",
            "opaque type requires an explicit public representation",
            "-:3:3:",
        ),
        (
            "pub type Hidden ← Secret String\npub type Entry ← ⟨field: (Int, Seq Hidden)⟩\n  codec 1\n",
            "-:1:",
            "cannot expose Secret",
            "-:3:3:",
        ),
        (
            "type Entry ← ⟨field: Int⟩\n  codec 1\n",
            "-:1:",
            "requires a public record",
            "-:2:3:",
        ),
    ] {
        let error = Project::from_stdin(source.into()).unwrap_err();
        assert!(error.starts_with(primary), "{error}");
        assert!(error.contains(expected), "{error}");
        assert!(
            error.contains(&format!("{request} codec requested here")),
            "{error}"
        );
        assert!(!error.contains("HiddenToken"), "{error}");
    }
}
