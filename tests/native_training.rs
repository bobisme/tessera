#![cfg(all(target_os = "linux", target_env = "gnu", target_arch = "x86_64"))]

use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Output, Stdio},
};
use tessera::{
    composite::{AdamWOptions, ArrayRecord, InputGroup, ParameterTie, TensorLeaf},
    modules::Project,
};

#[path = "support/clean_cpu.rs"]
mod clean_cpu;

const GROUP: &str = include_str!("fixtures/native-training/group.json");
const TRAIN: &str = include_str!("fixtures/native-training/train.tes");
const REQUEST: &str = include_str!("fixtures/native-training/request.json");
const OPTIONS: &[&str] = &[
    "--grouped-training",
    "group.json",
    "--numerical-policy",
    "cpu-grouped-v1",
];

fn cli(root: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_tessera"));
    command.current_dir(root).args(args);
    command
}

fn run(command: &mut Command, input: &str) -> Output {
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
    String::from_utf8(output.stdout).unwrap()
}

fn failure(output: Output) -> Value {
    assert!(!output.status.success());
    assert!(output.stdout.is_empty(), "{output:?}");
    serde_json::from_slice(&output.stderr).unwrap_or_else(|_| panic!("{output:?}"))
}

fn inventory(root: &Path, extra: &[&str]) -> Value {
    let report: Value = serde_json::from_str(&success(
        cli(
            root,
            &[
                "build",
                "--backend",
                "rust",
                "main.tes",
                "-o",
                "app",
                "--dependency-inventory",
            ],
        )
        .args(extra)
        .output()
        .unwrap(),
    ))
    .unwrap();
    assert_eq!(report["external_services"], json!([]));
    assert_eq!(report["storage"], json!([]));
    for library in report["system_libraries"].as_array().unwrap() {
        assert!(
            matches!(
                library.as_str().unwrap(),
                "libc.so.6" | "libm.so.6" | "libgcc_s.so.1" | "ld-linux-x86-64.so.2"
            ),
            "{library}"
        );
    }
    report
}

fn deployed(root: &Path, report: &Value, isolated: bool) -> Command {
    let app = root.join("app");
    if isolated {
        clean_cpu::command(&app, report)
    } else {
        let mut command = Command::new(app);
        command.current_dir(root).env_clear().env("PATH", "");
        command
    }
}

#[test]
fn heterogeneous_native_matches_interpreter() {
    heterogeneous_cases(false);
}

const BATCH: &str = include_str!("fixtures/native-training/batch.tes");
const HIDDEN: &str = "main(data) : (Matrix F32 n d, Matrix F32 n e, Vec Int d, Vec Int e) → Matrix F32 n d ← data.1\n";

fn heterogeneous_cases(isolated: bool) {
    let fixtures = [
        (
            BATCH,
            vec![
                (
                    include_str!("fixtures/heterogeneous-products/full.json"),
                    None,
                ),
                (
                    include_str!("fixtures/heterogeneous-products/empty.json"),
                    None,
                ),
                (
                    include_str!("fixtures/heterogeneous-products/bad-extent.json"),
                    Some("precondition"),
                ),
                (
                    r#"[{"ids":[1],"samples":[[[3.5e38,1]],[true]],"labels":["oak"]}]"#,
                    Some("precondition"),
                ),
                (
                    r#"[{"ids":[1],"samples":[[[1,2]],[1]],"labels":["oak"]}]"#,
                    Some("precondition"),
                ),
            ],
        ),
        (
            HIDDEN,
            vec![
                ("[[[],[],[1,2],[1,2,3]]]", Some("postcondition")),
                ("[[[],[],[1,2],[1,2]]]", None),
                ("[[[[1,2],[3]],[[1],[2]],[1,2],[1]]]", Some("precondition")),
            ],
        ),
    ];
    for (source, cases) in fixtures {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("main.tes"), source).unwrap();
        let references = cases
            .into_iter()
            .map(|(input, class)| {
                (
                    input,
                    class,
                    run(&mut cli(root, &["run", "main.tes", "--json"]), input),
                )
            })
            .collect::<Vec<_>>();
        let report = inventory(root, &[]);
        assert!(
            report["runtime_components"]
                .as_array()
                .unwrap()
                .contains(&json!("scalar_symbolic_extents"))
        );
        fs::remove_file(root.join("main.tes")).unwrap();
        for (input, class, reference) in references {
            let native = run(deployed(root, &report, isolated).arg("--json"), input);
            if let Some(class) = class {
                let native = failure(native);
                let reference = failure(reference);
                assert_eq!(native["class"], class);
                for key in ["class", "operation", "message", "declaration"] {
                    assert_eq!(
                        native[key], reference[key],
                        "{key}: {native} vs {reference}"
                    );
                }
            } else {
                assert_eq!(success(native), success(reference));
            }
        }
    }
}

