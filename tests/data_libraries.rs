use std::{
    io::Write,
    path::Path,
    process::{Command, Output},
};

fn cli(command: &str, fixture: &str, input: &str, options: &[&str]) -> Output {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(fixture);
    let mut args = Command::new(env!("CARGO_BIN_EXE_tessera"));
    args.arg(command).arg(path);
    if command == "run" {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        file.write_all(input.as_bytes()).unwrap();
        args.arg(file.path()).args(options).output().unwrap()
    } else {
        args.args(options).output().unwrap()
    }
}

fn run(fixture: &str, input: &str) -> String {
    let output = cli("run", fixture, input, &[]);
    assert!(
        output.status.success(),
        "{}: {}",
        fixture,
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

#[test]
fn indexed_transforms_preserve_order_and_report_boundaries() {
    let fixture = "seq-transforms.tes";
    for (input, expected) in [
        (
            r#"[[1,-2,3],[4,5],["a","b"],2,1]"#,
            concat!(
                r#"⟨indexed: [(0, "a"), (1, "b")], get: Some(-2), updated: Some([1, 9, 3]), "#,
                r#"parts: ([1, 3], [-2]), zip: Err((3, 2)), shortest: [(1, "a"), (-2, "b")], "#,
                "interleaved: [1, 4, -2, 5, 3], windows: Ok([[1, -2], [-2, 3]]), ",
                "chunks: Ok([[1, -2], [3]]), scanned: [101, 99, 102], seeded: [100, 101, 99, 102]⟩",
            ),
        ),
        (
            r#"[[0],[2,3],["a"],9223372036854775807,1]"#,
            concat!(
                r#"⟨indexed: [(0, "a")], get: None, updated: None, parts: ([], [0]), "#,
                r#"zip: Ok([(0, "a")]), shortest: [(0, "a")], interleaved: [0, 2, 3], "#,
                "windows: Ok([]), chunks: Ok([[0]]), scanned: [100], seeded: [100, 100]⟩",
            ),
        ),
        (
            "[[],[],[],1,-1]",
            "⟨indexed: [], get: None, updated: None, parts: ([], []), zip: Ok([]), shortest: [], interleaved: [], windows: Ok([]), chunks: Ok([]), scanned: [], seeded: [100]⟩",
        ),
        (
            r#"[[],[4,5],["a"],0,0]"#,
            r#"⟨indexed: [(0, "a")], get: None, updated: None, parts: ([], []), zip: Err((0, 1)), shortest: [], interleaved: [4, 5], windows: Err(0), chunks: Err(0), scanned: [], seeded: [100]⟩"#,
        ),
        (
            "[[3],[],[],-2,-1]",
            "⟨indexed: [], get: None, updated: None, parts: ([3], []), zip: Err((1, 0)), shortest: [], interleaved: [3], windows: Err(-2), chunks: Err(-2), scanned: [103], seeded: [100, 103]⟩",
        ),
    ] {
        assert_eq!(run(fixture, input), expected, "{input}");
    }
}

#[test]
fn map_changes_and_aggregation_preserve_order_and_duplicate_values() {
    let fixture = "ordered-collections.tes";
    for (input, expected) in [
        (
            r#"[[["b",1],["a",2]],[["a",8],["c",3]],[["b",5],["a",7],["b",5],["b",6]],["ba","ab","bc","ba","z"]]"#,
            concat!(
                r#"⟨hit: Some(1), miss: None, before: [("b", 1), ("a", 2)], merged: [("b", 1), ("a", 8), ("c", 3)], "#,
                r#"updated: [("b", 2), ("c", 3), ("x", 1)], entries: Map [("b", [5, 5, 6]), ("a", [7])], "#,
                r#"grouped: Map [("b", ["ba", "bc", "ba"]), ("a", ["ab"]), ("z", ["z"])], totals: Map [("b", "/ba/bc/ba"), ("a", "/ab"), ("z", "/z")]⟩"#,
            ),
        ),
        (
            "[[],[],[],[]]",
            r#"⟨hit: None, miss: None, before: [], merged: [], updated: [("b", 1), ("x", 1)], entries: Map [], grouped: Map [], totals: Map []⟩"#,
        ),
    ] {
        assert_eq!(run(fixture, input), expected, "{input}");
    }
}

#[test]
fn grouping_rejects_unhashable_keys_before_execution() {
    let fixture = "backends/nonhashable-group-key.tes";
    for (command, options) in [
        ("type", &[][..]),
        ("check", &["--no-lean"][..]),
        ("run", &[][..]),
    ] {
        let output = cli(command, fixture, "[[]]", options);
        assert!(!output.status.success(), "{command}");
        let error = String::from_utf8(output.stderr).unwrap();
        assert!(
            error.contains("Real is not a hashable key"),
            "{command}: {error}"
        );
    }
}

#[test]
fn ordered_scan_preserves_its_first_checked_failure() {
    let output = cli(
        "run",
        "seq-transforms.tes",
        "[[9223372036854775807,-100],[],[],1,0]",
        &["--json"],
    );
    assert!(!output.status.success());
    let error: serde_json::Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(error["class"], "arithmetic", "{error}");
    assert_eq!(error["operation"], "add", "{error}");
}
