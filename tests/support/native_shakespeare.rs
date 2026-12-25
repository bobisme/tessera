use serde_json::{Value, json};
use std::{
    fs,
    path::Path,
    process::{Command, Output, Stdio},
};

#[path = "clean_cpu.rs"]
mod clean_cpu;

const SOURCE: &str = "examples/shakespeare.tes";

fn tessera() -> Command {
    Command::new(env!("CARGO_BIN_EXE_tessera"))
}

fn submit(command: &mut Command, request: Value) -> Output {
    let mut child = command
        .arg("--json")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    serde_json::to_writer(child.stdin.take().unwrap(), &request).unwrap();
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

fn rejection(output: Output, class: &str) -> Value {
    assert!(!output.status.success(), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    let failure: Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(failure["class"], class, "{failure}");
    failure
}

#[test]
fn native_corpus_bundle_and_read_failures() {
    corpus_cases(None);
}

#[test]
#[ignore = "release gate: requires bwrap, namespaces and TESSERA_SHAKESPEARE_CORPUS"]
fn pinned_corpus_matches_interpreter_in_clean_cpu_namespace() {
    let path = std::env::var_os("TESSERA_SHAKESPEARE_CORPUS")
        .expect("TESSERA_SHAKESPEARE_CORPUS must name the pinned Tiny Shakespeare file");
    corpus_cases(Some(Path::new(&path)));
}

fn corpus_cases(pinned: Option<&Path>) {
    let build = tempfile::tempdir().unwrap();
    let source = build.path().join("shakespeare.tes");
    fs::copy(SOURCE, &source).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let app = dir.path().join("app");
    let data = dir.path().join("data");
    fs::create_dir(&data).unwrap();
    // A correctly sized file must still fail edition verification before decoding.
    fs::write(data.join("wrong.txt"), vec![0xff; 1_115_394]).unwrap();
    fs::write(data.join("oversize.txt"), vec![b'a'; 1_115_395]).unwrap();
    if let Some(pinned) = pinned {
        fs::copy(pinned, data.join("tiny.txt")).unwrap();
    }

    let report: Value = serde_json::from_str(&success(
        tessera()
            .args(["build", "--backend", "rust"])
            .arg(&source)
            .args(["--dependency-inventory", "-o"])
            .arg(&app)
            .output()
            .unwrap(),
    ))
    .unwrap();
    assert_eq!(report["external_services"], json!([]));
    assert!(report.get("network").is_none());
    assert_eq!(report["storage"][0]["provider"], "directory");
    assert_eq!(report["storage"][0]["access"], json!(["read"]));
    assert_eq!(report["storage"][0]["grants"], "exact keys: --read=KEY");
    assert!(report.get("numerical_policy").is_none());
    for component in [
        "ordered_driver",
        "directory_bounded_read",
        "sha256",
        "seeded_random",
    ] {
        assert!(
            report["runtime_components"]
                .as_array()
                .unwrap()
                .contains(&json!(component)),
            "{report}"
        );
    }
    let root = json!({"generator": "philox4x32-10/1", "seed": u64::MAX,
                      "path": [{"text": "fixture λ"}, {"int": -9}]});
    let mut comparisons = Vec::new();
    if pinned.is_some() {
        for step in [i64::MAX, 17, i64::MAX] {
            let request = json!(["tiny.txt", "ROMEO:\n", root, step]);
            let reference = success(submit(
                tessera()
                    .arg("run")
                    .arg(&source)
                    .arg("-")
                    .arg(format!("--fs-root={}", data.display()))
                    .arg("--read=tiny.txt"),
                request.clone(),
            ));
            comparisons.push((step, request, reference));
        }
    }
    build.close().unwrap();
    let native = |grant: Option<&str>| {
        let mut command = if pinned.is_some() {
            let mut command = clean_cpu::command_with_storage(&app, &report, &data);
            command.arg("--fs-root=/data");
            command
        } else {
            let mut command = Command::new(&app);
            command.current_dir(dir.path()).env_clear().env("PATH", "");
            command.arg(format!("--fs-root={}", data.display()));
            command
        };
        if let Some(key) = grant {
            command.arg(format!("--read={key}"));
        }
        command
    };
    for (grant, path, error) in [
        (None, "wrong.txt", "Read(Denied)"),
        (Some("missing.txt"), "wrong.txt", "Read(Denied)"),
        (Some("wrong.txt"), "wrong.txt", "WrongEdition()"),
        (Some("missing.txt"), "missing.txt", "Read(NotFound)"),
        (Some("oversize.txt"), "oversize.txt", "Read(LimitExceeded)"),
    ] {
        let request = json!([path, "ROMEO:\n", root, 17]);
        let failure = rejection(submit(&mut native(grant), request), "returned_error");
        assert_eq!(failure["message"], format!("entry returned Err({error})"));
    }
    let mut bad_key = root.clone();
    bad_key["generator"] = json!("philox4x32-10/2");
    rejection(
        submit(&mut native(None), json!(["wrong.txt", "A", bad_key, 0])),
        "precondition",
    );
    let mut first = None;
    for (step, request, reference) in comparisons {
        let actual = success(submit(&mut native(Some("tiny.txt")), request));
        assert_eq!(actual, reference);
        assert!(actual.contains("trainLength: 1003854 ∥ validationLength: 111540"));
        match (&first, step) {
            (None, _) => first = Some(actual),
            (Some(first), i64::MAX) => assert_eq!(&actual, first),
            (Some(first), _) => assert_ne!(&actual, first),
        }
    }
}