fn record<T>(value: &Value, numeric: fn(&Value) -> T) -> ArrayRecord<T> {
    if value.get("shape").is_some() {
        ArrayRecord::Tensor(TensorLeaf {
            shape: serde_json::from_value(value["shape"].clone()).unwrap(),
            values: value["values"]
                .as_array()
                .unwrap()
                .iter()
                .map(numeric)
                .collect(),
        })
    } else {
        ArrayRecord::Record(
            value
                .as_object()
                .unwrap()
                .iter()
                .map(|(name, child)| (name.clone(), record(child, numeric)))
                .collect(),
        )
    }
}

fn full_input<T: Clone>(
    initial: &ArrayRecord<T>,
    batch: &ArrayRecord<T>,
    weight: TensorLeaf<T>,
) -> ArrayRecord<T> {
    let ArrayRecord::Record(mut fields) = initial.clone() else {
        unreachable!()
    };
    *fields
        .iter_mut()
        .find(|(key, _)| key == "batch")
        .map(|(_, v)| v)
        .unwrap() = batch.project(&["batch"]).unwrap().clone();
    let ArrayRecord::Record(model) =
        &mut fields.iter_mut().find(|(key, _)| key == "model").unwrap().1
    else {
        unreachable!()
    };
    let ArrayRecord::Record(head) = &mut model[0].1 else {
        unreachable!()
    };
    for (_, field) in head {
        *field = ArrayRecord::Tensor(weight.clone());
    }
    ArrayRecord::Record(fields)
}

fn reference_group() -> InputGroup {
    let input = |name: &str| InputGroup::Input(name.into());
    let group = |fields: Vec<(&str, InputGroup)>| {
        InputGroup::Record(
            fields
                .into_iter()
                .map(|(name, child)| (name.into(), child))
                .collect(),
        )
    };
    group(vec![
        (
            "batch",
            group(vec![("features", input("x")), ("labels", input("y"))]),
        ),
        (
            "model",
            group(vec![(
                "head",
                group(vec![("weight", input("w")), ("alias", input("alias"))]),
            )]),
        ),
    ])
}

#[test]
fn native_grouped_gradients_adamw_and_resume_match_host() {
    training_cases(false);
}

#[test]
#[ignore = "release gate: requires bubblewrap and unprivileged Linux namespaces"]
fn training_and_heterogeneous_apps_in_clean_cpu_namespace() {
    heterogeneous_cases(true);
    ordered_batch(true);
    training_cases(true);
}

#[test]
fn ordered_batch_checks_extents_before_publishing_stdout() {
    ordered_batch(false);
}

