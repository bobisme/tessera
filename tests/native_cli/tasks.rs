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

    let build_task = |source: &Path, app: &Path| {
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
        assert_eq!(inventory["launcher"], "native-provider-v1");
        assert_eq!(inventory["runtime_components"], json!(["cpu-core-v1"]));
        assert_eq!(inventory["storage"], json!([]));
        assert_eq!(inventory["external_services"], json!([]));
        assert!(inventory.get("host_effects").is_none());
        assert!(fs::read_to_string(&dump).unwrap().contains("task body "));
        fs::remove_file(dump).unwrap();
    };
    build_task(&pair, &pair_app);
    build_task(&cancel, &cancel_app);

    let reference = |source: &Path, input: &str| {
        call(
            Command::new(TESSERA).arg("run").arg(source).arg("--json"),
            tools,
            input,
        )
    };
    let many: Vec<i64> = (-150..150).collect();
    // The failing item starts after 256 others have ended.
    let mut late = many.clone();
    late[278] = i64::MAX;
    let rows = [
        "[[]]".to_string(),
        "[[4,-3,2]]".into(),
        json!([many]).to_string(),
        "[[7,9223372036854775807,-9223372036854775808]]".into(),
        "[[true]]".into(),
        "[42]".into(),
        "[]".into(),
        "[".into(),
        "[[1]]".into(),
        json!([late]).to_string(),
    ];
    let expected: Vec<_> = rows.iter().map(|row| reference(&pair, row)).collect();
    assert!(expected[..3].iter().all(|output| output.status.success()));
    assert_eq!(expected[3].status.code(), Some(1));
    let arithmetic: Value = serde_json::from_slice(&expected[3].stderr).unwrap();
    assert_eq!(
        arithmetic["message"],
        "integer overflow [task root/1/1] [task root/1]"
    );
    success(&expected[8]);
    let late: Value = serde_json::from_slice(&expected[9].stderr).unwrap();
    assert_eq!(
        late["message"],
        "integer overflow [task root/1/278] [task root/1]"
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

    // An entry without tasks is refused, by its effect if it has one.
    let effect = "--native-tasks builds a program without effects; use --native-effects";
    let none = "--native-tasks requires an entry that opens a task scope or group";
    for (text, operation, message) in [
        ("main(n) : Int → Int ← n + 1\n", "entry", none),
        (
            "use std.task as task\nmain(n) : Int → Int ←\n  _ ← task.yield()\n  n\n",
            "entry",
            none,
        ),
        (
            "use std.fs as fs\nmain(p) : String → Result Bytes IOError ←\n  fs.withFile(p, ReadOnly, file ↦ fs.readUpTo(1, file))\n",
            "withFile",
            effect,
        ),
    ] {
        fs::write(&provider, text).unwrap();
        let output = build(backend, &provider, &rejected, tools)
            .args(["--native-tasks", "--json"])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1));
        let failure: Value = serde_json::from_slice(&output.stderr).unwrap();
        assert_eq!(failure["class"], "unsupported_target", "{failure}");
        assert_eq!(failure["operation"], operation, "{failure}");
        assert_eq!(failure["message"], message, "{failure}");
        assert!(!rejected.exists());
    }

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
    assert!(String::from_utf8_lossy(&limited.stderr).contains("do not support execution limits"));
}
