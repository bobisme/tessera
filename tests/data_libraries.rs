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
            error.contains("F64 is not a hashable key"),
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

#[test]
fn segmented_strings_and_histories_keep_boundaries_and_reset_state() {
    let fixture = "segmented.tes";
    assert_eq!(
        run(fixture, r#"[[[2,3],[],[7],[]],[["é",""],[],["🎉"]]]"#),
        "⟨offsets: [0, 2, 2, 3, 3], count: 4, scanned: [8, 5, 3], totals: [5, 10, 3, 10], labels: [1, 0, 1], empty: Some([]), missing: None⟩",
    );
    assert_eq!(
        run(fixture, "[[],[]]"),
        "⟨offsets: [0], count: 0, scanned: [], totals: [], labels: [], empty: None, missing: None⟩",
    );
}

#[test]
fn segmented_offsets_reject_the_first_invalid_position() {
    for (input, expected) in [
        ("[[0],[]]", "Ok([])"),
        ("[[0,0,0],[]]", "Ok([0, 0])"),
        ("[[0,2,2,3],[4,5,6]]", "Ok([9, 0, 6])"),
        ("[[],[]]", "Err(MissingOffsets())"),
        ("[[1,2],[4,5]]", "Err(InvalidOffset(0, 1))"),
        ("[[0,-1,3],[4,5,6]]", "Err(InvalidOffset(1, -1))"),
        ("[[0,2,1,4],[4,5,6]]", "Err(InvalidOffset(2, 1))"),
        (
            "[[0,9223372036854775807],[4]]",
            "Err(InvalidOffset(1, 9223372036854775807))",
        ),
        ("[[0,1],[4,5]]", "Err(WrongEnd(2, 1))"),
    ] {
        assert_eq!(
            run("segmented-offsets.tes", input),
            format!("⟨checked: {expected}⟩"),
            "{input}",
        );
    }
}

#[test]
fn segmented_repetitions_match_the_first_nested_failure() {
    for (nested, flat) in [("scanNested", "scanFlat"), ("reduceNested", "reduceFlat")] {
        for (input, operation) in [
            ("[[[],[9223372036854775807,1],[-1]]]", "add"),
            ("[[[],[-1],[9223372036854775807,1]]]", "quotient"),
        ] {
            let failure = |entry| {
                let output = cli(
                    "run",
                    "segmented-failures.tes",
                    input,
                    &["--only", entry, "--json"],
                );
                assert!(!output.status.success(), "{entry}");
                serde_json::from_slice::<serde_json::Value>(&output.stderr).unwrap()
            };
            let nested = failure(nested);
            let flat = failure(flat);
            assert_eq!(flat["class"], "arithmetic", "{flat}");
            assert_eq!(flat["operation"], operation, "{flat}");
            assert_eq!(flat["class"], nested["class"]);
            assert_eq!(flat["operation"], nested["operation"]);
            assert_eq!(flat["declaration"], nested["declaration"]);
        }
    }
}

#[test]
fn segmented_optimization_preserves_results_and_exact_first_failure() {
    for (fixture, optimized, input, failure) in [
        (
            "segmented.tes",
            true,
            "[[[2,3],[],[7],[]],[[],[\"é\"]]]",
            None,
        ),
        (
            "segmented-i64.tes",
            true,
            "[[[],[-9223372036854775808],[2]],[]]",
            Some("subtract"),
        ),
        ("segmented-offsets.tes", true, "[[0,2,2,3],[4,5,6]]", None),
        (
            "segmented-offsets-i64.tes",
            true,
            "[[0,2,2,3],[9223372036854775807,1,-1]]",
            Some("add"),
        ),
        ("segmented-offsets.tes", true, "[[0,2,1,4],[1,2,3]]", None),
        ("segmented-failures.tes", false, "[[[1,2],[],[3]]]", None),
        (
            "segmented-failures.tes",
            false,
            "[[[-2,9223372036854775807]]]",
            Some("add"),
        ),
        (
            "segmented-failures.tes",
            false,
            "[[[-2,3]]]",
            Some("quotient"),
        ),
    ] {
        let fused = cli("plan", fixture, "", &["--explain"]);
        let baseline = cli("plan", fixture, "", &["--explain", "--no-data-opt"]);
        assert!(
            fused.status.success() && baseline.status.success(),
            "{fixture}"
        );
        assert_eq!(
            String::from_utf8_lossy(&fused.stdout).contains("fused checked Int"),
            optimized
        );
        assert!(!String::from_utf8_lossy(&baseline.stdout).contains("fused checked Int"));
        let actual = cli("run", fixture, input, &["--json"]);
        let expected = cli("run", fixture, input, &["--json", "--no-data-opt"]);
        assert_eq!(actual.status, expected.status);
        assert_eq!(actual.stdout, expected.stdout);
        assert_eq!(actual.stderr, expected.stderr);
        assert_eq!(actual.status.success(), failure.is_none());
        if let Some(operation) = failure {
            let error: serde_json::Value = serde_json::from_slice(&actual.stderr).unwrap();
            assert_eq!(error["class"], "arithmetic", "{error}");
            assert_eq!(error["operation"], operation, "{error}");
            assert!(error["declaration"].is_object(), "{error}");
        }
    }
}

#[test]
fn segmented_storage_constructor_is_private() {
    let output = cli("type", "backends/segmented-private.tes", "", &[]);
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("private name 'SegmentStorage'"),
        "{}",
        String::from_utf8_lossy(&output.stderr),
    );
}