fn ordered_batch(isolated: bool) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(
        root.join("main.tes"),
        include_str!("fixtures/heterogeneous-products/batch.tes"),
    )
    .unwrap();
    let report = inventory(root, &[]);
    for component in ["scalar_symbolic_extents", "process_stdout"] {
        assert!(
            report["runtime_components"]
                .as_array()
                .unwrap()
                .contains(&json!(component))
        );
    }
    let cases = [
        (
            include_str!("fixtures/heterogeneous-products/full.json"),
            true,
        ),
        (
            include_str!("fixtures/heterogeneous-products/bad-extent.json"),
            false,
        ),
    ]
    .map(|(input, valid)| {
        let reference = run(
            &mut cli(root, &["run", "main.tes", "--stdout", "--json"]),
            input,
        );
        (input, valid, reference)
    });
    fs::remove_file(root.join("main.tes")).unwrap();
    for (input, valid, reference) in cases {
        let native = run(
            deployed(root, &report, isolated).args(["--stdout", "--json"]),
            input,
        );
        if valid {
            let actual = success(native);
            assert!(actual.contains("accepted batch"));
            assert_eq!(actual, success(reference));
        } else {
            let actual = failure(native);
            let expected = failure(reference);
            assert_eq!(actual["class"], "precondition");
            for key in ["class", "operation", "message", "declaration"] {
                assert_eq!(actual[key], expected[key], "{key}");
            }
        }
    }
}

fn training_cases(isolated: bool) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("main.tes"), TRAIN).unwrap();
    fs::write(root.join("group.json"), GROUP).unwrap();
    let linked = Project::load(root.join("main.tes"))
        .unwrap()
        .link()
        .unwrap();
    let program = linked.composite_program().unwrap();
    let paths = [
        &["model", "head", "weight"][..],
        &["model", "head", "alias"][..],
    ];
    let group = program
        .group_inputs_with_ties(&reference_group(), &[ParameterTie { paths: &paths }])
        .unwrap();
    let gradients = group.gradients("result", &[&["model", "head"]]).unwrap();
    let input: Value = serde_json::from_str(REQUEST).unwrap();
    let f32_input = |value: &Value| record(value, |v| v.as_f64().unwrap() as f32);
    let initial = f32_input(&input["initial"]);
    let mut optimizer = gradients
        .adamw_f32(&initial, AdamWOptions::<f32>::default())
        .unwrap();

    let mut steps = Vec::new();
    let mut checkpoints = Vec::new();
    for batch in input["batches"].as_array().unwrap() {
        let weight = optimizer.weight_views().next().unwrap();
        let weight = TensorLeaf {
            shape: weight.shape().to_vec(),
            values: weight.iter().copied().collect(),
        };
        let batch = f32_input(batch);
        let answer = gradients
            .run_f32(&full_input(&initial, &batch, weight))
            .unwrap();
        let Some(ArrayRecord::Tensor(gradient)) = answer.gradients.project(paths[0]) else {
            panic!()
        };
        assert_eq!(optimizer.step(&batch).unwrap(), answer.loss);
        steps.push(
            json!({"loss": answer.loss, "gradients": {"model": {"head": {"weight": {
                "shape": gradient.shape, "values": gradient.values
            }}}}}),
        );
        checkpoints.push(serde_json::to_value(optimizer.checkpoint()).unwrap());
    }
    let bad =
        serde_json::from_str::<Value>(include_str!("fixtures/native-training/bad-batch.json"))
            .unwrap();
    let bad_reference = optimizer.step(&f32_input(&bad["batches"][0])).unwrap_err();

    let report = inventory(root, OPTIONS);
    assert_eq!(report["numerical_policy"], "cpu-grouped-v1");
    assert_eq!(report["checkpoint_transport"], "json_stdio");
    for component in [
        "array_kernels",
        "array_reverse_mode",
        "cpu_adamw",
        "grouped_training_driver",
    ] {
        assert!(
            report["runtime_components"]
                .as_array()
                .unwrap()
                .contains(&json!(component))
        );
    }
    fs::remove_file(root.join("main.tes")).unwrap();
    fs::remove_file(root.join("group.json")).unwrap();
    let execute = |request: &Value| {
        run(
            deployed(root, &report, isolated).arg("--json"),
            &request.to_string(),
        )
    };
    let uninterrupted: Value = serde_json::from_str(&success(execute(&input))).unwrap();
    // Floats in the human-readable progress payload are printed to round-trip
    // in f32; check them at that precision. Checkpoint state is exact bits.
    for (actual, expected) in uninterrupted["steps"]
        .as_array()
        .unwrap()
        .iter()
        .zip(&steps)
    {
        assert_eq!(
            actual["loss"].as_f64().unwrap() as f32,
            expected["loss"].as_f64().unwrap() as f32
        );
        let at = |v: &Value| f32_input(&v["gradients"]["model"]["head"]["weight"]);
        assert_eq!(at(actual), at(expected));
    }
    assert_eq!(
        uninterrupted["steps"].as_array().unwrap().len(),
        steps.len()
    );
    assert_eq!(uninterrupted["checkpoint"], checkpoints[1]);

    let mut split = input.clone();
    split["batches"] = json!([input["batches"][0]]);
    let saved: Value = serde_json::from_str(&success(execute(&split))).unwrap();
    assert_eq!(saved["checkpoint"], checkpoints[0]);
    split["batches"] = json!([input["batches"][1]]);
    split["checkpoint"] = saved["checkpoint"].clone();
    let resumed: Value = serde_json::from_str(&success(execute(&split))).unwrap();
    assert_eq!(resumed["steps"][0], uninterrupted["steps"][1]);
    assert_eq!(resumed["checkpoint"], uninterrupted["checkpoint"]);

    let native_failure = failure(execute(&bad));
    let bad_reference = linked.execution_failure(bad_reference);
    assert_eq!(native_failure["class"], bad_reference.class.as_str());
    assert_eq!(
        native_failure["operation"],
        bad_reference.operation.unwrap()
    );
    assert_eq!(native_failure["message"], bad_reference.message);
    assert_eq!(
        native_failure["declaration"],
        json!(bad_reference.declaration)
    );

    let mut broken = split.clone();
    broken["checkpoint"]["recipe"] = json!("different-build");
    assert_eq!(failure(execute(&broken))["operation"], "adamw_restore");
    broken = split.clone();
    broken["checkpoint"]["slots"][0]["second"][0] = json!(f32::NAN.to_bits());
    assert_eq!(failure(execute(&broken))["operation"], "adamw_restore");
    broken = split.clone();
    broken["initial"]["model"]["head"]["alias"]["values"][0] = json!(0.25);
    assert_eq!(failure(execute(&broken))["operation"], "input_group");
    broken = split.clone();
    broken["checkpoint"]["step"] = json!(i32::MAX);
    assert_eq!(failure(execute(&broken))["operation"], "adamw");
}

