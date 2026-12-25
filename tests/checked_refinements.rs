use serde_json::Value;
use std::{
    io::Write,
    path::Path,
    process::{Command, Output, Stdio},
};

fn cli(command: &str, fixture: &str, input: &str, options: &[&str]) -> Output {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/refinements");
    let mut child = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .current_dir(path)
        .args([command, fixture])
        .args(options)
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

fn success(output: Output) -> String {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn obligations(fixture: &str) -> Vec<Value> {
    serde_json::from_str(&success(cli("obligations", fixture, "", &[]))).unwrap()
}

#[test]
fn checked_factories_cross_reexports_and_recheck_changed_values() {
    for (input, expected) in [
        ("[1,[]]", r#"⟨result: (Ok(2), None, None, "hello")⟩"#),
        (
            "[65534,[8,9]]",
            r#"⟨result: (Ok(65535), Some(8), Some(9), "hello")⟩"#,
        ),
        (
            "[65535,[8]]",
            r#"⟨result: (Err("port out of range"), Some(8), None, "hello")⟩"#,
        ),
        (
            "[0,[]]",
            r#"⟨result: (Err("port out of range"), None, None, "hello")⟩"#,
        ),
        (
            "[65536,[]]",
            r#"⟨result: (Err("port out of range"), None, None, "hello")⟩"#,
        ),
    ] {
        assert_eq!(success(cli("run", "main.tes", input, &[])).trim(), expected);
    }
    success(cli("check", "main.tes", "", &["--no-lean"]));
}

#[test]
fn raw_and_modified_values_cannot_cross_refined_type_boundaries() {
    for (fixture, fragments) in [
        (
            "unvalidated_port.tes",
            ["Int[1..65535]", "inferred result: Int"],
        ),
        (
            "changed_port.tes",
            ["Int[1..65535]", "inferred result: Int"],
        ),
        ("empty_tail_as_nonempty.tes", ["NonEmpty", "Seq"]),
        ("private_nonempty.tes", ["NonEmptyParts", "private"]),
    ] {
        for command in ["type", "obligations"] {
            let output = cli(command, fixture, "", &[]);
            assert!(!output.status.success(), "{command} {fixture}");
            let error = String::from_utf8(output.stderr).unwrap();
            assert!(
                fragments.iter().all(|fragment| error.contains(fragment)),
                "{fixture}: {error}"
            );
        }
    }
}

#[test]
fn source_linked_report_distinguishes_proof_checks_and_invalidation() {
    let refined = obligations("main.tes");
    let find = |operation, status| {
        refined
            .iter()
            .find(|row| row["operation"] == operation && row["status"] == status)
            .unwrap_or_else(|| panic!("missing {operation} {status}: {refined:#?}"))
    };
    for operation in ["toInt", "index"] {
        let row = find(operation, "proved");
        assert!(
            row["site"]["file"]
                .as_str()
                .unwrap()
                .ends_with("refine.tes")
        );
        assert!(row["call"]["file"].as_str().unwrap().ends_with("main.tes"));
        assert!(!row["guards"].as_array().unwrap().is_empty());
    }
    find("add", "unresolved");
    find("slice", "unresolved");

    let dynamic = obligations("runtime.tes");
    assert_eq!(dynamic.len(), 2, "{dynamic:#?}");
    assert!(dynamic.iter().all(|row| row["status"] == "runtime_checked"));
    for (input, expected) in [
        ("[0,[1]]", "outside Int range"),
        ("[1,[]]", "out of bounds"),
    ] {
        let output = cli("run", "runtime.tes", input, &[]);
        assert!(!output.status.success());
        let error = String::from_utf8(output.stderr).unwrap();
        assert!(error.contains(expected), "{error}");
    }
}

#[test]
fn branch_evidence_cannot_escape_its_arm_or_apply_to_a_different_value() {
    let scope = obligations("guard_scope.tes");
    let statuses: Vec<_> = scope
        .iter()
        .map(|row| row["status"].as_str().unwrap())
        .collect();
    assert_eq!(
        statuses,
        [
            "proved",
            "runtime_checked",
            "unresolved",
            "runtime_checked",
            "runtime_checked",
        ]
    );
}

/// An Int has no bounds of its own, so its type proves nothing. An I64, a U8,
/// a guard and a length do.
#[test]
fn only_a_bound_proves_a_range() {
    let status = |signature: &str, body: &str| {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("main.tes");
        std::fs::write(&file, format!("main({signature}) → Int ←\n{body}\n")).unwrap();
        let rows: Vec<Value> = serde_json::from_str(&success(cli(
            "obligations",
            file.to_str().unwrap(),
            "",
            &[],
        )))
        .unwrap();
        let row = rows.iter().find(|row| row["operation"] == "toInt");
        row.unwrap_or_else(|| panic!("{rows:#?}"))["status"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let all = "toInt[-9223372036854775808..9223372036854775807]";
    let from_zero = "toInt[0..9223372036854775807]";
    for (signature, body, expected) in [
        ("n: Int", format!("  {all}(n)"), "runtime_checked"),
        ("n: I64", format!("  {all}(n)"), "proved"),
        ("n: U8", format!("  {all}(n)"), "proved"),
        ("n: Int[0..9]", format!("  {all}(n)"), "proved"),
        (
            "n: Int",
            format!("  if n ≥ 0 then {from_zero}(n) else 0"),
            "runtime_checked",
        ),
        (
            "n: Int",
            format!("  if n ≥ 0 and n ≤ 9 then {from_zero}(n) else 0"),
            "proved",
        ),
        (
            "n: I64",
            format!("  if n ≥ 0 then {from_zero}(n) else 0"),
            "proved",
        ),
        ("n: Int", format!("  {all}(-7)"), "proved"),
    ] {
        assert_eq!(status(signature, &body), expected, "{signature}: {body}");
    }
}
