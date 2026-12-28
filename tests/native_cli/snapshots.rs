//! Native CLI edit/inspect checks using the packaged launcher.
use super::*;
use serde_json::Value;

fn same(actual: &Output, expected: &Output) {
    assert_eq!(actual.status, expected.status, "{actual:?} / {expected:?}");
    assert_eq!(actual.stdout, expected.stdout, "{actual:?} / {expected:?}");
    assert_eq!(actual.stderr, expected.stderr, "{actual:?} / {expected:?}");
}

/// Int has any size in `tessera run`, and 64 bits in a build, which says so.
pub(super) fn too_large(input: &str, built: &Output) -> bool {
    let large = input == "9223372036854775807 1";
    if large {
        let failure: Value = serde_json::from_slice(&built.stderr).unwrap();
        assert_eq!(built.status.code(), Some(1), "{failure}");
        assert_eq!(failure["class"], "resource_limit", "{failure}");
        assert_eq!(failure["operation"], "add", "{failure}");
    }
    large
}

pub(super) fn verify(
    root: &Path,
    stock_source: &Path,
    baseline: &Path,
    stock: Option<&Path>,
    backend: &str,
    path: &Path,
    build: impl Fn(&Path, &Path) -> Command,
) -> String {
    let binary = root.join(format!("{backend}-snapshot"));
    let dump = root.join(format!("{backend}-snapshot.ssa"));
    success(
        &build(stock_source, &binary)
            .arg("--native-snapshots")
            .arg("--dump-ssa")
            .arg(&dump)
            .output()
            .unwrap(),
    );
    let ir = fs::read_to_string(&dump).unwrap();
    assert!(ir.contains("snapshot after successful evaluation"), "{ir}");
    assert!(
        ir.contains("snapshots=enabled collectors=synchronous"),
        "{ir}"
    );
    assert!(
        ir.lines()
            .any(|line| line.starts_with("; snapshot-barrier fn")
                && line
                    .contains("collector=nc_snapshot_i64_v1 after=successful-evaluation @origin")),
        "{ir}"
    );
    assert!(ir.contains("division by zero"), "{ir}");
    assert!(
        ir.contains("nc_snapshot_i64_v1") && ir.contains("nc_snapshot_bool_v1"),
        "{ir}"
    );

    for (i, input) in ["6 3", "-7 0", "1 0", "9223372036854775807 1"]
        .into_iter()
        .enumerate()
    {
        let output_file = root.join(format!("{backend}-snapshot-{i}.json"));
        let expected = call(Command::new(baseline).arg("--json"), path, input);
        let mut run = Command::new(TESSERA);
        run.arg("run").arg(stock_source);
        let run = (!too_large(input, &expected)).then_some(run);
        for mut reference in run.into_iter().chain(stock.map(Command::new)) {
            let reference = call(reference.arg("--json"), path, input);
            assert_eq!(expected.status, reference.status);
            assert_eq!(expected.stdout, reference.stdout);
            if expected.status.success() {
                assert_eq!(expected.stderr, reference.stderr);
            } else {
                // The Rust-generated launcher serializes diagnostic keys in a
                // different order. The diagnostic data must still match.
                assert_eq!(
                    serde_json::from_slice::<Value>(&expected.stderr).unwrap(),
                    serde_json::from_slice::<Value>(&reference.stderr).unwrap(),
                );
            }
        }
        let disabled = call(Command::new(&binary).arg("--json"), path, input);
        same(&disabled, &expected);
        let actual = call(
            Command::new(&binary)
                .arg("--snapshot")
                .arg(&output_file)
                .arg("--json"),
            path,
            input,
        );
        same(&actual, &expected);
        let bytes = fs::read(&output_file).unwrap();
        let capture: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(capture["version"], 1);
        let events = capture["values"].as_array().unwrap();
        let locations = capture["locations"].as_array().unwrap();
        for event in events {
            let graph = event["slot"].as_u64().unwrap();
            let location = locations
                .iter()
                .find(|location| location["slot"] == graph)
                .unwrap();
            assert!(
                ir.contains(&format!("origin{} graph=%{graph}", location["origin"])),
                "{event} {location} {ir}"
            );
        }
        if actual.status.success() {
            assert_eq!(capture["status"], 0);
            assert!(capture["failure"].is_null());
            let interpreted = call(
                Command::new(TESSERA).arg("inspect").arg(stock_source),
                path,
                input,
            );
            success(&interpreted);
            let inspected = String::from_utf8(interpreted.stdout).unwrap();
            let details: Vec<_> = inspected
                .lines()
                .filter(|line| line.starts_with('%'))
                .collect();
            assert!(!details.is_empty(), "{inspected}");
            let observed: Vec<_> = events
                .iter()
                .filter(|event| event["slot"] != 0)
                .map(|event| {
                    format!(
                        "%{} : {} = {}",
                        event["slot"],
                        event["kind"].as_str().unwrap(),
                        event["value"].as_str().unwrap()
                    )
                })
                .collect();
            assert_eq!(observed, details, "{inspected}");
        } else {
            assert_eq!(capture["status"], 1);
            let diagnostic: Value = serde_json::from_slice(&expected.stderr).unwrap();
            assert_eq!(capture["failure"]["diagnostic"], diagnostic);
            let reason = diagnostic["message"].as_str().unwrap();
            let site = capture["failure"]["site"].as_u64().unwrap();
            assert!(
                ir.lines()
                    .any(|line| line.starts_with(&format!("site{site} ")) && line.contains(reason)),
                "{reason}: {ir}"
            );
            if i == 2 {
                assert_eq!(diagnostic["operation"], "quotient");
                assert!(diagnostic["declaration"]["line"].is_number());
            } else {
                assert_eq!(diagnostic["operation"], "add");
                assert!(diagnostic["call"]["line"].is_number());
                assert!(locations.iter().any(|location| {
                    location["declaration"]["file"]
                        .as_str()
                        .is_some_and(|file| file.ends_with("helper.tes"))
                }));
            }
        }
        // Never replace another snapshot, even for another execution.
        let collision = call(
            Command::new(&binary)
                .arg("--json")
                .arg("--snapshot")
                .arg(&output_file),
            path,
            "6 3",
        );
        assert!(!collision.status.success() && collision.stdout.is_empty());
        assert_eq!(fs::read(&output_file).unwrap(), bytes);
    }

    let output = root.join(format!("{backend}-must-not-exist.json"));
    let refusal = call(
        Command::new(baseline)
            .arg("--snapshot")
            .arg(&output)
            .arg("--json"),
        path,
        "6 3",
    );
    assert!(!refusal.status.success() && !output.exists());
    let diagnostic: Value = serde_json::from_slice(&refusal.stderr).unwrap();
    assert_eq!(diagnostic["class"], "unsupported_target");
    assert_eq!(diagnostic["operation"], "snapshot");

    let refusal = call(
        Command::new(&binary)
            .arg("--snapshot")
            .arg(&output)
            .args(["--require-termination", "--json"]),
        path,
        "6 3",
    );
    let ordinary = call(
        Command::new(baseline).args(["--require-termination", "--json"]),
        path,
        "6 3",
    );
    assert!(!ordinary.status.success() && !output.exists());
    same(&refusal, &ordinary);

    let edit = root.join(format!("{backend}-edit.tes"));
    let source = fs::read_to_string(stock_source).unwrap();
    fs::write(
        &edit,
        source.replace("quotient(x, y)", "quotient(x, y + 1)"),
    )
    .unwrap();
    let edited_binary = root.join(format!("{backend}-edited"));
    let edited_capture = root.join(format!("{backend}-edited.json"));
    success(
        &build(&edit, &edited_binary)
            .arg("--native-snapshots")
            .output()
            .unwrap(),
    );
    let actual = call(
        Command::new(&edited_binary)
            .arg("--snapshot")
            .arg(&edited_capture),
        path,
        "1 0",
    );
    success(&actual);
    same(
        &actual,
        &call(Command::new(TESSERA).arg("run").arg(&edit), path, "1 0"),
    );
    let snapshot: Value = serde_json::from_slice(&fs::read(edited_capture).unwrap()).unwrap();
    assert_eq!(snapshot["status"], 0);
    assert!(snapshot["failure"].is_null());
    let events = snapshot["values"].as_array().unwrap();
    assert_eq!(events.last().unwrap()["bits"], "0000000000000002");

    let rejected = root.join(format!("{backend}-unsupported-snapshot"));
    let refusal = build(&root.join("matrix.tes"), &rejected)
        .arg("--native-snapshots")
        .arg("--json")
        .output()
        .unwrap();
    assert!(!refusal.status.success() && !rejected.exists());
    let diagnostic: Value = serde_json::from_slice(&refusal.stderr).unwrap();
    assert_eq!(diagnostic["class"], "unsupported_target");
    assert_eq!(diagnostic["operation"], "snapshots");
    ir
}