#[test]
fn rejects_ambiguous_policy_gpu_and_unsupported_objective_before_linking() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("main.tes"), TRAIN).unwrap();
    fs::write(root.join("group.json"), GROUP).unwrap();
    for (args, needle) in [
        (&OPTIONS[..2], "requires --numerical-policy"),
        (
            &[
                "--grouped-training",
                "group.json",
                "--numerical-policy",
                "fast",
            ] as &[_],
            "cpu-grouped-v1",
        ),
        (
            &[
                "--grouped-training",
                "group.json",
                "--numerical-policy",
                "cpu-grouped-v1",
                "--target",
                "cuda",
            ],
            "requires CPU",
        ),
    ] {
        let error = failure(
            cli(
                root,
                &[
                    "build",
                    "--backend",
                    "rust",
                    "main.tes",
                    "-o",
                    "app",
                    "--json",
                ],
            )
            .args(args)
            .output()
            .unwrap(),
        );
        assert_eq!(error["class"], "unsupported_target");
        assert!(
            error["message"].as_str().unwrap().contains(needle),
            "{error}"
        );
        assert!(!root.join("app").exists());
    }
    fs::write(
        root.join("group.json"),
        GROUP.replace("\"result\"", "\"missing\""),
    )
    .unwrap();
    let error = failure(
        cli(
            root,
            &[
                "build",
                "--backend",
                "rust",
                "main.tes",
                "-o",
                "app",
                "--json",
            ],
        )
        .args(OPTIONS)
        .output()
        .unwrap(),
    );
    assert_eq!(error["operation"], "grad");
    assert!(!root.join("app").exists());
}

