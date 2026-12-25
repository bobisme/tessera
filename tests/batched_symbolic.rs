use serde_json::{Value, json};
use std::{
    io::Write,
    path::Path,
    process::{Command, Output, Stdio},
};
use tessera::FailureClass;

include!("support/typed.rs");

const BATCHED: &str = include_str!("../examples/batched-symbolic.tes");
const MODEL: &str = "v=5,d=3,f=7";
const CASES: [(usize, usize); 4] = [(1, 1), (1, 5), (2, 3), (3, 5)];

fn parameter_count(context: usize, vocabulary: usize) -> usize {
    // Token and position embeddings, 32 head matrices, four feed-forward
    // matrices, and the final projection.
    vocabulary * 3 + context * 3 + 32 * 3 * 32 + 4 * 3 * 7 + 3 * vocabulary
}

fn inputs(batch: usize, context: usize) -> Vec<f32> {
    let tokens = batch * context;
    let mut data = (0..tokens)
        .map(|i| ((i * 7 + i / context) % 5) as f32)
        .collect::<Vec<_>>();
    data.extend((0..tokens).map(|i| ((i * 3 + 1 + i / context) % 5) as f32));
    data.extend((0..tokens).map(|i| (i % context) as f32));
    data.extend(weights(context, 5));
    data
}

fn weights(context: usize, vocabulary: usize) -> impl Iterator<Item = f32> {
    (0..parameter_count(context, vocabulary)).map(|i| ((i * 37 + 7) % 53) as f32 / 200. - 0.13)
}

fn numbers(text: &str) -> Vec<f64> {
    text.split(['[', ']', ',', ' ', '⟩'])
        .filter_map(|word| word.parse().ok())
        .collect()
}

fn outputs(result: &Value) -> Vec<f64> {
    result["fields"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|field| {
            field[1]
                .as_array()
                .unwrap()
                .iter()
                .flat_map(|row| row.as_array().unwrap().iter().map(|v| v.as_f64().unwrap()))
        })
        .collect()
}

fn trace(result: &Value, operation: &str) -> Vec<Vec<f64>> {
    result["trace"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|slot| slot["expression"] == operation)
        .map(|slot| numbers(slot["value"].as_str().unwrap()))
        .collect()
}

fn close(actual: &[f64], expected: &[f64], tolerance: f64) {
    assert_eq!(actual.len(), expected.len());
    for (i, (a, b)) in actual.iter().zip(expected).enumerate() {
        assert!(
            (a - b).abs() <= tolerance * (1. + b.abs()),
            "{i}: {a} vs {b}"
        );
    }
}

#[test]
fn symbolic_batch_matches_independent_rank_two_sequences() {
    for (batch, context) in CASES {
        match_independent_rows(batch, context, 5, &inputs(batch, context));
    }
}

#[test]
fn shakespeare_python_windows_match_independent_rank_two_sequences() {
    let fixture: Value =
        serde_json::from_str(include_str!("fixtures/shakespeare-python.json")).unwrap();
    let windows: Vec<Vec<u8>> = serde_json::from_value(fixture["windows"].clone()).unwrap();
    assert_eq!(windows.len(), 4);
    assert!(windows.iter().all(|window| window.len() == 65));
    let mut data = Vec::new();
    for shift in 0..=1 {
        data.extend(
            windows
                .iter()
                .flat_map(|window| window[shift..shift + 64].iter().copied().map(f32::from)),
        );
    }
    data.extend((0..4).flat_map(|_| (0..64).map(|position| position as f32)));
    data.extend(weights(64, 65));
    match_independent_rows(4, 64, 65, &data);
}

