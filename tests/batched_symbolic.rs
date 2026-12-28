#[path = "support/builds.rs"]
mod builds;

use serde_json::{Value, json};
use std::{
    io::Write,
    path::Path,
    process::{Command, Output, Stdio},
};
use tessera::FailureClass;

include!("support/typed.rs");

const BATCHED: &str = include_str!("fixtures/attention/batched-symbolic.tes");
const MODEL: &str = "v=5,d=3,f=7";
const CASES: [(usize, usize); 4] = [(1, 1), (1, 5), (2, 3), (3, 5)];

fn parameter_count(vocabulary: usize) -> usize {
    // 32 head matrices, four feed-forward matrices, and the final projection.
    32 * 3 * 32 + 4 * 3 * 7 + 3 * vocabulary
}

fn inputs(batch: usize, context: usize) -> Vec<f32> {
    let rows = (0..batch * context * 3).map(|i| ((i * 29 + 5) % 47) as f32 / 40. - 0.5);
    rows.chain(weights(5)).collect()
}

fn weights(vocabulary: usize) -> impl Iterator<Item = f32> {
    (0..parameter_count(vocabulary)).map(|i| ((i * 37 + 7) % 53) as f32 / 200. - 0.13)
}

fn numbers(text: &str) -> Vec<f64> {
    text.split(['[', ']', ',', ' ', '⟩'])
        .filter_map(|word| word.parse().ok())
        .collect()
}

fn logits(result: &Value) -> Vec<f64> {
    let fields = result["fields"].as_array().unwrap();
    let field = fields.iter().find(|field| field[0] == "logits").unwrap();
    let rows = field[1].as_array().unwrap().iter();
    rows.flat_map(|row| row.as_array().unwrap().iter().map(|v| v.as_f64().unwrap()))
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

#[test]
fn symbolic_batch_matches_independent_rank_two_sequences() {
    for (batch, context) in CASES {
        match_independent_rows(batch, context, 5, &inputs(batch, context));
    }
}

#[test]
fn a_long_context_matches_independent_rank_two_sequences() {
    let rows = (0..4 * 64 * 3).map(|i| ((i * 31 + 3) % 61) as f32 / 50. - 0.6);
    let data: Vec<_> = rows.chain(weights(65)).collect();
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
    let transposes = trace(&reference, "swapAxes");
    let probabilities = trace(&reference, "causalSoftmax");
    assert_eq!(transposes.len(), 8);
    assert_eq!(probabilities.len(), 8);
    let mut separately = vec![];
    let cells = context * 3;
    for sequence in 0..batch {
        let mut separate = data[sequence * cells..][..cells].to_vec();
        separate.extend_from_slice(&data[batch * cells..]);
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
        separately.extend(logits(&expected));
    }
    let together = logits(&reference);
    assert_eq!(together, separately);
    assert!(together.iter().any(|x| x.abs() > 1e-3));
}

fn build(backend: &str, executable: &Path) {
    let result = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .args([
            "build",
            "--backend",
            backend,
            "tests/fixtures/attention/batched-symbolic.tes",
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
    for backend in builds::backends() {
        let dir = tempfile::tempdir().unwrap();
        let executable = dir.path().join("batched");
        build(backend, &executable);
        let source = parse_typed(BATCHED).unwrap();
        for (batch, context) in CASES {
            let data = inputs(batch, context);
            // The executable infers batch from the count of cells.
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
}
