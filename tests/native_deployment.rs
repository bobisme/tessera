#![cfg(all(target_os = "linux", target_env = "gnu", target_arch = "x86_64"))]

use serde_json::{Value, json};
use std::{
    fs,
    io::{BufWriter, Write},
    net::TcpListener,
    os::unix::process::CommandExt,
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

    let elf = clean_cpu::verify(&deployed_binary, &report).unwrap();
    assert!(elf.libraries.contains("libc.so.6"));

    if isolated {
        let mut incomplete = report.clone();
        incomplete["system_libraries"]
            .as_array_mut()
            .unwrap()
            .retain(|lib| lib != "libc.so.6");
        let error = clean_cpu::verify(&deployed_binary, &incomplete).unwrap_err();
        assert!(error.contains("ELF dependencies differ"), "{error}");
        let denied = clean_cpu::command_without(&deployed_binary, &report, "libc.so.6")
            .output()
            .unwrap();
        assert!(!denied.status.success());
        assert!(denied.stdout.is_empty());
        assert!(
            String::from_utf8_lossy(&denied.stderr)
                .contains("error while loading shared libraries: libc.so.6"),
            "{denied:?}"
        );
        let denied = clean_cpu::command_without(&deployed_binary, &report, &elf.interpreter)
            .output()
            .unwrap();
        assert!(!denied.status.success());
        assert!(denied.stdout.is_empty());
        assert!(
            String::from_utf8_lossy(&denied.stderr)
                .contains("execvp /app: No such file or directory"),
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
#[ignore = "release gate: requires bubblewrap and unprivileged Linux namespaces"]
fn clean_cpu_namespace_denies_interpreter_fallback_and_host_services() {
    let dir = tempfile::tempdir().unwrap();
    let probe = dir.path().join("probe");
    success(
        Command::new("rustc")
            .args([
                "--edition",
                "2024",
                "tests/fixtures/native-deployment/isolation-probe.rs",
                "-o",
            ])
            .arg(&probe)
            .output()
            .unwrap(),
    );
    let elf = clean_cpu::inspect(&probe).unwrap();
    let report = json!({
        "version": 1,
        "target": "cpu",
        "os": "linux",
        "arch": "x86_64",
        "target_cpu": "native",
        "external_services": [],
        "storage": [],
        "elf_interpreter": elf.interpreter,
        "system_libraries": elf.libraries,
    });
    let mut false_report = report.clone();
    false_report["external_services"] = json!(["loopback fixture"]);
    assert_eq!(
        clean_cpu::verify(&probe, &false_report).unwrap_err(),
        "expected no external services"
    );
    false_report = report.clone();
    false_report["elf_interpreter"] = json!("/usr/bin/tessera");
    assert_eq!(
        clean_cpu::verify(&probe, &false_report).unwrap_err(),
        "ELF interpreter differs from the inventory"
    );

    success(
        clean_cpu::command(&probe, &report)
            .arg("layout")
            .args(&elf.libraries)
            .output()
            .unwrap(),
    );
    let interpreter = Path::new(env!("CARGO_BIN_EXE_tessera"))
        .canonicalize()
        .unwrap();
    let source = Path::new("tests/fixtures/native-deployment/numerical.tes")
        .canonicalize()
        .unwrap();
    let host = run(
        Command::new(&probe)
            .arg("interpreter")
            .arg(&interpreter)
            .arg(&source),
        "1 2 3 400",
    );
    assert!(!success(host).is_empty());
    let isolated = run(
        clean_cpu::command(&probe, &report)
            .arg("interpreter")
            .arg(&interpreter)
            .arg(&source),
        "1 2 3 400",
    );
    assert_eq!(isolated.status.code(), Some(41), "{isolated:?}");
    assert!(isolated.stdout.is_empty());

    let service = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = service.local_addr().unwrap().to_string();
    success(
        Command::new(&probe)
            .args(["service", &endpoint])
            .output()
            .unwrap(),
    );
    service.accept().unwrap();
    let isolated = clean_cpu::command(&probe, &report)
        .args(["service", &endpoint])
        .output()
        .unwrap();
    assert_eq!(isolated.status.code(), Some(42), "{isolated:?}");
    assert!(isolated.stdout.is_empty());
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
    for (source, selection, operation, message) in [
        (
            "examples/loop-progress.tes",
            &["--only", "retries"][..],
            "build",
            "require the CPU interpreter",
        ),
        (
            "tests/fixtures/scoped_origins/aligned.tes",
            &[],
            "withParameters",
            "unavailable in ordered CPU builds",
        ),
        (
            "tests/fixtures/scoped_origins/restore_id.tes",
            &[],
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
        .args(selection)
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
}

#[test]
fn native_byte_builders_keep_earlier_snapshots() {
    let project = Path::new(env!("CARGO_MANIFEST_DIR"));
    let source = "tests/fixtures/text-builder.tes";
    let dir = tempfile::tempdir().unwrap();
    let binary = dir.path().join("builder");
    let built = cli(project, &["build", source, "-o", binary.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(built.status.success(), "{built:?}");
    for input in [
        r#"[50, "é", "left", "right", -3]"#,
        r#"[50, "", "", "", 9223372036854775807]"#,
        r#"[3, "a", "bcd", "e", 1]"#,
        r#"[-1, "a", "b", "c", 1]"#,
    ] {
        let reference = run(&mut cli(project, &["run", source]), input);
        let native = run(&mut Command::new(&binary), input);
        assert_eq!(native, reference, "{input}");
    }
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
fn native_contracts_keep_first_failures_and_effect_order_after_deployment() {
    contract_cases(false);
}

#[test]
#[ignore = "release gate: requires bubblewrap and unprivileged Linux namespaces"]
fn native_contracts_clean_cpu_namespace() {
    contract_cases(true);
}

#[test]
fn native_contracts_inside_a_scoped_file_keep_their_failure_location() {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("data"), b"abc").unwrap();
    fs::write(
        root.path().join("scoped.tes"),
        r#"use std.fs as fs

checked(count) : Int → Result Int IOError
  spec
    requires count ≥ 0
    ensures isOk(result)
  ← Ok(count)

read(file, count) ←
  size ← checked(count)?
  fs.readUpTo(size, file)

main(count) : Int → Result Bytes IOError ←
  fs.withFile("data", ReadOnly, file ↦ read(file, count))
"#,
    )
    .unwrap();
    inventory(root.path(), "scoped.tes", "scoped");
    let args = ["--json", "--fs-root=.", "--read=data"];
    for count in ["2", "-1"] {
        let reference = run(cli(root.path(), &["run", "scoped.tes"]).args(args), count);
        let native = run(
            Command::new(root.path().join("scoped"))
                .current_dir(root.path())
                .args(args),
            count,
        );
        assert_eq!(native.status.code(), reference.status.code());
        assert_eq!(native.stdout, reference.stdout);
        if count == "-1" {
            assert_eq!(native.status.code(), Some(1));
            let actual: Value = serde_json::from_slice(&native.stderr).unwrap();
            let expected: Value = serde_json::from_slice(&reference.stderr).unwrap();
            assert_eq!(actual, expected);
            assert_eq!(actual["class"], "precondition");
            assert_eq!(actual["operation"], "requires");
            assert_eq!(actual["declaration"]["line"], 5);
        } else {
            assert!(native.status.success(), "{native:?}");
        }
    }
}

fn contract_cases(isolated: bool) {
    let build = tempfile::tempdir().unwrap();
    let root = build.path();
    for (name, source) in [
        (
            "register.tes",
            include_str!("../examples/replicated-register.tes"),
        ),
        (
            "contractChecks.tes",
            include_str!("fixtures/native-deployment/contractChecks.tes"),
        ),
        (
            "contracts.tes",
            include_str!("fixtures/native-deployment/contracts.tes"),
        ),
        (
            "ordered.tes",
            include_str!("fixtures/native-deployment/contracts-effects.tes"),
        ),
        ("entry.tes", include_str!("fixtures/result-contracts.tes")),
        (
            "scalars.tes",
            include_str!("fixtures/native-deployment/scalarContracts.tes"),
        ),
    ] {
        fs::write(root.join(name), source).unwrap();
    }
    let initial = json!({"version": 1, "value": "first"});
    let latest = json!({"version": 2, "value": "second"});
    let delivery = |replica, incoming: &Value| json!({"replica": replica, "incoming": incoming});
    let deliveries = [
        delivery(0, &latest),
        delivery(1, &latest),
        delivery(1, &initial),
        delivery(2, &latest),
        delivery(2, &latest),
    ];
    let register_cases = [
        json!([initial, latest, deliveries, true]),
        json!([initial, latest, deliveries[..3], true]),
        json!([initial, latest, deliveries[..3], false]),
        json!([
            initial,
            latest,
            [delivery(0, &json!({"version": 1, "value": "conflict"}))],
            true
        ]),
        json!([initial, latest, [delivery(3, &latest)], true]),
    ]
    .map(|value| value.to_string());
    let checked = [
        ("6", None),
        ("-1", Some(("precondition", "requires", 6))),
        ("2", Some(("precondition", "requires", 7))),
        ("0", Some(("postcondition", "ensures", 9))),
        ("3", Some(("postcondition", "ensures", 10))),
        ("4", Some(("predicate_evaluation", "quotient", 2))),
        ("5", Some(("arithmetic", "quotient", 13))),
        (
            "9223372036854775807",
            Some(("predicate_evaluation", "add", 8)),
        ),
    ];
    let deployment = tempfile::tempdir().unwrap();
    let mut groups = Vec::new();
    for (name, ordered, inputs) in [
        (
            "register.tes",
            false,
            &[
                (register_cases[0].as_str(), None),
                (register_cases[1].as_str(), None),
                (register_cases[2].as_str(), None),
                (
                    register_cases[3].as_str(),
                    Some(("returned_error", "result", 35)),
                ),
                (
                    register_cases[4].as_str(),
                    Some(("returned_error", "result", 35)),
                ),
            ][..],
        ),
        ("contracts.tes", false, &checked),
        ("ordered.tes", true, &checked),
        (
            "entry.tes",
            true,
            &[
                ("6", None),
                ("-1", Some(("precondition", "requires", 10))),
                ("0", Some(("returned_error", "result", 8))),
                ("4", Some(("predicate_evaluation", "quotient", 12))),
            ],
        ),
        (
            "scalars.tes",
            false,
            &[
                ("0", None),
                ("-1", Some(("precondition", "requires", 10))),
                ("8", Some(("precondition", "requires", 4))),
                ("4", Some(("arithmetic", "quotient", 6))),
                ("5", Some(("postcondition", "ensures", 5))),
                ("3", Some(("postcondition", "ensures", 11))),
                ("1", Some(("predicate_evaluation", "quotient", 12))),
            ],
        ),
    ] {
        let binary = deployment.path().join(name.trim_end_matches(".tes"));
        let report = inventory(root, name, binary.to_str().unwrap());
        assert_eq!(report["external_services"], json!([]));
        assert_eq!(report["storage"], json!([]));
        let cases = inputs
            .iter()
            .map(|&(input, expected)| {
                let reference = run(
                    cli(root, &["run", name, "--json"]).args(ordered.then_some("--stdout")),
                    input,
                );
                (input, expected, reference)
            })
            .collect::<Vec<_>>();
        groups.push((name, binary, report, ordered, cases));
    }
    build.close().unwrap();
    for (name, binary, report, ordered, cases) in groups {
        for (input, expected, reference) in cases {
            let mut command = if isolated {
                clean_cpu::command(&binary, &report)
            } else {
                let mut command = Command::new(&binary);
                command
                    .current_dir(deployment.path())
                    .env_clear()
                    .env("PATH", "");
                command
            };
            let native = run(
                command.arg("--json").args(ordered.then_some("--stdout")),
                input,
            );
            assert_eq!(
                native.status.code(),
                reference.status.code(),
                "{name}: {input}\n{native:?}\n{reference:?}"
            );
            assert_eq!(native.stdout, reference.stdout, "{name}: {input}");
            if let Some((class, operation, line)) = expected {
                assert_eq!(native.status.code(), Some(1), "{name}: {input}");
                let native: Value = serde_json::from_slice(&native.stderr).unwrap();
                let reference: Value = serde_json::from_slice(&reference.stderr).unwrap();
                assert_eq!(native["class"], class, "{name}: {input}");
                assert_eq!(native["operation"], operation, "{name}: {input}");
                assert_eq!(
                    native["declaration"]["line"], line,
                    "{name}: {input}: {native}"
                );
                assert_eq!(native, reference, "{name}: {input}");
                if class == "predicate_evaluation" {
                    assert!(native["related"][0]["line"].is_number(), "{native}");
                }
            } else {
                assert!(native.status.success(), "{name}: {input}\n{native:?}");
            }
            if name == "ordered.tes" {
                let stdout = if expected.is_none() {
                    "after\n⟨result: Ok(2)⟩\n".as_bytes()
                } else {
                    b""
                };
                assert_eq!(native.stdout, stdout);
            }
            if name == "entry.tes" && expected.is_some() {
                assert_eq!(
                    native.stdout,
                    if input == "-1" {
                        b""
                    } else {
                        b"before\n".as_slice()
                    }
                );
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
        let build = tempfile::tempdir().unwrap();
        let name = Path::new(source).file_name().unwrap().to_str().unwrap();
        fs::copy(root.join(source), build.path().join(name)).unwrap();
        let binary = deployment.path().join(format!("ingest-{index}"));
        let report = inventory_for(build.path(), name, binary.to_str().unwrap(), selection);
        assert_eq!(report["external_services"], json!([]));
        assert_eq!(report["storage"], json!([]));
        let components = report["runtime_components"].as_array().unwrap();
        assert!(components.contains(&json!("scalar_driver")), "{report}");
        assert!(!components.contains(&json!("ordered_bindings")), "{report}");
        let references = cases
            .iter()
            .map(|&(input, failure)| {
                let reference = run(
                    cli(build.path(), &["run", name, "--json"]).args(selection),
                    input,
                );
                (input, failure, reference)
            })
            .collect::<Vec<_>>();
        build.close().unwrap();
        for (input, failure, reference) in references {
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
                    assert_eq!(actual["operation"], operation, "{source}: {input}");
                    assert_eq!(actual, expected, "{source}: {input}");
                }
                None => assert!(native.status.success(), "{source}: {input}\n{native:?}"),
            }
        }
    }
}

#[test]
fn heterogeneous_report_matches_reference_within_address_space_limit() {
    heterogeneous_report(false);
}

#[test]
fn native_fuel_loop_matches_reference_at_its_boundaries() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let source = "examples/loop-progress.tes";
    let build = tempfile::tempdir().unwrap();
    let binary = build.path().join("fuel");
    inventory(root, source, binary.to_str().unwrap());
    for input in ["2 -1 0", "2 0 0", "2 2 0", "2 3 0", "3 2 2"] {
        let reference = run(&mut cli(root, &["run", source, "--json"]), input);
        let native = run(Command::new(&binary).arg("--json"), input);
        assert_eq!(native.status.code(), reference.status.code(), "{input}");
        assert_eq!(native.stdout, reference.stdout, "{input}");
        if !reference.status.success() {
            let native: Value = serde_json::from_slice(&native.stderr).unwrap();
            let reference: Value = serde_json::from_slice(&reference.stderr).unwrap();
            assert_eq!(native, reference, "{input}");
            assert_eq!(native["operation"], "loopFuel");
            assert_eq!(native["class"], "precondition");
        }
    }
}

#[test]
#[ignore = "release gate: requires bubblewrap and unprivileged Linux namespaces"]
fn heterogeneous_report_clean_cpu_namespace() {
    heterogeneous_report(true);
}

fn heterogeneous_report(isolated: bool) {
    const REGISTRY: &str = "registry.jsonl";
    const EVENTS: &str = "events.frames";
    const BUDGET: u64 = 32 * 1024 * 1024;
    const GRANTS: &[&str] = &["--json", "--read=registry.jsonl", "--read=events.frames"];
    const POSITIVE: &str = include_str!("fixtures/native-deployment/ingestion/positive.txt");
    const NEGATIVE: &str = include_str!("fixtures/native-deployment/ingestion/negative.txt");

    let build = tempfile::tempdir().unwrap();
    let source = build.path().join("report.tes");
    fs::write(&source, include_str!("../examples/ingestion-report.tes")).unwrap();
    if !isolated {
        let rejected = cli(
            build.path(),
            &["build", "report.tes", "--target", "cuda", "-o", "gpu"],
        )
        .output()
        .unwrap();
        assert!(!rejected.status.success());
        assert!(String::from_utf8_lossy(&rejected.stderr).contains("requires a CPU target"));
        assert!(!build.path().join("gpu").exists());
    }
    let code = generated_rust(&source);
    for operation in [
        "ordered::with_file(",
        "origin_runtime::join(",
        "for item in &items[start..end]",
        "SchemaOp::Ingest",
        "SchemaOp::Parse",
    ] {
        assert!(code.contains(operation), "missing lowering: {operation}");
    }
    assert!(!code.contains("fn evaluate_steps"));

    let deployment = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let binary = deployment.path().join("report");
    let inventory = inventory(build.path(), "report.tes", binary.to_str().unwrap());
    assert_eq!(inventory["external_services"], json!([]));
    assert_eq!(inventory["storage"][0]["access"], json!(["read"]));
    let libraries = inventory["system_libraries"].as_array().unwrap();
    for library in libraries {
        assert!(matches!(
            library.as_str().unwrap(),
            "ld-linux-x86-64.so.2" | "libc.so.6" | "libgcc_s.so.1" | "libm.so.6"
        ));
    }
    let components = inventory["runtime_components"].as_array().unwrap();
    for name in [
        "scalar_ordered_json_schema",
        "scalar_row_origins",
        "directory_file_stream",
    ] {
        assert!(
            components.contains(&json!(name)),
            "missing runtime component: {name}"
        );
    }
    fs::write(
        data.path().join(REGISTRY),
        include_str!("fixtures/native-deployment/ingestion/registry.jsonl"),
    )
    .unwrap();
    let events = data.path().join(EVENTS);
    let root_arg = format!("--fs-root={}", data.path().display());

    let native = |grants: &[&str]| {
        let mut command = if isolated {
            let mut command = clean_cpu::command_with_storage(&binary, &inventory, data.path());
            command.arg("--fs-root=/data");
            command
        } else {
            let mut command = Command::new(&binary);
            command
                .current_dir(deployment.path())
                .env_clear()
                .arg(&root_arg);
            command
        };
        // Set the inherited limit before exec, including the loader and runtime.
        unsafe {
            command.pre_exec(|| {
                let limit = libc::rlimit {
                    rlim_cur: BUDGET,
                    rlim_max: BUDGET,
                };
                if libc::setrlimit(libc::RLIMIT_AS, &limit) == 0 {
                    Ok(())
                } else {
                    Err(std::io::Error::last_os_error())
                }
            });
        }
        command.args(grants).stdin(Stdio::null()).output().unwrap()
    };

    let frame = |output: &mut dyn Write, bytes: &[u8]| {
        output
            .write_all(&u16::try_from(bytes.len()).unwrap().to_be_bytes())
            .unwrap();
        output.write_all(bytes).unwrap();
    };
    let mut comparisons = Vec::new();
    for (fixture, additional, expected) in [
        (
            POSITIVE,
            &[][..],
            "rows: 5 ∥ migrated: 2 ∥ matched: 6 ∥ sites: [(\"west\", 6), (\"east\", 12)]",
        ),
        (
            "",
            &[][..],
            "rows: 0 ∥ migrated: 0 ∥ matched: 0 ∥ sites: []",
        ),
        (NEGATIVE, &[][..], "event row 2: schema predicate failed"),
        ("L[7,[]]", &[][..], "event row 1: expected codec version 1"),
        (
            "C{\"device\":\"α\",\"amount\":\"2\",\"accepted\":true}",
            &[][..],
            "field 'amount': expected Int",
        ),
        ("X{}", &[][..], "event row 1: unknown event format"),
        (
            "",
            &[0, 2, b'C', 255][..],
            "event row 1: invalid UTF-8 at byte 1",
        ),
        ("", &[0][..], "event row 1: truncated frame header"),
        (
            "",
            &[0x10, 1][..],
            "event row 1: frame length outside 1..4096",
        ),
        ("", &[0, 2, b'C'][..], "event row 1: truncated frame"),
    ] {
        let mut bytes = Vec::new();
        for row in fixture.lines() {
            frame(&mut bytes, row.as_bytes());
        }
        bytes.extend_from_slice(additional);
        fs::write(&events, &bytes).unwrap();
        let reference = cli(build.path(), &["run", "report.tes"])
            .args(GRANTS)
            .arg(&root_arg)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        comparisons.push((bytes, reference, expected));
    }
    let denied_grants = &["--json", "--read=registry.jsonl"];
    let denied_reference = cli(build.path(), &["run", "report.tes"])
        .args(denied_grants)
        .arg(&root_arg)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    build.close().unwrap();
    for (bytes, reference, expected) in comparisons {
        fs::write(&events, bytes).unwrap();
        let deployed = native(GRANTS);
        assert_eq!(
            deployed.status.code(),
            reference.status.code(),
            "{deployed:?}"
        );
        assert_eq!(deployed.stdout, reference.stdout);
        if deployed.status.success() {
            assert!(String::from_utf8_lossy(&deployed.stdout).contains(expected));
        } else {
            assert_eq!(deployed.status.code(), Some(1));
            assert!(deployed.stdout.is_empty());
            let actual: Value = serde_json::from_slice(&deployed.stderr).unwrap();
            let expected_failure: Value = serde_json::from_slice(&reference.stderr).unwrap();
            assert_eq!(actual, expected_failure);
            assert_eq!(actual["class"], "returned_error");
            assert!(
                actual["message"].as_str().unwrap().contains(expected),
                "{actual}"
            );
        }
    }
    let denied = native(denied_grants);
    assert_eq!(denied.status.code(), Some(1));
    assert_eq!(denied.status.code(), denied_reference.status.code());
    assert!(denied.stdout.is_empty());
    let denial: Value = serde_json::from_slice(&denied.stderr).unwrap();
    let expected_denial: Value = serde_json::from_slice(&denied_reference.stderr).unwrap();
    assert_eq!(denial, expected_denial);
    assert!(denial["message"].as_str().unwrap().contains("Denied"));

    // The wide row is absent from the frozen fixture. A collector retaining even
    // one copy of the whole file cannot run under the same limit.
    let mut output = BufWriter::new(fs::File::create(&events).unwrap());
    let rows = 8_193;
    let mut record = br#"C{"device":"b","amount":1,"accepted":true}"#.to_vec();
    record.resize(4096, b' ');
    for _ in 0..rows {
        frame(&mut output, &record);
    }
    output.into_inner().unwrap();
    assert!(fs::metadata(&events).unwrap().len() > BUDGET);
    let output = success(native(GRANTS));
    assert!(
        output.contains("rows: 8193 ∥ migrated: 0 ∥ matched: 16386 ∥ sites: [(\"east\", 16386)]"),
        "{output}"
    );
}
