const SOURCE: &str = "examples/persistent-store.tes";
const PROGRAM: &str = include_str!("../examples/persistent-store.tes");
const ACKNOWLEDGED: &str = "acknowledged put survives power loss";

#[cfg(target_os = "linux")]
#[test]
fn store_reopens_the_map_and_preserves_invalid_input() {
    use std::{fs, io::ErrorKind};
    use tessera::modules::{DirectoryProvider, EffectBindings, EffectGrants, Project};

    let directory = tempfile::tempdir().unwrap();
    let open = || {
        DirectoryProvider::open_root(directory.path())
            .and_then(DirectoryProvider::with_atomic_replacement)
    };
    match open() {
        Ok(_) => {}
        Err(error) if error.kind() == ErrorKind::Unsupported => return,
        Err(error) => panic!("{error}"),
    }
    let file = directory.path().join("store.json");
    fs::write(&file, r#"{"x":"1","note":"untouched"}"#).unwrap();
    let linked = Project::load(SOURCE).unwrap().link().unwrap();
    let plan = linked.ordered_plan().unwrap().unwrap();
    let run = |command: &str, key: &str, value: &str| {
        let mut provider = open().unwrap();
        let mut grants = EffectGrants::default().read("store.json");
        if command == "put" {
            grants = grants.write("store.json");
        }
        let mut bindings = EffectBindings::new(&mut provider, &grants, &grants, &grants);
        let input = serde_json::to_string(&(command, "store.json", key, value)).unwrap();
        plan.run_entry(&input, false, &mut bindings)
            .map(|(output, _)| output)
    };

    assert_eq!(run("get", "x", "").unwrap(), "⟨result: Ok(Found(\"1\"))⟩");
    assert_eq!(run("put", "x", "2").unwrap(), "⟨result: Ok(Saved())⟩");
    assert_eq!(run("get", "x", "").unwrap(), "⟨result: Ok(Found(\"2\"))⟩");
    assert_eq!(run("get", "absent", "").unwrap(), "⟨result: Ok(Missing())⟩");
    assert_eq!(
        run("put", "key\nλ", "\"quoted\"").unwrap(),
        "⟨result: Ok(Saved())⟩"
    );
    let contents: serde_json::Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    assert_eq!(
        contents,
        serde_json::json!({"x": "2", "note": "untouched", "key\nλ": "\"quoted\""})
    );
    assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);

    for (bad, reason) in [
        (r#"{"x":"1","x":"2"}"#, "duplicateKey"),
        (r#"{"x":7}"#, "NonTextValue"),
        ("[]", "NotObject"),
    ] {
        fs::write(&file, bad).unwrap();
        let failure = run("put", "x", "3").unwrap_err();
        assert!(failure.message.contains(reason), "{failure}");
        assert_eq!(fs::read_to_string(&file).unwrap(), bad);
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);
    }
}

#[test]
fn store_scenarios_pass_and_the_acknowledged_case_rejects_a_noop() {
    use std::path::Path;
    use tessera::simulation::{Operation, OperationOutcome, TaskId, native};

    let report = native::run(Path::new(SOURCE), None, native::Exploration::default()).unwrap();
    assert_eq!(report.cases.len(), 4);
    for case in report.cases {
        let [trial] = case.trials.as_slice() else {
            panic!("expected one trial for {}", case.name);
        };
        assert!(
            matches!(trial.outcome, native::Verdict::Passed),
            "{}: {}",
            case.name,
            serde_json::to_string(trial).unwrap()
        );
    }

    let replacement = "  match replaceFileAtomic(path, encodeUtf8(text))\n    Ok(_) → Ok(Saved)\n    Err(error) → Err(Replace(error))";
    assert_eq!(PROGRAM.matches(replacement).count(), 1);
    let skipped_write = PROGRAM.replace(replacement, "  Ok(Saved)");
    let directory = tempfile::tempdir().unwrap();
    let file = directory.path().join("store.tes");
    std::fs::write(&file, &skipped_write).unwrap();
    let report = native::run(&file, Some(ACKNOWLEDGED), native::Exploration::default()).unwrap();
    let trial = &report.cases[0].trials[0];
    let native::Verdict::Failed { failure } = &trial.outcome else {
        panic!("the write was skipped, but the oracle did not fire");
    };
    let check_offset = skipped_write.rfind("sim.output(recovered)").unwrap();
    let recovery_check = skipped_write[..check_offset].lines().count();
    assert_eq!(failure.class, tessera::FailureClass::Postcondition);
    assert!(failure.message.contains(&format!("line {recovery_check}")));
    assert!(trial.transitions.iter().any(|transition| {
        transition.operation == Operation::Acknowledge && transition.outcome == OperationOutcome::Ok
    }));
    assert!(trial.transitions.iter().any(|transition| {
        transition.operation == Operation::PowerLoss && transition.task == TaskId(1)
    }));
    assert!(
        !trial
            .transitions
            .iter()
            .any(|transition| { matches!(transition.operation, Operation::ReplaceFileAtomic(_)) })
    );
}

#[cfg(unix)]
#[test]
fn exact_replay_reexecutes_the_store_crash_without_touching_the_host_store() {
    use serde_json::{Value, json};
    use std::{fs, process::Command};

    let directory = tempfile::tempdir().unwrap();
    let host_store = directory.path().join("store.json");
    fs::write(&host_store, "host sentinel").unwrap();
    let grant = json!({"reads": ["store.json"], "writes": ["store.json"]});
    let fixture = json!({
        "models": ["files/2", "process/1"],
        "inputs": {
            "entry": "main",
            "source": PROGRAM,
            "input": r#"["put","store.json","x","2"]"#,
            "policy": {"operator": grant, "package": grant, "delegated": grant},
            "initial": {
                "files": {"store.json": r#"{"x":"1"}"#},
                "args": [], "environment": {}, "epoch": 0, "seed": 17,
                "atomic_rename": "persists_on_directory_sync",
                "budgets": {"fuel": 100000, "events": 20, "horizon": 0}
            },
            "choices": {"replacement_faults": [{
                "task": 0, "destination": "store.json", "occurrence": 1,
                "writes": [{"limit": 1}],
                "crash": {"crash": "power_loss", "point": "after_rename"}
            }]}
        }
    });
    fs::write(directory.path().join("fixture.json"), fixture.to_string()).unwrap();
    let tessera = |args: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_tessera"))
            .current_dir(directory.path())
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        output.stdout
    };
    tessera(&["replay", "record", "fixture.json", "store.replay"]);
    let report: Value =
        serde_json::from_slice(&tessera(&["replay", "store.replay", "--json"])).unwrap();
    assert_eq!(report["mode"], "strict");
    assert_eq!(report["eligibility"], "complete");
    assert_eq!(report["matched"], 4);
    let recording: Value =
        serde_json::from_slice(&fs::read(directory.path().join("store.replay")).unwrap()).unwrap();
    let event = |index: usize| &recording["records"][index]["observation"];
    assert!(
        event(1)["request"]["site"]
            .as_str()
            .unwrap()
            .starts_with("fs.replace_atomic#")
    );
    assert_eq!(event(2)["request"]["site"], "process.power_loss");
    assert_eq!(event(2)["state"]["task"], 1);
    assert_ne!(event(1)["state"]["files"], event(2)["state"]["files"]);
    assert_eq!(event(3)["request"]["site"], "entry.crash");
    assert_eq!(event(3)["outcome"]["crashed"]["point"], "after_rename");
    assert_eq!(fs::read_to_string(host_store).unwrap(), "host sentinel");
}
