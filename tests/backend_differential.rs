use std::{
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

use serde_json::Value;
use tessera::FailureClass;

const CLI: &str = env!("CARGO_BIN_EXE_tessera");
const SEEDS: [u64; 4] = [0, 1, 42, 0x9e3779b97f4a7c15];
const FLOAT_SUM: &str = "tests/fixtures/backends/sum-f32.tes";

#[derive(Clone, Copy, Debug)]
struct Failure {
    class: FailureClass,
    operation: &'static str,
}

const INVALID_ID: Failure = Failure {
    class: FailureClass::Bounds,
    operation: "embedding",
};
const ABS_AT_ZERO: Failure = Failure {
    class: FailureClass::Arithmetic,
    operation: "abs",
};
const SUM_OVERFLOW: Failure = Failure {
    class: FailureClass::Arithmetic,
    operation: "sum",
};
const MAP_OVERFLOW: Failure = Failure {
    class: FailureClass::Arithmetic,
    operation: "multiply",
};

enum TreeDifference {
    Cancellation,
    AvoidsOrderedOverflow,
}

struct Case {
    seed: u64,
    label: &'static str,
    dims: String,
    input: String,
    failure: Option<Failure>,
    tree_difference: Option<TreeDifference>,
}

impl Case {
    fn context(&self, source: &str, target: &str) -> String {
        format!(
            "{source} {target} {}: seed={} dims={} input={:?}",
            self.label, self.seed, self.dims, self.input,
        )
    }
}

struct Program {
    source: &'static str,
    cases: fn(u64) -> Vec<Case>,
    gpu: bool,
}

fn case(seed: u64, label: &'static str, dims: &str, input: impl ToString) -> Case {
    Case {
        seed,
        label,
        dims: dims.into(),
        input: input.to_string(),
        failure: None,
        tree_difference: None,
    }
}

fn rejected(mut case: Case, failure: Failure) -> Case {
    case.failure = Some(failure);
    case
}

fn samples(seed: u64, count: usize) -> Vec<i32> {
    // Stable ordinary test data, independent of library and host RNG versions.
    let mut state = seed;
    (0..count)
        .map(|_| {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
            ((state >> 32) % 101) as i32 - 50
        })
        .collect()
}

fn words<T: ToString>(values: impl IntoIterator<Item = T>) -> String {
    values
        .into_iter()
        .map(|x| x.to_string())
        .collect::<Vec<_>>()
        .join(" ")
}

fn helpers(seed: u64) -> Vec<Case> {
    vec![
        case(
            seed,
            "different extents",
            "n=2,m=3",
            words(samples(seed, 5)),
        ),
        case(
            seed,
            "empty first extent",
            "n=0,m=2",
            words(samples(seed, 2)),
        ),
        case(
            seed,
            "empty second extent",
            "n=2,m=0",
            words(samples(seed, 2)),
        ),
        case(seed, "both extents empty", "n=0,m=0", ""),
    ]
}

fn lookup(seed: u64) -> Vec<Case> {
    let table = words(samples(seed, 6));
    let id = seed % 3;
    let mut cases = vec![
        case(
            seed,
            "repeated ID",
            "v=3,d=2,t=2",
            format!("{table} {id} {id}"),
        ),
        case(seed, "no IDs", "v=3,d=2,t=0", &table),
        case(seed, "empty vocabulary with no IDs", "v=0,d=2,t=0", ""),
    ];
    for (label, input) in [
        ("negative ID", "-1"),
        ("upper-bound ID", "3"),
        ("fractional ID", "0.5"),
    ] {
        cases.push(rejected(
            case(seed, label, "v=3,d=2,t=1", format!("{table} {input}")),
            INVALID_ID,
        ));
    }
    cases.push(rejected(
        case(seed, "ID in an empty vocabulary", "v=0,d=2,t=1", 0),
        INVALID_ID,
    ));
    cases
}

fn gradient(seed: u64) -> Vec<Case> {
    let values = samples(seed, 7)
        .into_iter()
        .map(|x| if x >= 0 { x + 1 } else { x });
    vec![
        case(seed, "away from zero", "n=7", words(values)),
        case(seed, "empty gradient", "n=0", ""),
        rejected(case(seed, "abs at zero", "n=1", 0), ABS_AT_ZERO),
    ]
}

fn energy(seed: u64) -> Vec<Case> {
    let values = samples(seed, 257)
        .into_iter()
        .map(|x| f32::from(x as i16) / 251.);
    vec![
        case(seed, "cross-block F32 reduction", "n=257", words(values)),
        case(seed, "empty sum", "n=0", ""),
        rejected(case(seed, "F32 map overflow", "n=1", "3e38"), MAP_OVERFLOW),
    ]
}

fn float_sum(seed: u64) -> Vec<Case> {
    let mut cancellation = case(seed, "documented cancellation", "n=3", "1e20 -1e20 1");
    cancellation.tree_difference = Some(TreeDifference::Cancellation);
    let mut overflow = rejected(
        case(seed, "ordered overflow", "n=3", "3e38 3e38 -3e38"),
        SUM_OVERFLOW,
    );
    overflow.tree_difference = Some(TreeDifference::AvoidsOrderedOverflow);
    vec![cancellation, overflow]
}

fn int_sum(seed: u64) -> Vec<Case> {
    vec![
        case(seed, "small integers", "n=5", words(samples(seed, 5))),
        case(seed, "empty sum", "n=0", ""),
        rejected(
            case(seed, "i64 sum overflow", "n=2", format!("{} 1", i64::MAX)),
            SUM_OVERFLOW,
        ),
    ]
}

fn first_failure(seed: u64) -> Vec<Case> {
    vec![
        rejected(
            case(seed, "bad ID before overflow", "v=1,d=1,t=1", "3e38 -1"),
            INVALID_ID,
        ),
        rejected(
            case(seed, "overflow after valid ID", "v=1,d=1,t=1", "3e38 0"),
            MAP_OVERFLOW,
        ),
    ]
}

const PROGRAMS: [Program; 7] = [
    Program {
        source: "tests/fixtures/backends/repeated-helper.tes",
        cases: helpers,
        gpu: false,
    },
    Program {
        source: "tests/fixtures/backends/lookup.tes",
        cases: lookup,
        gpu: false,
    },
    Program {
        source: "tests/fixtures/backends/abs-gradient.tes",
        cases: gradient,
        gpu: true,
    },
    Program {
        source: "examples/energy.tes",
        cases: energy,
        gpu: true,
    },
    Program {
        source: FLOAT_SUM,
        cases: float_sum,
        gpu: true,
    },
    Program {
        source: "tests/fixtures/backends/sum-int.tes",
        cases: int_sum,
        gpu: false,
    },
    Program {
        source: "tests/fixtures/backends/first-failure.tes",
        cases: first_failure,
        gpu: false,
    },
];

fn build(source: &str, target: &str, work: &Path) -> Result<PathBuf, Output> {
    let path = work.join(target);
    let output = Command::new(CLI)
        .args(["build", source, "--json", "--target", target, "-o"])
        .arg(&path)
        .output()
        .unwrap();
    if output.status.success() {
        Ok(path)
    } else {
        Err(output)
    }
}

fn run(exe: &Path, command: &[&str], case: &Case) -> Output {
    let mut child = Command::new(exe)
        .args(command)
        .args(["--dims", &case.dims])
        .env_remove("TESSERA_GPU_TF32")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(case.input.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

fn failure_document(output: &Output) -> Value {
    serde_json::from_slice(&output.stderr).unwrap_or_else(|error| {
        panic!("missing structured Tessera diagnostic: {error}\n{output:?}")
    })
}

fn result<'a>(
    output: &'a Output,
    failure: Option<Failure>,
    context: &str,
    typed: bool,
) -> Option<&'a str> {
    let stdout = std::str::from_utf8(&output.stdout).unwrap().trim_end();
    match failure {
        None => {
            assert!(output.status.success(), "{context}: {output:?}");
            assert!(!stdout.is_empty(), "{context}: missing result");
            Some(stdout)
        }
        Some(failure) => {
            assert_eq!(output.status.code(), Some(1), "{context}: {output:?}");
            assert!(
                stdout.is_empty(),
                "{context}: unexpected partial result {stdout:?}"
            );
            if typed {
                let diagnostic = failure_document(output);
                assert_eq!(
                    diagnostic["class"],
                    failure.class.as_str(),
                    "{context}: {diagnostic}"
                );
                assert_eq!(
                    diagnostic["operation"], failure.operation,
                    "{context}: {diagnostic}"
                );
            }
            None
        }
    }
}

fn cases(program: &Program) -> impl Iterator<Item = Case> + '_ {
    let selected = std::env::var("TESSERA_DIFF_SEED").ok().map(|seed| {
        seed.parse::<u64>()
            .expect("TESSERA_DIFF_SEED must be a decimal u64")
    });
    // An explicit seed can replay any generated draw, not just the checked-in seeds.
    selected
        .map_or_else(|| SEEDS.to_vec(), |seed| vec![seed])
        .into_iter()
        .flat_map(program.cases)
}

