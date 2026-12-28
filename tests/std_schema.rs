#[path = "support/builds.rs"]
mod builds;

use serde_json::json;
use std::{
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

const CLI: &str = env!("CARGO_BIN_EXE_tessera");
const OLD: &str = include_str!("fixtures/codec_record_v3.json");
const LOGICAL: &str = r#"{"point":[2.5,null],"first":{"note":"hello","active":true},"last":-7}"#;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

fn run(mut command: Command, input: &str) -> Output {
    let mut child = command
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
    String::from_utf8(output.stdout).unwrap().trim_end().into()
}

fn build(backend: &str, source: &Path, executable: &Path) {
    success(
        Command::new(CLI)
            .args(["build", "--backend", backend, "--target", "cpu"])
            .arg(source)
            .arg("-o")
            .arg(executable)
            .output()
            .unwrap(),
    );
}

#[test]
fn versioned_ingestion_and_migration_match_standalone_cpu() {
    for backend in builds::backends() {
        let source = fixture("versioned-schema.tes");
        let isolated = tempfile::tempdir().unwrap();
        let executable = isolated.path().join("ingest");
        build(backend, &source, &executable);
        let parity = |wire: &str, logical: &str| {
            let mut interpreter = Command::new(CLI);
            interpreter.arg("run").arg(&source).arg("-");
            let mut native = Command::new(&executable);
            native.env_clear().current_dir(isolated.path());
            let input = json!([wire, logical]).to_string();
            let expected = success(run(interpreter, &input));
            let actual = success(run(native, &input));
            assert_eq!(actual, expected);
            actual
        };

        let report = parity(OLD, LOGICAL);
        for expected in [
            "version: Ok(3)",
            &format!("logical: Ok({:?})", OLD.trim_end()),
            "roundTrip: Ok(true)",
            "oldRead: Ok(⟨last: -7",
            "direct: Err(\"expected codec version 4\")",
            "reordered: Err(\"expected field 'first' in declaration order\")",
            "migrated: Ok(⟨last: -7 ∥ first: ⟨active: true ∥ note: \"hello\"⟩ ∥ point: (2.5, ()) ∥ source: \"legacy\"⟩)",
            "same: ⟨oldVersion: 3 ∥ newVersion: 3 ∥ sameLayout: true ∥ directlyReadable: true⟩",
            "bumped: ⟨oldVersion: 3 ∥ newVersion: 4 ∥ sameLayout: true ∥ directlyReadable: false⟩",
            "changed: ⟨oldVersion: 3 ∥ newVersion: 4 ∥ sameLayout: false ∥ directlyReadable: false⟩",
            "colliding: ⟨oldVersion: 3 ∥ newVersion: 3 ∥ sameLayout: false ∥ directlyReadable: false⟩",
        ] {
            assert!(report.contains(expected), "{expected}\n{report}");
        }

        let relabeled = parity(&OLD.replacen("[3,", "[4,", 1), LOGICAL);
        assert!(
            relabeled.contains(r#"direct: Err("expected one wire entry per record field")"#)
                && relabeled.contains(r#"migrated: Err("expected codec version 3")"#),
            "{relabeled}"
        );

        for (wire, expected) in [
            (OLD.replace("-7", "0"), "schema predicate failed"),
            (OLD.replacen("[3,", "[99,", 1), "expected codec version 3"),
            (
                OLD.replace(r#"["last",-7],"#, ""),
                "expected one wire entry per record field",
            ),
            (
                OLD.replace(r#"["last",-7]"#, r#"["last","untrusted payload"]"#),
                "field 'last': expected Int",
            ),
            (format!("{OLD} null"), "invalid or oversized schema JSON"),
        ] {
            let report = parity(&wire, LOGICAL);
            assert!(
                report.contains(&format!("migrated: Err({expected:?})")),
                "{report}"
            );
            assert!(!report.contains("untrusted payload"), "{report}");
        }

        for (logical, expected) in [
            (
                LOGICAL.replace("\"last\":-7", "\"last\":0,\"last\":-7"),
                "invalid or oversized schema JSON",
            ),
            (
                LOGICAL.replace("\"last\":-7", "\"wrong\":-7"),
                "missing field 'last'",
            ),
            (
                LOGICAL.replace("\"last\":-7", "\"last\":-7,\"extra\":false"),
                "unexpected record fields",
            ),
            (
                LOGICAL.replace("\"last\":-7", "\"last\":9223372036854775808"),
                "field 'last': expected Int",
            ),
        ] {
            let report = parity(OLD, &logical);
            assert!(
                report.contains(&format!("logical: Err({expected:?})")),
                "{report}"
            );
            assert!(
                report.contains(&format!("roundTrip: Err({expected:?})")),
                "{report}"
            );
        }

        for spelling in [
            "-0.0",
            "1.0000000000000002",
            "5e-324",
            "1.7976931348623157e308",
        ] {
            let report = parity(OLD, &LOGICAL.replace("2.5", spelling));
            let wire = OLD.trim_end().replace("2.5", spelling);
            assert!(
                report.contains(&format!("logical: Ok({wire:?})")),
                "{spelling}: {report}"
            );
            assert!(
                report.contains("roundTrip: Ok(true)"),
                "{spelling}: {report}"
            );
        }

        let oversized = " ".repeat(8 * 1024 * 1024 + 1);
        let report = parity(&oversized, LOGICAL);
        assert!(
            report.contains(r#"migrated: Err("schema input exceeds 8 MiB")"#),
            "{report}"
        );

        let too_many_nodes = format!("[3,[{}null]]", "null,".repeat(65_536));
        let report = parity(&too_many_nodes, LOGICAL);
        assert!(
            report.contains(r#"version: Err("invalid or oversized schema JSON")"#),
            "{report}"
        );
    }
}

#[test]
fn nullary_schema_program_uses_an_empty_record_at_the_maximum_revision() {
    for backend in builds::backends() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("empty.tes");
        let executable = dir.path().join("empty");
        std::fs::write(
        &source,
        r#"use std.schema

pub type Empty ← ⟨⟩
  codec 4294967295

same(value: Empty) → Result Empty String ← Ok(value)

main() → ⟨wire: Result String String ∥ law: Result Bool String ∥ migration: Result String String⟩ ←
  revision ← Empty()
  ⟨wire: schema.print(revision, ⟨⟩) ∥ law: schema.roundTrip(revision, ⟨⟩) ∥ migration: schema.migrate(revision, revision, same, "[4294967295,[]]")⟩
"#,
    )
    .unwrap();
        build(backend, &source, &executable);
        let expected = "⟨wire: Ok(\"[4294967295,[]]\"), law: Ok(true), migration: Err(\"schema migration requires a newer revision\")⟩";
        assert_eq!(
            success(Command::new(CLI).arg("run").arg(&source).output().unwrap()),
            expected
        );
        assert_eq!(
            success(Command::new(executable).output().unwrap()),
            expected
        );
    }
}

#[test]
fn printing_a_record_with_the_wrong_schema_is_a_static_error() {
    let source = fixture("schema-layout-error.tes");
    let output = Command::new(CLI).arg("type").arg(source).output().unwrap();
    assert!(!output.status.success());
    let error = String::from_utf8(output.stderr).unwrap();
    assert!(
        error.contains("schema.print expects value of type"),
        "{error}"
    );
}
