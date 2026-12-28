//! `std.csv` against Python's csv module, for every way of dividing the input.
//! `tests/fixtures/csv.py` regenerates the expected rows.

#[path = "support/builds.rs"]
mod builds;

use serde_json::{Value, json};
use std::{
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

const ROOT: &str = env!("CARGO_MANIFEST_DIR");

struct Limits {
    field: i64,
    row: i64,
    total: i64,
}

const ROOMY: Limits = Limits {
    field: 1000,
    row: 1000,
    total: 1000,
};

fn case(input: &[u8], limits: &Limits, required: &[&str]) -> Value {
    json!({"field": limits.field, "row": limits.row, "total": limits.total,
           "required": required, "input": input,
           "offsets": (0..input.len()).collect::<Vec<_>>()})
}

/// The printed `(outcome, number of divisions that gave another outcome)` pairs.
fn read(cases: &[Value]) -> String {
    let mut run = Command::new(env!("CARGO_BIN_EXE_tessera"));
    run.arg("run")
        .arg(Path::new(ROOT).join("tests/fixtures/csv-cases.tes"))
        .arg("-");
    read_with(run, cases)
}

fn read_with(mut command: Command, cases: &[Value]) -> String {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let input = json!([cases]).to_string();
    let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = String::from_utf8(output.stdout).unwrap();
    let text = text.trim().strip_prefix("⟨result: [").unwrap();
    text.strip_suffix("]⟩").unwrap().to_owned()
}

fn list(items: impl Iterator<Item = String>) -> String {
    format!("[{}]", items.collect::<Vec<_>>().join(", "))
}

fn reference() -> Value {
    let file = Path::new(ROOT).join("tests/fixtures/csv.json");
    serde_json::from_str(&std::fs::read_to_string(file).unwrap()).unwrap()
}

#[test]
fn rows_match_python_however_the_input_is_divided() {
    let reference = reference();
    let accepted = reference["accepted"].as_array().unwrap();
    assert!(accepted.len() > 150);
    for group in accepted.chunks(50) {
        let cases: Vec<Value> = group
            .iter()
            .map(|pair| case(pair[0].as_str().unwrap().as_bytes(), &ROOMY, &[]))
            .collect();
        let expected: Vec<String> = group
            .iter()
            .map(|pair| {
                let rows = pair[1].as_array().unwrap().iter();
                let rows =
                    rows.map(|row| list(row.as_array().unwrap().iter().map(Value::to_string)));
                format!("(Ok({}), 0)", list(rows))
            })
            .collect();
        assert_eq!(read(&cases), expected.join(", "));
    }
}

#[test]
fn malformed_input_fails_alike_however_it_is_divided() {
    let reference = reference();
    let rejected = reference["rejected"].as_array().unwrap();
    assert!(rejected.len() > 100);
    for group in rejected.chunks(50) {
        let cases: Vec<Value> = group
            .iter()
            .map(|text| case(text.as_str().unwrap().as_bytes(), &ROOMY, &[]))
            .collect();
        let found = read(&cases);
        assert_eq!(found.matches("(Err(⟨row: ").count(), group.len(), "{found}");
        assert_eq!(found.matches("⟩), 0)").count(), group.len(), "{found}");
    }
}

/// Row, column, byte offset and code, as printed.
type Failure = (usize, Option<&'static str>, usize, &'static str);

#[test]
fn errors_name_the_row_column_and_byte() {
    let field = Limits { field: 3, ..ROOMY };
    let row = Limits { row: 5, ..ROOMY };
    let total = Limits { total: 6, ..ROOMY };
    let negative = Limits { row: -1, ..ROOMY };
    let cases: &[(&[u8], &Limits, &[&str], Failure)] = &[
        // Input that ended too early.
        (b"", &ROOMY, &[], (0, None, 0, "MissingHeader()")),
        (b"a\n\"x\ny", &ROOMY, &[], (1, None, 6, "UnfinishedQuote()")),
        (
            b"a\nx\xc3",
            &ROOMY,
            &[],
            (1, None, 3, "UnfinishedCharacter()"),
        ),
        // Malformed input.
        (b"a\nx\xffy\n", &ROOMY, &[], (1, None, 3, "InvalidUtf8()")),
        (
            b"a,b\n1,2\"\n",
            &ROOMY,
            &[],
            (1, Some("b"), 7, "QuoteInField()"),
        ),
        (
            b"a,b\n\"1\"2,3\n",
            &ROOMY,
            &[],
            (1, Some("a"), 7, "TextAfterQuote()"),
        ),
        (
            b"a,b\n1,2\n3\n",
            &ROOMY,
            &[],
            (2, None, 8, "FieldCount(⟨expected: 2 ∥ actual: 1⟩)"),
        ),
        (
            b"a,b,a\n",
            &ROOMY,
            &[],
            (0, Some("a"), 0, "DuplicateColumn()"),
        ),
        (
            b"a,b\n",
            &ROOMY,
            &["b", "c"],
            (0, Some("c"), 0, "MissingColumn()"),
        ),
        // Limits. Input of exactly the limit is accepted, in the next test.
        (
            b"a,b\n1,2345\n",
            &field,
            &[],
            (1, Some("b"), 6, "FieldTooLong()"),
        ),
        (b"a\n123456\n", &row, &[], (1, None, 7, "RowTooLong()")),
        (b"a\n1\n2\n3\n", &total, &[], (3, None, 6, "InputTooLong()")),
        (b"a\n", &negative, &[], (0, None, 0, "InvalidLimits()")),
        // The earliest problem wins, even over one found while decoding.
        (
            b"a\n\"1\"2\n\xff",
            &ROOMY,
            &[],
            (1, Some("a"), 5, "TextAfterQuote()"),
        ),
        (
            b"a\nreject\n\xff",
            &ROOMY,
            &[],
            (1, Some("a"), 2, "InvalidField(\"rejected\")"),
        ),
        // Not the first row of its block.
        (
            b"a,b\n1,2\n3,4\nreject,5\n6,7\n",
            &ROOMY,
            &[],
            (3, Some("a"), 12, "InvalidField(\"rejected\")"),
        ),
    ];
    for (input, limits, required, (row, column, byte, code)) in cases {
        let column = column.map_or("None".into(), |name| format!("Some({name:?})"));
        assert_eq!(
            read(&[case(input, limits, required)]),
            format!(
                "(Err(⟨row: {row} ∥ column: {column} ∥ byteOffset: {byte} ∥ code: {code}⟩), 0)"
            )
        );
    }
}

#[test]
fn accepts_input_exactly_at_the_limits_and_a_byte_order_mark() {
    let field = Limits { field: 3, ..ROOMY };
    let row = Limits { row: 5, ..ROOMY };
    let total = Limits { total: 6, ..ROOMY };
    let found = read(&[
        case(b"a,b\n1,234\n", &field, &[]),
        case(b"a\n12345\n", &row, &[]),
        case(b"a\n1\n2\n", &total, &[]),
        case(b"\xef\xbb\xbf\"a\",b\r\n1,2", &ROOMY, &["a"]),
    ]);
    assert_eq!(
        found,
        r#"(Ok([["1", "234"]]), 0), (Ok([["12345"]]), 0), (Ok([["1"], ["2"]]), 0), (Ok([["1", "2"]]), 0)"#
    );
}

/// These rows are split at `","`, which can also be inside a field.
#[test]
fn rows_of_quoted_fields_keep_the_quotes_and_commas_inside_them() {
    let found = read(&[
        case(b"x,y,z\n\"a\",\"\",\"b, c\"\n", &ROOMY, &[]),
        case(b"x,y\n\"a\"\",\"\"b\",\"c\"\n", &ROOMY, &[]),
        case(b"x,y\n\"x\"\",\",\"y\"\n", &ROOMY, &[]),
        case(b"x,y\n\"\"\"\",\"\"\"\"\"\"\"\"\n", &ROOMY, &[]),
        case(b"x,y,z\n\"a\",b,\"c\"\n", &ROOMY, &[]),
    ]);
    assert_eq!(
        found,
        r#"(Ok([["a", "", "b, c"]]), 0), (Ok([["a\",\"b", "c"]]), 0), (Ok([["x\",", "y"]]), 0), (Ok([["\"", "\"\"\""]]), 0), (Ok([["a", "b", "c"]]), 0)"#
    );
}

#[test]
fn example_totals_a_column_and_reports_bad_values() {
    let run = |table: &str| {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("runs.csv"), table).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_tessera"))
            .arg("run")
            .arg(Path::new(ROOT).join("examples/csv-totals.tes"))
            .arg(format!("--fs-root={}", dir.path().display()))
            .arg("--read=runs.csv")
            .output()
            .unwrap();
        String::from_utf8([output.stdout, output.stderr].concat()).unwrap()
    };
    // Longer than one 64 KiB chunk.
    let table = format!("bench,ms\n{}", "\"sort, small\",1.5\n".repeat(5_000));
    let total = run(&table);
    assert!(total.contains("⟨rows: 5000 ∥ ms: 7500⟩"), "{total}");
    let bad = run("bench,ms\nsort,1.5\nsort,fast\n");
    assert!(
        bad.contains("row: 2 ∥ column: Some(\"ms\")") && bad.contains("expected a number"),
        "{bad}"
    );
}

