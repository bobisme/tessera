#![cfg(all(target_os = "linux", target_env = "gnu", target_arch = "x86_64"))]

use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    fs,
    io::Write,
    path::Path,
    process::{Command, Output, Stdio},
};
use tessera::{composite::NativePlan, modules::Project};

#[path = "support/clean_cpu.rs"]
mod clean_cpu;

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

fn inventory(root: &Path, source: &str, name: &str) -> Value {
    inventory_for(root, source, name, &[])
}

fn inventory_for(root: &Path, source: &str, name: &str, selection: &[&str]) -> Value {
    let output = cli(
        root,
        &["build", source, "-o", name, "--dependency-inventory"],
    )
    .args(selection)
    .output()
    .unwrap();
    serde_json::from_str(&success(output)).unwrap()
}

fn generated_rust(source: &Path) -> String {
    let linked = Project::load(source).unwrap().link().unwrap();
    if let Some(plan) = linked.ordered_plan().unwrap() {
        return plan.cpu_artifact().unwrap().rust;
    }
    linked
        .composite_program()
        .unwrap()
        .linked_rust_for(NativePlan::Auto, &linked)
        .unwrap()
}

#[test]
fn numerical_elf_uses_only_selected_components_and_runs_after_sources_are_removed() {
    numerical_cases(false);
}

#[test]
#[ignore = "release gate: requires bubblewrap and unprivileged Linux namespaces"]
fn clean_cpu_namespace() {
    numerical_cases(true);
}

