use super::*;
use serde_json::{Value, json};

pub(super) fn verify(
    root: &Path,
    backend: &str,
    tools: &Path,
    build: &impl Fn(&str, &Path, &Path, &Path) -> Command,
) {
    let stage = root.join(format!("{backend}-tasks"));
    let deployed = stage.join("deploy");
    fs::create_dir_all(&deployed).unwrap();
    let pair = stage.join("pair.tes");
    let cancel = stage.join("cancel.tes");
    fs::write(&pair, include_str!("../fixtures/tasks/concurrent-pair.tes")).unwrap();
    fs::write(
        &cancel,
        include_str!("../fixtures/tasks/native-continuation-cancel.tes"),
    )
    .unwrap();
    let pair_app = deployed.join("pair");
    let cancel_app = deployed.join("cancel");
    let rejected = stage.join("must-not-exist");

    let build_task =
        |source: &Path, app: &Path, launcher: &str, components: &[&str], body: &str| {
            let dump = app.with_extension("ssa");
            let output = build(backend, source, app, tools)
                .args([
                    "--native-tasks",
                    "--dependency-inventory",
                    "--require-first-failure",
                    "--dump-ssa",
                ])
                .arg(&dump)
                .output()
                .unwrap();
            success(&output);
            let inventory: Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(inventory["backend"], backend);
            assert_eq!(inventory["launcher"], launcher);
            assert_eq!(inventory["runtime_components"], json!(components));
            assert_eq!(inventory["storage"], json!([]));
            assert_eq!(inventory["external_services"], json!([]));
            assert!(inventory.get("host_effects").is_none());
            assert!(fs::read_to_string(&dump).unwrap().contains(body));
            fs::remove_file(dump).unwrap();
        };
    let map = "native-task-launcher-v1";
    build_task(
        &pair,
        &pair_app,
        map,
        &["cpu-core-v1", map],
        "task_resume_0",
    );
    // A scope needs stacks; see `channels.rs`.
    let provider = "native-provider-v1";
    build_task(
        &cancel,
        &cancel_app,
        provider,
        &["cpu-core-v1"],
        "task body ",
    );

    let reference = |source: &Path, input: &str| {
        call(
            Command::new(TESSERA).arg("run").arg(source).arg("--json"),
            tools,
            input,
        )
    };
    let rows = [
        "[[]]".to_string(),
        "[[4,-3,2]]".into(),
        json!([(-150..150).collect::<Vec<_>>()]).to_string(),
        "[[7,9223372036854775807,-9223372036854775808]]".into(),
        "[[true]]".into(),
        "[42]".into(),
        "[]".into(),
        "[".into(),
    ];
    let expected: Vec<_> = rows.iter().map(|row| reference(&pair, row)).collect();
    assert!(expected[..3].iter().all(|output| output.status.success()));
    assert_eq!(expected[3].status.code(), Some(1));
    let arithmetic: Value = serde_json::from_slice(&expected[3].stderr).unwrap();
    assert_eq!(
        arithmetic["message"],
        "integer overflow [task root/1/1] [task root/1]"
    );
    let cancelled = reference(&cancel, "");
    success(&cancelled);
    assert_eq!(cancelled.stdout, "⟨result: None⟩\n".as_bytes());

    for combination in [
        &["--native-snapshots"][..],
        &["--native-fusion"],
        &["--native-effects"],
        &["--native-tasks"],
        &["--profile", "simulation"],
        &["--profile", "replay"],
        &[
            "--profile",
            "durable",
            "--workflow",
            "task",
            "--schema-version",
            "1",
        ],
        &["--target", "cuda"],
        &["--train", "ignored.json"],
    ] {
        let output = build(backend, &pair, &rejected, tools)
            .args(["--native-tasks", "--json"])
            .args(combination)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1), "{combination:?}");
        if combination == ["--native-effects"] {
            assert!(
                String::from_utf8_lossy(&output.stderr)
                    .contains("--native-tasks and --native-effects cannot be combined")
            );
        }
        assert!(!rejected.exists());
    }
    let rust = Command::new(TESSERA)
        .arg("build")
        .arg(&pair)
        .arg("-o")
        .arg(&rejected)
        .args(["--backend", "rust", "--native-tasks", "--json"])
        .env("PATH", tools)
        .output()
        .unwrap();
    assert_eq!(rust.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&rust.stderr).contains("--native-tasks requires --backend"));
    assert!(!rejected.exists());

    let provider = stage.join("provider.tes");
    fs::write(
        &provider,
        concat!(
            "use std.task as task\n",
            "use std.time (monotonicNow)\n",
            "work(x) ←\n  _ ← monotonicNow()\n  x\n",
            "main(xs) : Seq Int → Seq Int ← task.mapConcurrent(2, work, xs, [])\n",
        ),
    )
    .unwrap();
    let output = build(backend, &provider, &rejected, tools)
        .args(["--native-tasks", "--json"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let failure: Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(failure["class"], "unsupported_target");
    assert_eq!(failure["operation"], "monotonicNow");
    assert!(!rejected.exists());
    reject_unverified_package(root, &stage, backend, tools, &pair, &rejected);

    fs::remove_file(pair).unwrap();
    fs::remove_file(cancel).unwrap();
    let invoke = |app: &Path, input: &str| {
        call(
            Command::new(app)
                .current_dir(&deployed)
                .env_clear()
                .arg("--json"),
            Path::new(""),
            input,
        )
    };
    let compare = |actual: Output, expected: Output| {
        assert_eq!(
            (actual.status, actual.stdout),
            (expected.status, expected.stdout)
        );
        if actual.status.success() {
            assert!(actual.stderr.is_empty());
        } else {
            assert_eq!(
                serde_json::from_slice::<Value>(&actual.stderr).unwrap(),
                serde_json::from_slice::<Value>(&expected.stderr).unwrap(),
            );
        }
    };
    for (row, expected) in rows.iter().zip(expected) {
        compare(invoke(&pair_app, row), expected);
    }
    compare(invoke(&cancel_app, ""), cancelled);
    let limited = call(
        Command::new(&pair_app)
            .current_dir(&deployed)
            .env_clear()
            .args(["--max-work=0", "--json"]),
        Path::new(""),
        "[[1]]",
    );
    assert_eq!(limited.status.code(), Some(1));
    assert!(limited.stdout.is_empty());
    assert!(
        String::from_utf8_lossy(&limited.stderr).contains("execution limits are not supported")
    );
}

fn reject_unverified_package(
    root: &Path,
    stage: &Path,
    backend: &str,
    tools: &Path,
    source: &Path,
    output: &Path,
) {
    let package = root.join("runtime");
    let suspect = stage.join("runtime");
    fs::create_dir(&suspect).unwrap();
    let manifest_path = "runtime-manifest.json";
    let manifest: Value =
        serde_json::from_slice(&fs::read(package.join(manifest_path)).unwrap()).unwrap();
    let mut missing = manifest.clone();
    for key in ["components", "component_requirements"] {
        missing[key]
            .as_object_mut()
            .unwrap()
            .remove("native-task-launcher-v1")
            .unwrap();
    }
    for component in missing["components"].as_object().unwrap().values() {
        let file = component["file"].as_str().unwrap();
        fs::hard_link(package.join(file), suspect.join(file)).unwrap();
    }
    let reject = |directory: &Path, requirement: &Path, expected: &str| {
        let error = Command::new(TESSERA)
            .arg("build")
            .arg(source)
            .arg("-o")
            .arg(output)
            .args(["--native-tasks", "--backend", backend, "--runtime-dir"])
            .arg(directory)
            .arg("--runtime-requirement")
            .arg(requirement)
            .arg("--json")
            .args(super::linker_flags())
            .env("PATH", tools)
            .output()
            .unwrap();
        assert_eq!(error.status.code(), Some(1));
        assert!(
            String::from_utf8_lossy(&error.stderr).contains(expected),
            "{error:?}"
        );
        assert!(!output.exists());
    };
    let requirement = root.join("requirement.json");
    fs::write(suspect.join(manifest_path), missing.to_string()).unwrap();
    // The builtin linker reads an image instead of the object.
    let (object, absent, corrupt) = match super::test_linker() {
        "builtin" => (
            &manifest["tools"]["native-task-launcher-v1-image"],
            "native-task-launcher-v1-image",
            "size or SHA-256 differs",
        ),
        _ => (
            &manifest["components"]["native-task-launcher-v1"],
            "required runtime component",
            "is corrupted",
        ),
    };
    reject(&suspect, &requirement, absent);

    let file = object["file"].as_str().unwrap();
    let mut bytes = fs::read(package.join(file)).unwrap();
    fs::write(suspect.join(file), &bytes).unwrap();
    let mut wrong_identity = manifest.clone();
    wrong_identity["identity"]["toolchain"] = json!("other-runtime-build");
    fs::write(suspect.join(manifest_path), wrong_identity.to_string()).unwrap();
    reject(
        &suspect,
        &requirement,
        "runtime toolchain identity mismatch",
    );

    // Same identity and recorded digest, but the selected file is corrupt.
    *bytes.last_mut().unwrap() ^= 1;
    fs::write(suspect.join(file), bytes).unwrap();
    fs::write(suspect.join(manifest_path), manifest.to_string()).unwrap();
    reject(&suspect, &requirement, corrupt);

    let mut unadvertised: Value = serde_json::from_slice(&fs::read(&requirement).unwrap()).unwrap();
    let features = unadvertised["identity"]["features"].as_array_mut().unwrap();
    assert!(features.contains(&json!("task-continuations")));
    features.retain(|feature| feature != "task-continuations");
    let no_tasks = stage.join("no-tasks.json");
    fs::write(&no_tasks, unadvertised.to_string()).unwrap();
    reject(&package, &no_tasks, "does not advertise task continuations");
}