#[test]
fn native_builds_read_the_same_rows_and_errors() {
    let dir = tempfile::tempdir().unwrap();
    let binaries = builds::backends().into_iter().map(|backend| {
        let binary = dir.path().join(backend);
        let built = Command::new(env!("CARGO_BIN_EXE_tessera"))
            .args(["build", "--backend", backend])
            .arg(Path::new(ROOT).join("tests/fixtures/csv-cases.tes"))
            .arg("-o")
            .arg(&binary)
            .output()
            .unwrap();
        assert!(
            built.status.success(),
            "{}",
            String::from_utf8_lossy(&built.stderr)
        );
        binary
    });
    let binaries: Vec<_> = binaries.collect();
    let reference = reference();
    let accepted = reference["accepted"].as_array().unwrap().iter();
    let rejected = reference["rejected"].as_array().unwrap().iter();
    let small = Limits {
        field: 3,
        row: 7,
        total: 20,
    };
    let mut cases: Vec<Value> = accepted
        .map(|pair| &pair[0])
        .chain(rejected)
        .map(|text| text.as_str().unwrap().as_bytes())
        .flat_map(|input| [case(input, &ROOMY, &[]), case(input, &small, &["a"])])
        .collect();
    // Invalid and unfinished UTF-8 at every position.
    for bad in [&b"\xff"[..], b"\xc3", b"\xf0\x9f\x98"] {
        for at in 0..=5 {
            let mut input = b"a\n1\n2".to_vec();
            input.splice(at..at, bad.iter().copied());
            cases.push(case(&input, &ROOMY, &[]));
        }
    }
    let expected = read(&cases);
    for binary in &binaries {
        assert_eq!(read_with(Command::new(binary), &cases), expected);
    }
}