fn match_independent_rows(batch: usize, context: usize, vocabulary: usize, data: &[f32]) {
    let batched = parse_typed(BATCHED).unwrap();
    let unbatched = parse_typed(
        &BATCHED
            .replace("batch*context", "context")
            .replace("[batch,context,32]", "[context,32]"),
    )
    .unwrap();
    let model = format!("v={vocabulary},d=3,f=7");
    let dims = format!("batch={batch},context={context},{model}");
    let reference = batched.run_array_json(&json!(data), &dims, true).unwrap();
    let fast = batched.run_array_json(&json!(data), &dims, false).unwrap();
    assert_eq!(fast["fields"], reference["fields"]);
    assert_eq!(reference["fields"].as_array().unwrap().len(), 39);
    let transposes = trace(&reference, "swapAxes");
    let probabilities = trace(&reference, "causalSoftmax");
    assert_eq!(transposes.len(), 8);
    assert_eq!(probabilities.len(), 8);
    let mut gradient_sum = vec![0.; parameter_count(context, vocabulary)];
    let tokens = batch * context;
    for sequence in 0..batch {
        let mut separate = vec![];
        for offset in [0, tokens, 2 * tokens] {
            let start = offset + sequence * context;
            separate.extend_from_slice(&data[start..start + context]);
        }
        separate.extend_from_slice(&data[3 * tokens..]);
        let expected = unbatched
            .run_array_json(
                &json!(separate),
                &format!("context={context},{model}"),
                true,
            )
            .unwrap();
        for (head, matrix) in trace(&expected, "swapAxes").iter().enumerate() {
            let start = sequence * 32 * context;
            assert_eq!(&transposes[head][start..start + 32 * context], matrix);
        }
        for (head, matrix) in trace(&expected, "causalSoftmax").iter().enumerate() {
            let start = sequence * context * context;
            let actual = &probabilities[head][start..start + context * context];
            assert_eq!(actual, matrix);
            for (row, values) in actual.chunks_exact(context).enumerate() {
                assert!(values[..=row].iter().all(|p| *p > 0.));
                assert!(values[row + 1..].iter().all(|p| *p == 0.));
            }
        }
        for (sum, gradient) in gradient_sum.iter_mut().zip(outputs(&expected)) {
            *sum += gradient;
        }
    }
    close(&outputs(&reference), &gradient_sum, 1e-5);
    assert!(gradient_sum.iter().any(|g| g.abs() > 1e-3));
}

fn build(target: &str, executable: &Path) {
    let result = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .args([
            "build",
            "--backend",
            "rust",
            "examples/batched-symbolic.tes",
            "--target",
            target,
            "-o",
        ])
        .arg(executable)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
}

fn execute(executable: &Path, data: &[f32], dims: &str) -> Output {
    let mut child = Command::new(executable)
        .args(["--dims", dims])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let text = data
        .iter()
        .map(f32::to_string)
        .collect::<Vec<_>>()
        .join(" ");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(text.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

#[test]
fn standalone_cpu_matches_reference_and_rejects_invalid_shapes_and_allocations() {
    let dir = tempfile::tempdir().unwrap();
    let executable = dir.path().join("batched");
    build("cpu", &executable);
    let source = parse_typed(BATCHED).unwrap();
    for (batch, context) in CASES {
        let data = inputs(batch, context);
        // The executable infers batch from the flat token count.
        let dims = format!("context={context},{MODEL}");
        let expected = source.inspect_f32(&data, &dims).unwrap();
        let result = execute(&executable, &data, &dims);
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert_eq!(
            String::from_utf8(result.stdout).unwrap().trim(),
            expected.lines().last().unwrap()
        );
    }
    for (data, dims, class, message) in [
        (
            inputs(2, 3),
            format!("batch=3,context=3,{MODEL}"),
            FailureClass::Precondition,
            "elements, got",
        ),
        (
            vec![],
            format!("batch=16777216,context=2,{MODEL}"),
            FailureClass::ResourceLimit,
            "element limit",
        ),
        (
            inputs(1, 4097),
            format!("batch=1,context=4097,{MODEL}"),
            FailureClass::ResourceLimit,
            "element limit",
        ),
    ] {
        for reference in [false, true] {
            let failure = source
                .run_array_json(&json!(data), &dims, reference)
                .unwrap_err();
            assert_eq!(failure.class, class);
            assert!(failure.to_string().contains(message), "{failure}");
            if dims.contains("4097") {
                assert_eq!(failure.operation.as_deref(), Some("matmul"));
            }
        }
        let result = execute(&executable, &data, &dims);
        assert!(!result.status.success());
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert!(stderr.contains(message), "{stderr}");
    }
}

#[test]
#[ignore = "requires NVIDIA driver and sm_70 or later"]
fn standalone_cuda_tree_matches_cpu() {
    let dir = tempfile::tempdir().unwrap();
    let executable = dir.path().join("batched-cuda");
    build("cuda-tree", &executable);
    let source = parse_typed(BATCHED).unwrap();
    for (batch, context) in CASES {
        let data = inputs(batch, context);
        let dims = format!("context={context},{MODEL}");
        let expected = source.run_f32(&data, &dims).unwrap();
        let result = execute(&executable, &data, &dims);
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        close(
            &numbers(&String::from_utf8(result.stdout).unwrap()),
            &numbers(&expected),
            3e-4,
        );
    }
}