fn numerical_cases(isolated: bool) {
    let build = tempfile::tempdir().unwrap();
    let root = build.path();
    fs::write(
        root.join("main.tes"),
        include_str!("fixtures/native-deployment/numerical.tes"),
    )
    .unwrap();
    let report = inventory(root, "main.tes", "app");
    assert_eq!(report["version"], 1);
    assert_eq!(report["target"], "cpu");
    assert_eq!(report["artifact"], "app");
    assert_eq!(report["external_services"], json!([]));
    assert_eq!(report["storage"], json!([]));
    assert_eq!(
        report["runtime_components"],
        json!(["checked_stdio", "vector_driver"])
    );
    let code = generated_rust(&root.join("main.tes"));
    assert!(!code.contains("fn histogram("));

    let cases = [
        ("1 2 3 400", None),
        ("1 2", Some("bounds")),
        ("9223372036854775807 1 1", Some("arithmetic")),
    ]
    .map(|(input, expected_failure)| {
        let reference = run(&mut cli(root, &["run", "main.tes", "--json"]), input);
        (input, reference, expected_failure)
    });
    let deploy = tempfile::tempdir().unwrap();
    let deployed_binary = deploy.path().join("app");
    fs::rename(root.join("app"), &deployed_binary).unwrap();
    build.close().unwrap();

    let headers = success(
        Command::new("readelf")
            .env("LC_ALL", "C")
            .args(["-W", "-l", "-d", "-s", "--demangle"])
            .arg(&deployed_binary)
            .output()
            .unwrap(),
    );
    let libraries: BTreeSet<&str> = report["system_libraries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|name| name.as_str().unwrap())
        .collect();
    assert!(libraries.contains("libc.so.6"));
    let expected = BTreeSet::from([
        "ld-linux-x86-64.so.2",
        "libc.so.6",
        "libgcc_s.so.1",
        "libm.so.6",
    ]);
    assert!(libraries.is_subset(&expected), "{libraries:?}");
    let needed: BTreeSet<_> = headers
        .lines()
        .filter(|line| line.contains("(NEEDED)"))
        .map(|line| line.split_once('[').unwrap().1.strip_suffix(']').unwrap())
        .collect();
    assert_eq!(libraries, needed);
    let loader = report["elf_interpreter"].as_str().unwrap();
    assert!(headers.contains(&format!("[Requesting program interpreter: {loader}]")));
    assert!(!headers.contains("tessera::"));
    assert!(!headers.contains("(RUNPATH)") && !headers.contains("(RPATH)"));

    if isolated {
        let mut incomplete = report.clone();
        incomplete["system_libraries"]
            .as_array_mut()
            .unwrap()
            .retain(|lib| lib != "libc.so.6");
        let denied = clean_cpu::command(&deployed_binary, &incomplete)
            .output()
            .unwrap();
        assert!(!denied.status.success());
        assert!(
            String::from_utf8_lossy(&denied.stderr).contains("libc.so.6"),
            "{denied:?}"
        );
    }
    for (input, reference, expected_failure) in cases {
        let mut command = if isolated {
            clean_cpu::command(&deployed_binary, &report)
        } else {
            let mut cmd = Command::new(&deployed_binary);
            cmd.current_dir(deploy.path()).env_clear().env("PATH", "");
            cmd
        };
        let native = run(command.arg("--json"), input);
        assert_eq!(native.status.code(), reference.status.code(), "{native:?}");
        assert_eq!(native.stdout, reference.stdout, "{input}");
        if let Some(class) = expected_failure {
            assert!(!native.status.success(), "{input}");
            let native: Value = serde_json::from_slice(&native.stderr).unwrap();
            let reference: Value = serde_json::from_slice(&reference.stderr).unwrap();
            assert_eq!(native["class"], class, "{input}");
            for field in ["class", "operation", "declaration", "counts"] {
                assert_eq!(native[field], reference[field], "{input}: {field}");
            }
        } else {
            assert!(native.status.success(), "{native:?}");
        }
    }
    assert_eq!(fs::read_dir(deploy.path()).unwrap().count(), 1);
}

#[test]
fn reachability_changes_the_selected_runtime_components() {
    let build = tempfile::tempdir().unwrap();
    let root = build.path();
    for (file, source) in [
        ("ordering.tes", include_str!("../examples/day1.tes")),
        (
            "bridge.tes",
            include_str!("fixtures/application/text-array.tes"),
        ),
        ("gradient.tes", include_str!("../examples/gradient.tes")),
    ] {
        fs::write(root.join(file), source).unwrap();
    }
    let report = inventory(root, "ordering.tes", "ordered");
    assert!(
        report["runtime_components"]
            .as_array()
            .unwrap()
            .contains(&json!("vector_ordering"))
    );
    let code = generated_rust(&root.join("ordering.tes"));
    assert!(code.contains("fn histogram("));
    assert_eq!(
        success(run(
            &mut Command::new(root.join("ordered")),
            "5 5 2 3 3 3 1 7"
        ))
        .trim(),
        "⟨most: 30, least: 14⟩"
    );

    let report = inventory(root, "bridge.tes", "bridge");
    assert_eq!(
        report["runtime_components"],
        json!([
            "array_bridge",
            "array_kernels",
            "array_view",
            "checked_stdio",
            "scalar_driver",
            "scalar_text_input",
            "scalar_values"
        ])
    );
    let report = inventory(root, "gradient.tes", "gradient");
    assert_eq!(
        report["runtime_components"],
        json!([
            "array_driver",
            "array_kernels",
            "array_reverse_mode",
            "array_view",
            "checked_stdio"
        ])
    );
}

#[test]
fn unsupported_entries_and_targets_publish_neither_binary_nor_inventory() {
    let build = tempfile::tempdir().unwrap();
    let root = build.path();
    fs::write(
        root.join("effects.tes"),
        "use std.io (printError)\nmain(text) : String → Result Unit IOError ← printError(text)\n",
    )
    .unwrap();
    for (target, operation) in [("cpu", "printError"), ("cuda", "build")] {
        let output = cli(
            root,
            &[
                "build",
                "effects.tes",
                "-o",
                "app",
                "--target",
                target,
                "--dependency-inventory",
                "--json",
            ],
        )
        .output()
        .unwrap();
        assert!(!output.status.success(), "{output:?}");
        assert!(output.stdout.is_empty());
        assert!(!root.join("app").exists());
        let failure: Value = serde_json::from_slice(&output.stderr).unwrap();
        assert_eq!(failure["class"], "unsupported_target");
        assert_eq!(failure["operation"], operation);
    }
    let project = Path::new(env!("CARGO_MANIFEST_DIR"));
    let binary = root.join("unsupported-app");
    for (source, operation, message) in [
        (
            "examples/loop-progress.tes",
            "build",
            "require the CPU interpreter",
        ),
        (
            "tests/fixtures/scoped_origins/aligned.tes",
            "withParameters",
            "unavailable in ordered CPU builds",
        ),
        (
            "tests/fixtures/scoped_origins/restore_id.tes",
            "restoreTenant",
            "unavailable in ordered CPU builds",
        ),
    ] {
        let output = cli(
            project,
            &[
                "build",
                source,
                "-o",
                binary.to_str().unwrap(),
                "--dependency-inventory",
                "--json",
            ],
        )
        .output()
        .unwrap();
        assert_eq!(output.status.code(), Some(1), "{source}: {output:?}");
        assert!(output.stdout.is_empty(), "{source}");
        assert!(!binary.exists());
        let failure: Value = serde_json::from_slice(&output.stderr).unwrap();
        assert_eq!(
            failure["class"], "unsupported_target",
            "{source}: {failure}"
        );
        assert_eq!(failure["operation"], operation, "{source}: {failure}");
        assert!(
            failure["message"].as_str().unwrap().contains(message),
            "{source}: {failure}"
        );
    }
    let outcome = cli(
        project,
        &[
            "build",
            "tests/fixtures/text-builder.tes",
            "-o",
            binary.to_str().unwrap(),
            "--json",
        ],
    )
    .output()
    .unwrap();
    assert_eq!(outcome.status.code(), Some(1), "{outcome:?}");
    assert!(!binary.exists());
    let failure: Value = serde_json::from_slice(&outcome.stderr).unwrap();
    assert_eq!(failure["class"], "unsupported_target");
    assert!(
        failure["message"]
            .as_str()
            .unwrap()
            .contains("bytePushChunk"),
        "{failure}"
    );
}

#[test]
fn application_cpu_matches_interpreted_results_and_first_failures() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let deployment = tempfile::tempdir().unwrap();
    let rust = generated_rust(&root.join("examples/std-json.tes"));
    assert!(rust.contains("for index in 0..count"));
    assert!(rust.contains("json::JsonOp::Token.apply"));
    assert!(!rust.contains("fn evaluate_steps"));
    for (index, (source, selection, inputs)) in [
        (
            "examples/std-json.tes",
            &[][..],
            &[
                (
                    r#"["{\"z\": [3.200, -0, true, null, \"\\uD834\\uDD1E\"], \"a\": {}}"]"#,
                    None,
                ),
                (
                    r#"["{\"x\":1,\"\\u0078\":2}"]"#,
                    Some(("returned_error", "result")),
                ),
                (r#"["[1, {\"x\":"]"#, Some(("returned_error", "result"))),
            ][..],
        ),
        (
            "examples/packages/http-service/src/workload.tes",
            &["--only", "oversized"],
            &[("", None), ("unexpected", Some(("precondition", "input")))],
        ),
        (
            "tests/fixtures/error-sets/handled.tes",
            &[],
            &[
                ("0", None),
                ("1", None),
                ("2", None),
                ("3", Some(("arithmetic", "quotient"))),
            ],
        ),
        (
            "tests/fixtures/refinements/main.tes",
            &[],
            &[
                ("[65534,[2,3]]", None),
                ("[65535,[]]", None),
                ("[0,[]]", None),
            ],
        ),
        (
            "tests/fixtures/ordered-collections.tes",
            &[],
            &[
                (
                    r#"[[["b",1],["a",2]],[["a",8],["c",3]],[["b",5],["a",7],["b",5],["b",6]],["ba","ab","bc","ba","z"]]"#,
                    None,
                ),
                ("[[],[],[],[]]", None),
            ],
        ),
        (
            "tests/fixtures/native-deployment/checked-payload.tes",
            &[],
            &[("[[10,20]]", None), ("[[10]]", Some(("precondition", "constructor")))],
        ),
        (
            "tests/fixtures/native-deployment/text-values.tes",
            &[],
            &[
                (r#"["\u0085λ/é ","/",3]"#, None),
                (r#"["λ","",1]"#, None),
                (r#"["","/",-1]"#, None),
            ],
        ),
        (
            "tests/fixtures/native-deployment/application.tes",
            &[],
            &[
                (r#"["café", [1, 2, 3], 1]"#, None),
                (r#"["", [], 0]"#, None),
                (r#"["λ", [1, 4, 5], 0]"#, None),
                (
                    r#"["a", [9223372036854775807], 1]"#,
                    Some(("arithmetic", "add")),
                ),
                (r#"["a", [1], 2]"#, Some(("bounds", "index"))),
                (r#"["a", [], -1]"#, Some(("precondition", "iterate"))),
                (r#"["a", [true], 0]"#, Some(("precondition", "input"))),
            ],
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let binary = deployment.path().join(format!("app-{index}"));
        let report = inventory_for(root, source, binary.to_str().unwrap(), selection);
        if source == "examples/std-json.tes" {
            assert!(
                report["runtime_components"]
                    .as_array()
                    .unwrap()
                    .contains(&json!("scalar_json_primitives"))
            );
        }
        for (input, expected) in inputs {
            let reference = run(cli(root, &["run", source, "--json"]).args(selection), input);
            let native = run(
                Command::new(&binary)
                    .current_dir(deployment.path())
                    .env_clear()
                    .env("PATH", "")
                    .arg("--json"),
                input,
            );
            assert_eq!(
                native.status.code(),
                reference.status.code(),
                "{source}: {input}\n{native:?}\n{reference:?}"
            );
            assert_eq!(native.stdout, reference.stdout, "{source}: {input}");
            match expected {
                None => assert!(native.status.success(), "{source}: {input}\n{native:?}"),
                Some((class, operation)) => {
                    assert!(!native.status.success(), "{source}: {input}");
                    let native: Value = serde_json::from_slice(&native.stderr).unwrap();
                    let reference: Value = serde_json::from_slice(&reference.stderr).unwrap();
                    assert_eq!(native["class"], *class, "{input}: {native:#}");
                    assert_eq!(native["operation"], *operation, "{input}: {native:#}");
                    assert_eq!(native, reference, "{source}: {input}");
                    if *operation == "add" {
                        assert!(
                            native["declaration"]["file"]
                                .as_str()
                                .unwrap()
                                .ends_with("/arithmetic.tes")
                        );
                        assert!(
                            native["call"]["file"]
                                .as_str()
                                .unwrap()
                                .ends_with("/application.tes")
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn native_ingestion_matches_the_interpreter() {
    ingestion_cases(false);
}

#[test]
fn strict_ingestion_retains_source_work_and_refuses_dense_join_selection() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let table = "tests/fixtures/relational-table.tes";
    let linked = Project::load(root.join(table)).unwrap().link().unwrap();
    let mut plan = linked.ordered_plan().unwrap().unwrap();
    assert!(
        plan.cpu_artifact()
            .unwrap()
            .rust
            .contains(", true, Some((1, 7))")
    );
    plan.require_verified_optimizations();
    assert!(plan.cpu_artifact().unwrap().rust.contains(", false, None)"));
    let input = r#"[[{"key":2,"label":"first","active":true}],[{"key":2,"text":null}]]"#;
    let ordinary = success(run(&mut cli(root, &["run", table]), input));
    assert_eq!(
        success(run(&mut cli(root, &["run", table, "--strict-opt"]), input)),
        ordinary
    );
    // The interpreter's execution contract must still reject unmetered row
    // operations even though their native lowering is available.
    let metered = run(
        &mut cli(root, &["run", table, "--max-work=10000", "--json"]),
        input,
    );
    assert_eq!(metered.status.code(), Some(1), "{metered:?}");
    assert!(metered.stdout.is_empty());
    let failure: Value = serde_json::from_slice(&metered.stderr).unwrap();
    assert_eq!(failure["class"], "unsupported_target");
    assert_eq!(failure["target"], "scalar execution contracts");
    assert_eq!(failure["operation"], "origin.mint");
}

#[test]
#[ignore = "release gate: requires bubblewrap and unprivileged Linux namespaces"]
fn native_ingestion_clean_cpu_namespace() {
    ingestion_cases(true);
}

fn ingestion_cases(isolated: bool) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let deployment = tempfile::tempdir().unwrap();
    let code = generated_rust(&root.join("examples/ingest-events.tes"));
    assert!(code.contains("origin_runtime::join"));
    assert!(code.contains("for item in &items[start..end]"));
    assert!(!code.contains("fn evaluate_steps"));
    for (index, (source, selection, cases)) in [
        (
            "examples/ingest-events.tes",
            &[][..],
            &[
                (r#"[[{"device":"a","amount":2,"accepted":true},{"device":"b","amount":3,"accepted":true},{"device":"a","amount":99,"accepted":false},{"device":"missing","amount":100,"accepted":true},{"device":"a","amount":4,"accepted":true}],[["a","west"],["b","east"],["a","east"]]]"#, None),
                ("[[],[]]", None),
                (r#"[[{"device":"a","amount":9223372036854775807,"accepted":true},{"device":"a","amount":1,"accepted":true}],[["a","west"]]]"#, Some("add")),
            ][..],
        ),
        (
            "tests/fixtures/relational-table.tes",
            &[],
            &[
                (r#"[[{"key":2,"label":"first","active":true},{"key":8,"label":"skip","active":false},{"key":-1,"label":"missing","active":true},{"key":2,"label":"last","active":true}],[{"key":2,"text":null},{"key":1,"text":null},{"key":2,"text":{"some":"note"}},{"key":2,"text":{"some":"note"}}]]"#, None),
                (r#"[[{"key":2,"label":"alone","active":true}],[]]"#, None),
                ("[[],[]]", None),
            ],
        ),
        (
            "tests/fixtures/table-optimization-guards.tes",
            &[],
            &[
                ("[[-1,2,4]]", None),
                ("[[1,0,9223372036854775807]]", Some("quotient")),
                ("[[1,9223372036854775807,0]]", Some("add")),
            ],
        ),
        (
            "tests/fixtures/table-optimization-guards.tes",
            &["--only", "shared"],
            &[("[[-1,2,4]]", None)],
        ),
        (
            "tests/fixtures/table-optimization-guards.tes",
            &["--only", "projected"],
            &[("[[-1,2,4]]", None), ("[[1,9223372036854775807,0]]", Some("quotient"))],
        ),
        (
            "tests/fixtures/table-optimization-guards.tes",
            &["--only", "grouped"],
            &[
                ("[[[1,2],[-1,4],[1,3]]]", None),
                // Extract all keys before the first group can overflow.
                ("[[[1,9223372036854775807],[1,1],[0,0]]]", Some("quotient")),
                // Fold the first group before the later group's failing row.
                ("[[[1,9223372036854775807],[-1,-1],[1,1]]]", Some("add")),
            ],
        ),
        (
            "tests/fixtures/segmented.tes",
            &[],
            &[(r#"[[[2,3],[],[7],[]],[["é",""],[],["🎉"]]]"#, None), ("[[],[]]", None)],
        ),
        (
            "tests/fixtures/segmented-offsets.tes",
            &[],
            &[
                ("[[0,2,2,3],[4,5,6]]", None),
                ("[[0],[]]", None),
                ("[[],[]]", None),
                ("[[0,2,1,4],[4,5,6]]", None),
                ("[[0,1],[4,5]]", None),
            ],
        ),
        (
            "tests/fixtures/segmented-failures.tes",
            &[],
            &[("[[[1,2],[],[3]]]", None), ("[[[-2,9223372036854775807]]]", Some("add"))],
        ),
        (
            "tests/fixtures/segmented-failures.tes",
            &["--only", "scanFlat"],
            &[("[[[],[2],[],[3],[]]]", None), ("[[[],[9223372036854775807,1],[-1]]]", Some("add"))],
        ),
        (
            "tests/fixtures/segmented-failures.tes",
            &["--only", "reduceFlat"],
            &[("[[[],[2],[],[3],[]]]", None), ("[[[],[-1],[9223372036854775807,1]]]", Some("quotient"))],
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let binary = deployment.path().join(format!("ingest-{index}"));
        let report = inventory_for(root, source, binary.to_str().unwrap(), selection);
        assert_eq!(report["external_services"], json!([]));
        assert_eq!(report["storage"], json!([]));
        let components = report["runtime_components"].as_array().unwrap();
        assert!(components.contains(&json!("scalar_driver")), "{report}");
        assert!(!components.contains(&json!("ordered_bindings")), "{report}");
        for (input, failure) in cases {
            let reference = run(cli(root, &["run", source, "--json"]).args(selection), input);
            let mut command = if isolated {
                clean_cpu::command(&binary, &report)
            } else {
                let mut cmd = Command::new(&binary);
                cmd.current_dir(deployment.path()).env_clear().env("PATH", "");
                cmd
            };
            let native = run(command.arg("--json"), input);
            assert_eq!(native.status.code(), reference.status.code(), "{source}: {input}\n{native:?}\n{reference:?}");
            assert_eq!(native.stdout, reference.stdout, "{source}: {input}");
            match failure {
                Some(operation) => {
                    assert!(!native.status.success(), "{source}: {input}");
                    let actual: Value = serde_json::from_slice(&native.stderr).unwrap();
                    let expected: Value = serde_json::from_slice(&reference.stderr).unwrap();
                    assert_eq!(actual["class"], "arithmetic", "{source}: {input}");
                    assert_eq!(actual["operation"], *operation, "{source}: {input}");
                    assert_eq!(actual, expected, "{source}: {input}");
                }
                None => assert!(native.status.success(), "{source}: {input}\n{native:?}"),
            }
        }
    }
}