#[test]
fn cpu_agrees_with_interpreter() {
    for program in &PROGRAMS {
        let work = tempfile::tempdir().unwrap();
        let cpu = build(program.source, "cpu", work.path()).unwrap();
        for case in cases(program) {
            let context = case.context(program.source, "cpu");
            let reference = run(
                Path::new(CLI),
                &["run", program.source, "-", "--json"],
                &case,
            );
            let native = run(&cpu, &["--json"], &case);
            assert_eq!(
                result(&native, case.failure, &context, true),
                result(&reference, case.failure, &context, true),
                "{context}",
            );
        }
    }
}

#[test]
fn native_views_preserve_sharing_and_typed_bounds_at_execution_boundaries() {
    let source = "f : Vec Int n × Vec Int m → ⟨a: Vec Int 2 ∥ b: Vec Int 2 ∥ checked: Vec Int 2⟩
window : Vec Int k → Vec Int 2
pin : Vec Int 2 → Vec Int 2
window(x) ← x → sliceAxis 0 1 3
pin(y) ← y
f(x,y) ←
  a ← window(x)
  b ← window(x) → compact
  checked ← pin(y)
  ⟨a: a ∥ b: b ∥ checked: checked⟩
";
    let program = tessera::composite::Program::parse(source).unwrap();
    assert!(program.explain().contains("CPU forward shares call"));
    let generated = program.rust().unwrap();
    assert_eq!(generated.matches(".slice_path(0,1,3,").count(), 1);
    let outputs = program
        .int_output_views(&[1, 2, 3, 4, 5], "n=3,m=2")
        .unwrap();
    assert_eq!(outputs[0].view.backing(), [1, 2, 3]);
    assert_eq!(outputs[1].view.backing(), [2, 3]);
    assert!(!outputs[0].view.shares_storage(&outputs[1].view));

    let work = tempfile::tempdir().unwrap();
    let entry = work.path().join("views.tes");
    std::fs::write(&entry, source).unwrap();
    let entry = entry.to_str().unwrap();
    let cpu = build(entry, "cpu", work.path()).unwrap();
    for (dims, input, expected_error) in [
        ("n=3,m=2", "1 2 3 4 5", None),
        ("n=2,m=1", "1 2 3", Some("sliceAxis")),
        ("n=3,m=1", "1 2 3 4", Some("array_call_shape")),
    ] {
        let case = case(0, "strided result", dims, input);
        let reference = run(Path::new(CLI), &["run", entry, "-", "--json"], &case);
        let native = run(&cpu, &["--json"], &case);
        if let Some(operation) = expected_error {
            let expected = Failure {
                class: FailureClass::Bounds,
                operation,
            };
            assert!(result(&reference, Some(expected), dims, true).is_none());
            assert!(result(&native, Some(expected), dims, true).is_none());
            let mut native = failure_document(&native);
            let mut reference = failure_document(&reference);
            let native_message = native.as_object_mut().unwrap().remove("message").unwrap();
            let cli_message = reference
                .as_object_mut()
                .unwrap()
                .remove("message")
                .unwrap();
            // Linked CLI diagnostics add human-readable paths and notes.
            assert!(
                cli_message
                    .as_str()
                    .unwrap()
                    .contains(native_message.as_str().unwrap()),
                "{dims}: {cli_message} vs {native_message}"
            );
            assert_eq!(native, reference, "{dims}");
        } else {
            assert_eq!(
                result(&native, None, dims, true),
                result(&reference, None, dims, true)
            );
        }
    }
}