#[test]
fn ordered_build_rejects_training_before_loading_the_group_config() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(
        root.join("main.tes"),
        include_str!("fixtures/native-deployment/file-pulls.tes"),
    )
    .unwrap();
    let error = failure(
        cli(
            root,
            &[
                "build",
                "--backend",
                "rust",
                "main.tes",
                "-o",
                "app",
                "--json",
            ],
        )
        .args(OPTIONS)
        .output()
        .unwrap(),
    );
    assert_eq!(error["class"], "unsupported_target", "{error}");
    assert!(error["message"].as_str().unwrap().contains("ordered CPU"));
    assert!(!root.join("app").exists());
}

#[test]
fn checked_backward_and_adamw_failures_match_host_and_publish_no_state() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(
        root.join("main.tes"),
        include_str!("fixtures/native-training/checked.tes"),
    )
    .unwrap();
    fs::write(root.join("group.json"), r#"{"inputs":[["weights","w"],["batch","x"]],"objective":"result","parameters":[["weights"]]}"#).unwrap();
    let linked = Project::load(root.join("main.tes"))
        .unwrap()
        .link()
        .unwrap();
    let program = linked.composite_program().unwrap();
    let layout = InputGroup::Record(vec![
        ("weights".into(), InputGroup::Input("w".into())),
        ("batch".into(), InputGroup::Input("x".into())),
    ]);
    let group = program.group_inputs(&layout).unwrap();
    let gradients = group.gradients("result", &[&["weights"]]).unwrap();
    let report = inventory(root, OPTIONS);
    fs::remove_file(root.join("main.tes")).unwrap();
    fs::remove_file(root.join("group.json")).unwrap();
    let execute = |request: &Value| {
        run(
            deployed(root, &report, false).arg("--json"),
            &request.to_string(),
        )
    };
    let real_input = |v: &Value| record(v, |x| x.as_f64().unwrap());
    let tensor = |x| json!({"shape":[1],"values":[x]});
    let batch = |x| json!({"batch": tensor(x)});
    for (weight, scale, operation) in [(0., 1., "abs"), (1e-300, 1e308, "adamw")] {
        let initial = json!({"weights": tensor(weight), "batch": tensor(1.)});
        let mut optimizer = gradients
            .adamw_real(&real_input(&initial), AdamWOptions::<f64>::default())
            .unwrap();
        let checkpoint = serde_json::to_value(optimizer.checkpoint()).unwrap();
        let reference =
            linked.execution_failure(optimizer.step(&real_input(&batch(scale))).unwrap_err());
        let actual = failure(execute(
            &json!({"initial":initial, "batches":[batch(scale)], "checkpoint":checkpoint}),
        ));
        assert_eq!(actual["operation"], operation);
        assert_eq!(actual["operation"], reference.operation.unwrap());
        assert_eq!(actual["class"], reference.class.as_str());
        assert_eq!(actual["message"], reference.message);
        assert_eq!(actual["declaration"], json!(reference.declaration));
        assert_eq!(
            serde_json::to_value(optimizer.checkpoint()).unwrap(),
            checkpoint
        );
    }
    let initial = json!({"weights": tensor(1.0000000000000002), "batch": tensor(1.)});
    let mut optimizer = gradients
        .adamw_real(&real_input(&initial), AdamWOptions::<f64>::default())
        .unwrap();
    let loss = optimizer.step(&real_input(&batch(1.))).unwrap();
    let actual: Value = serde_json::from_str(&success(execute(
        &json!({"initial":initial, "batches":[batch(1.)]}),
    )))
    .unwrap();
    assert_eq!(actual["steps"][0]["loss"], json!(loss));
    assert_eq!(
        actual["checkpoint"],
        serde_json::to_value(optimizer.checkpoint()).unwrap()
    );
}
