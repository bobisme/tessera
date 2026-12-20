use serde_json::{Value, json};
use std::io::Write;
use std::process::{Command, Output, Stdio};
use tessera::random::{
    Distribution, Error, FloatDistribution, Key, Label, WindowCursor, element_count,
    row_major_index,
};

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
fn system_seed_cli_emits_a_replayable_numerical_key() {
    let key = response(&cli(&["system-seed"], None));
    let seed = key["seed"].as_u64().unwrap().to_string();
    assert_eq!(key, response(&cli(&["key", &seed], None)));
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

#[test]
fn unit_f64_v1_uses_the_high_53_bits_and_its_own_stream() {
    let key = Key::new(123)
        .derive(Label::Text("batch".into()))
        .derive(Label::Int(1));
    let draw = key.prepare_float(FloatDistribution::UniformF64);
    // Frozen independently with the Philox reference round and exact scaling.
    assert_eq!(
        [0, 1, 1 << 32, u64::MAX].map(|index| draw.at(index).to_bits()),
        [
            0x3fdc_56bb_463c_abc2,
            0x3f82_1015_a304_f040,
            0x3fd1_b25f_88ce_a16e,
            0x3fde_e620_76cb_bdd2,
        ]
    );
    let float = json!({"version":"uniform-f64/1"});
    let requests = json!([
        {"key":key,"distribution":float,"shape":[2]},
        {"key":key,"distribution":UNIFORM,"shape":[]},
        {"key":key,"distribution":float,"shape":[u64::MAX,2,0]},
        {"key":key,"distribution":float,"shape":[2],"coordinate":[1]}
    ]);
    let output = cli(&["draw", "-"], Some(&requests));
    let result = response(&output);
    assert_eq!(result[0][0], json!(draw.at(0)));
    assert_eq!(result[1], json!([16]));
    assert_eq!(result[2], json!([]));
    assert_eq!(result[0][1], result[3][0]);
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert_eq!(stderr.matches("reuses a random key").count(), 1);
    assert!(stderr.contains("request 4"));
}

fn window_request() -> Value {
    serde_json::from_str(include_str!("fixtures/random-windows.json")).unwrap()
}

#[test]
fn window_offsets_survive_worker_reordering_and_absolute_step_restore() {
    let mut request = window_request();
    let whole = response(&cli(&["window-next", "-"], Some(&request)));
    assert_eq!(whole["cursor"]["next_step"], 20);
    assert_eq!(whole["rows"], json!([0, 1, 2, 3]));
    // Frozen independently with the existing integer transform.
    assert_eq!(
        whole["offsets"],
        json!([[22, 30, 13, 26], [12, 13, 18, 22], [0, 6, 5, 6]])
    );

    let reordered = json!({
        "sampler": request["cursor"]["sampler"],
        "positions": [
            {"step":17,"row":2}, {"step":19,"row":3}, {"step":17,"row":0},
            {"step":18,"row":1}, {"step":17,"row":2}
        ]
    });
    let offsets = response(&cli(&["windows", "-"], Some(&reordered)));
    assert_eq!(offsets, json!([13, 6, 22, 13, 13]));

    request["steps"] = json!(1);
    let first = response(&cli(&["window-next", "-"], Some(&request)));
    request["cursor"] = first["cursor"].clone();
    request["steps"] = json!(2);
    let resumed = response(&cli(&["window-next", "-"], Some(&request)));
    assert_eq!(first["offsets"][0], whole["offsets"][0]);
    assert_eq!(
        resumed["offsets"],
        json!(&whole["offsets"].as_array().unwrap()[1..])
    );
    assert_eq!(resumed["cursor"], whole["cursor"]);

    request["rows"] = json!([]);
    let no_rows = response(&cli(&["window-next", "-"], Some(&request)));
    assert_eq!(no_rows["offsets"], json!([[], []]));
    assert_eq!(no_rows["cursor"], whole["cursor"]);
    request["steps"] = json!(0);
    let no_steps = response(&cli(&["window-next", "-"], Some(&request)));
    assert_eq!(no_steps["offsets"], json!([]));
    assert_eq!(no_steps["cursor"], request["cursor"]);
}

#[test]
fn window_restore_rejects_unknown_versions_and_checks_label_boundaries() {
    let mut request = window_request();
    for (pointer, value, message) in [
        (
            "/cursor/sampler/version",
            json!("windows/2"),
            "unknown variant",
        ),
        (
            "/cursor/sampler/key/generator",
            json!("philox4x32-10/2"),
            "unknown variant",
        ),
        (
            "/cursor/sampler/window_len",
            json!(101),
            "1 <= window_len <= corpus_len",
        ),
        (
            "/cursor/sampler/window_len",
            json!(0),
            "1 <= window_len <= corpus_len",
        ),
        (
            "/cursor/sampler/corpus_len",
            json!(u64::MAX),
            "window starts exceeds",
        ),
        ("/cursor/next_step", json!(i64::MAX), "window steps exceed"),
        ("/rows/0", json!(i64::MAX as u64 + 1), "window row exceeds"),
        (
            "/steps",
            json!(1_000_001),
            "exceeds 1000000 steps or windows",
        ),
    ] {
        *request.pointer_mut(pointer).unwrap() = value;
        let failed = cli(&["window-next", "-"], Some(&request));
        assert!(!failed.status.success());
        assert!(failed.stdout.is_empty());
        assert!(String::from_utf8_lossy(&failed.stderr).contains(message));
        request = window_request();
    }

    let mut cursor: WindowCursor = serde_json::from_value(request["cursor"].clone()).unwrap();
    cursor.next_step = i64::MAX as u64;
    let (interval, exhausted) = cursor.advance(1).unwrap();
    assert_eq!(interval, i64::MAX as u64..i64::MAX as u64 + 1);
    assert_eq!(exhausted.next_step, i64::MAX as u64 + 1);
    assert_eq!(exhausted.advance(1), Err(Error::WindowStep));
    assert!(exhausted.advance(0).unwrap().0.is_empty());

    request["cursor"]["sampler"]["corpus_len"] = json!(65);
    let only_window = response(&cli(&["window-next", "-"], Some(&request)));
    assert_eq!(
        only_window["offsets"],
        json!([[0, 0, 0, 0], [0, 0, 0, 0], [0, 0, 0, 0]])
    );
}
