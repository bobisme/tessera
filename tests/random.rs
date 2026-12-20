use serde_json::{Value, json};
use std::io::Write;
use std::process::{Command, Output, Stdio};
use tessera::random::{Distribution, Error, Key, Label, element_count, row_major_index};

const UNIFORM: Distribution = Distribution::UniformI64 {
    lower: -10,
    upper: 20,
};

#[test]
fn v1_typed_paths_and_counter_words() {
    let root = Key::new(123);
    let batch = root.derive(Label::Text("batch".into()));
    // Expected values produced independently with b3sum and a Python
    // implementation of the Philox reference round and integer transform.
    let cases = [
        (batch.derive(Label::Int(1)), [16, 7, 19, 11]),
        (batch.derive(Label::Text("1".into())), [-7, 8, 8, 8]),
        (root.derive(Label::Text("batch1".into())), [18, -3, 3, 12]),
        (
            root.derive(Label::Text("λ".into())).derive(Label::Int(-2)),
            [2, -6, -2, -2],
        ),
    ];
    for (key, expected) in cases {
        let prepared = key.prepare(UNIFORM).unwrap();
        assert_eq!(
            [0, 1, 1 << 32, u64::MAX].map(|index| prepared.at(index).unwrap()),
            expected
        );
    }
    assert_eq!(batch.split(0).unwrap().count(), 0);
    assert_eq!(
        batch.split(2).unwrap().nth(1),
        Some(batch.derive(Label::Int(1)))
    );
    assert_eq!(
        batch.split(i64::MAX as u64 + 2).err(),
        Some(Error::SplitCount)
    );
    assert!(batch.split(i64::MAX as u64 + 1).is_ok());
}

#[test]
fn v1_retries_are_local_to_an_element() {
    let key = Key::new(123)
        .derive(Label::Text("batch".into()))
        .derive(Label::Int(1));
    let samples = key
        .prepare(Distribution::UniformI64 {
            lower: i64::MIN,
            upper: 1,
        })
        .unwrap();
    // Independently computed retry numbers for elements 0..6: 0, 3, 3, 7, 1, 2.
    let expected = [
        -3075668417221653602,
        -155192957642792050,
        -3139203364749902225,
        -1717482247139084393,
        -6476524951017550265,
        -2005652325555257836,
    ];
    for index in [3, 0, 5, 1, 4, 2, 3] {
        assert_eq!(samples.at(index).unwrap(), expected[index as usize]);
    }
    let widest = Key::new(123)
        .prepare(Distribution::UniformI64 {
            lower: i64::MIN,
            upper: i64::MAX,
        })
        .unwrap();
    assert_eq!(widest.at(0), Ok(-7789050024759255764));
    assert_eq!(widest.at(u64::MAX), Ok(-4492241688069134414));
}

#[test]
fn row_major_index_checks_shape_and_coordinates() {
    assert_eq!(row_major_index(&[2, 3, 4], &[1, 0, 3]), Ok(15));
    assert_eq!(row_major_index(&[], &[]), Ok(0));
    assert_eq!(element_count(&[u64::MAX, 2, 0]), Ok(0));
    assert_eq!(
        row_major_index(&[u64::MAX, 2, 0], &[0, 0, 0]),
        Err(Error::CoordinateBounds {
            axis: 2,
            index: 0,
            extent: 0
        }),
    );
    assert_eq!(
        row_major_index(&[u64::MAX, 2], &[0, 0]),
        Err(Error::ShapeOverflow)
    );
    assert_eq!(
        row_major_index(&[3], &[3]),
        Err(Error::CoordinateBounds {
            axis: 0,
            index: 3,
            extent: 3
        })
    );
    assert_eq!(
        row_major_index(&[3], &[]),
        Err(Error::CoordinateRank {
            expected: 1,
            actual: 0
        })
    );
    assert_eq!(
        row_major_index(&[u64::MAX], &[u64::MAX - 1]),
        Ok(u64::MAX - 1)
    );
}

fn cli(args: &[&str], input: Option<&Value>) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_tessera"));
    command
        .arg("random")
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if input.is_some() {
        command.stdin(Stdio::piped());
    }
    let mut child = command.spawn().unwrap();
    if let Some(input) = input {
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.to_string().as_bytes())
            .unwrap();
    }
    child.wait_with_output().unwrap()
}

fn response(output: &Output) -> Value {
    assert!(
        output.status.success(),
        "{:?}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn random_cli_v1_round_trip_and_reuse_warning() {
    let root = response(&cli(&["key", "123"], None));
    assert_eq!(
        root,
        json!({"generator":"philox4x32-10/1","seed":123,"path":[]})
    );
    let batch = response(&cli(&["derive", "-", r#"{"text":"batch"}"#], Some(&root)));
    let children = response(&cli(&["split", "-", "2"], Some(&batch)));
    let key = response(&cli(&["derive", "-", r#"{"int":1}"#], Some(&batch)));
    assert_eq!(children[1], key);

    let whole = json!({
        "key": key, "distribution": UNIFORM, "shape": [2, 3]
    });
    let point = json!({
        "key": key, "distribution": UNIFORM, "shape": [6], "coordinate": [5]
    });
    let other_point = json!({
        "key": key, "distribution": UNIFORM, "shape": [2, 3], "coordinate": [1, 1]
    });
    let empty = json!({
        "key": key, "distribution": UNIFORM, "shape": [0]
    });
    let output = cli(
        &["draw", "-"],
        Some(&json!([point, other_point, empty, whole, point])),
    );
    assert_eq!(
        response(&output),
        json!([[-7], [2], [], [16, 7, -6, -7, 2, -7], [-7]])
    );
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert_eq!(stderr.matches("reuses a random key").count(), 2);
    assert!(stderr.contains("request 4"));
    assert!(stderr.contains("request 5"));
}

#[test]
fn random_cli_rejects_unsupported_versions_and_invalid_bounds() {
    let key = serde_json::to_value(Key::new(123)).unwrap();
    let valid = json!({"key": key, "distribution": UNIFORM, "shape": []});
    let mut invalid = valid.clone();
    for (field, value, diagnostic) in [
        (
            "/key/generator",
            json!("philox4x32-10/2"),
            "unknown variant",
        ),
        (
            "/distribution/version",
            json!("uniform-i64/2"),
            "unknown variant",
        ),
        ("/distribution/lower", json!(20), "lower < upper"),
        ("/shape", json!([u64::MAX, 2]), "element count exceeds u64"),
        ("/shape", json!([1_000_001]), "exceeds 1000000 samples"),
    ] {
        *invalid.pointer_mut(field).unwrap() = value;
        let output = cli(&["draw", "-"], Some(&json!([valid, invalid])));
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        assert!(String::from_utf8_lossy(&output.stderr).contains(diagnostic));
        invalid.clone_from(&valid);
    }
}