fn tokens(text: &str) -> Vec<String> {
    let mut separated = String::new();
    for ch in text.chars() {
        if "⟨⟩[]:,".contains(ch) {
            separated.extend([' ', ch, ' ']);
        } else {
            separated.push(ch);
        }
    }
    separated.split_whitespace().map(str::to_owned).collect()
}

fn compare_tree(actual: &str, expected: &str, context: &str) {
    let actual = tokens(actual);
    let expected = tokens(expected);
    assert_eq!(actual.len(), expected.len(), "{context}");
    for (a, b) in actual.iter().zip(&expected) {
        if let (Ok(a), Ok(b)) = (a.parse::<f64>(), b.parse::<f64>()) {
            assert!(
                a.is_finite() && b.is_finite() && (a - b).abs() <= 2e-6 + 2e-6 * b.abs(),
                "{context}: {a} vs {b}"
            );
        } else {
            assert_eq!(a, b, "{context}");
        }
    }
}

#[test]
#[ignore = "optional: requires NVIDIA driver and sm_70 or later; run with --ignored --nocapture"]
fn gpu_agrees_under_documented_policy() {
    for target in ["cuda", "cuda-tree"] {
        for program in &PROGRAMS {
            let work = tempfile::tempdir().unwrap();
            let gpu = match build(program.source, target, work.path()) {
                Ok(gpu) => gpu,
                Err(output) => {
                    let failure = failure_document(&output);
                    assert!(!program.gpu, "{} {target}: {failure}", program.source);
                    assert_eq!(failure["class"], "unsupported_target", "{output:?}");
                    eprintln!(
                        "unsupported: {} {target}: {}",
                        program.source, failure["message"]
                    );
                    continue;
                }
            };
            for case in cases(program) {
                let context = case.context(program.source, target);
                let device = run(&gpu, &[], &case);
                let stderr = String::from_utf8_lossy(&device.stderr);
                if stderr.contains("cannot load libcuda.so.1")
                    || stderr.contains("cuInit failed (status 100)")
                    || stderr.contains("cuDeviceGet failed (status 100)")
                {
                    eprintln!("hardware unavailable: {context}: {stderr}");
                    return;
                }
                let reference = run(
                    Path::new(CLI),
                    &["run", program.source, "-", "--json"],
                    &case,
                );
                let expected = result(&reference, case.failure, &context, true);
                if target == "cuda" {
                    assert_eq!(
                        result(&device, case.failure, &context, false),
                        expected,
                        "{context}"
                    );
                    continue;
                }
                match case.tree_difference {
                    Some(TreeDifference::Cancellation) => {
                        let actual = result(&device, None, &context, false).unwrap();
                        assert_eq!(expected, Some("⟨result: 1⟩"), "{context}");
                        assert_eq!(actual, "⟨result: 0⟩", "{context}");
                        eprintln!("expected approximation: {context}: 1 → 0");
                    }
                    Some(TreeDifference::AvoidsOrderedOverflow) => {
                        let actual = result(&device, None, &context, false).unwrap();
                        assert_eq!(expected, None, "{context}");
                        compare_tree(actual, "⟨result: 3e38⟩", &context);
                        eprintln!(
                            "checked outcome difference: {context}: arithmetic failure → return"
                        );
                    }
                    None => {
                        let actual = result(&device, case.failure, &context, false);
                        if let (Some(actual), Some(expected)) = (actual, expected) {
                            compare_tree(actual, expected, &context);
                        }
                    }
                }
            }
            eprintln!("compared: {} {target}", program.source);
        }
    }
}
