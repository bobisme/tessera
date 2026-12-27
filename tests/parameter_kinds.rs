use std::{
    io::Write,
    process::{Command, Stdio},
};

const FIXTURES: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/parameter_kinds"
);

fn cli(args: &[&str], input: &str) -> Result<String, String> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .current_dir(FIXTURES)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    if !input.is_empty() {
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
    }
    let output = child.wait_with_output().unwrap();
    if output.status.success() {
        Ok(String::from_utf8(output.stdout).unwrap().trim().into())
    } else {
        Err(String::from_utf8(output.stderr).unwrap())
    }
}

fn run(file: &str, input: &str) -> Result<String, String> {
    cli(&["run", file], input)
}

fn rejects_statically(file: &str, reasons: &[&str]) {
    for command in ["type", "run", "check"] {
        let mut args = vec![command, file];
        if command == "check" {
            args.push("--no-lean");
        }
        let error = cli(&args, "").unwrap_err();
        assert!(
            reasons.iter().all(|reason| error.contains(reason)),
            "{command} {file}: {error}"
        );
    }
}

#[test]
fn dense_dimensions_check_the_relationship_statically_but_shape_lists_check_values() {
    let dense = "shape-dense.tes";
    let list = "shape-list.tes";
    assert_eq!(
        cli(&["run", dense, "--dims", "r=2,k=2"], "1 2 3 4 5 6").unwrap(),
        "⟨result: [[17], [39]]⟩"
    );
    assert_eq!(
        run(list, "[[2,2],[[1,2],[3,4]],[5,6]]").unwrap(),
        "⟨result: Ok([17, 39])⟩"
    );
    assert_eq!(
        cli(&["run", dense, "--dims", "r=1,k=3"], "1 2 3 4 5 6").unwrap(),
        "⟨result: [[32]]⟩"
    );
    assert_eq!(
        run(list, "[[1,3],[[1,2,3]],[4,5,6]]").unwrap(),
        "⟨result: Ok([32])⟩"
    );
    assert_eq!(run(list, "[[1,0],[[]],[]]").unwrap(), "⟨result: Ok([0])⟩");
    assert_eq!(run(list, "[[0,2],[],[5,6]]").unwrap(), "⟨result: Ok([])⟩");

    rejects_statically(
        "shape-dense-mismatch.tes",
        &[
            "shape-dense-mismatch.tes:line 2:",
            "matmul requires equal batch and inner dimensions",
            r#"["r", "2"] @ ["3", "1"]"#,
        ],
    );
    for (input, reason) in [
        ("[[2],[[1,2],[3,4]],[5,6]]", "expected [rows, columns]"),
        (
            "[[1,2],[[1,2],[3,4]],[5,6]]",
            "row count does not match shape",
        ),
        (
            "[[2,2],[[1,2],[3,4]],[5,6,7]]",
            "shape columns do not match weight length",
        ),
        (
            "[[2,2],[[1,2],[3]],[5,6]]",
            "row width does not match shape",
        ),
    ] {
        let error = run(list, input).unwrap_err();
        assert!(
            error.contains(&format!("entry returned Err(\"{reason}\")")),
            "{error}"
        );
    }
}

#[test]
fn join_checks_projected_key_types_and_structural_labels() {
    let input = r#"[[{"id":1,"label":"one"},{"id":2,"label":"two"}],
                    [{"orderId":1,"paid":true,"receiptId":2},
                     {"orderId":1,"paid":false,"receiptId":3}]]"#;
    assert_eq!(
        run("join-records.tes", input).unwrap(),
        "⟨result: [(1, \"one\", true), (1, \"one\", false)]⟩"
    );
    // Both projections have type Int. The wrong field changes the result.
    assert_eq!(
        run("join-wrong-field.tes", input).unwrap(),
        "⟨result: [(2, \"two\", true)]⟩"
    );
    let structural = r#"[[{"id":{"order":1},"label":"one"}],
                         [{"orderId":{"order":1},"paid":true,"receiptId":{"receipt":2}}]]"#;
    assert_eq!(
        run("join-structural-key.tes", structural).unwrap(),
        "⟨result: [(⟨order: 1⟩, \"one\", true)]⟩"
    );
    rejects_statically(
        "join-key-mismatch.tes",
        &[
            "join.tes:line 6:",
            "Type 'key' from argument 1.0 is Int, but argument 2.0 has String",
        ],
    );
    rejects_statically(
        "join-structural-key-mismatch.tes",
        &[
            "join.tes:line 6:",
            "Type 'key' from argument 1.0 is ⟨order: Int⟩, but argument 2.0 has ⟨receipt: Int⟩",
        ],
    );
}

#[test]
fn phantom_state_rejects_committing_the_result_but_does_not_consume_the_input() {
    assert_eq!(
        run("protocol-value.tes", "7 false").unwrap(),
        "⟨result: Ok(7)⟩"
    );
    cli(&["check", "protocol-value.tes", "--no-lean"], "").unwrap();
    let error = run("protocol-value.tes", "7 true").unwrap_err();
    assert!(
        error.contains("entry returned Err(\"transaction already committed\")"),
        "{error}"
    );
    assert_eq!(run("protocol-typed.tes", "7").unwrap(), "⟨result: 7⟩");
    rejects_statically(
        "protocol-state-mismatch.tes",
        &[
            "protocol-state-mismatch.tes:line 3:",
            "expected Transaction[Open@",
            "got Transaction[Committed@",
        ],
    );
    assert_eq!(run("protocol-reuse.tes", "7").unwrap(), "⟨result: (7, 7)⟩");
}
