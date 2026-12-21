use serde_json::Value;
use std::{fs, path::Path, process::Command};

const SUMMARY: &str = "tests/fixtures/context/summary.tes";
const BAD_SHAPE: &str = "tests/fixtures/backends/bad-shape.tes";

fn cli(path: &str, arguments: &[&str]) -> Result<(Value, usize), String> {
    let output = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .args(["context", path])
        .args(arguments)
        .output()
        .unwrap();
    if !output.status.success() {
        assert!(output.stdout.is_empty());
        return Err(String::from_utf8(output.stderr).unwrap());
    }
    assert!(output.stderr.is_empty());
    let page: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(page["cost"], output.stdout.len());
    assert!(page["budget"].as_u64().unwrap() >= output.stdout.len() as u64);
    Ok((page, output.stdout.len()))
}

fn items(page: &Value) -> &[Value] {
    page["items"].as_array().unwrap()
}

#[test]
fn ranks_static_facts_with_original_source_anchors() {
    let (page, _) = cli(SUMMARY, &["summarize", "--budget", "7000"]).unwrap();
    assert_eq!(page["version"], 1);
    assert!(page["next"].is_null());
    for (kind, line) in [
        ("warning", 1),
        ("definition", 3),
        ("type", 3),
        ("contract", 5),
        ("obligation", 1),
        ("reference", 7),
        ("caller", 9),
        ("test", 12),
    ] {
        assert!(
            items(&page).iter().any(|item| item["kind"] == kind
                && item["anchor"]["line"] == line
                && Path::new(item["anchor"]["file"].as_str().unwrap()).ends_with(SUMMARY)),
            "missing {kind} at line {line}: {page}"
        );
    }
    let (position, _) = cli(SUMMARY, &["--at", "7:7", "--budget", "7000"]).unwrap();
    assert!(
        items(&position)
            .iter()
            .any(|item| item["kind"] == "expression" && item["anchor"]["line"] == 7)
    );
    assert!(cli(SUMMARY, &["--at", "7:4"]).is_err()); // Inside the UTF-8 arrow.

    let (typed, _) = cli(
        "tests/fixtures/backends/sum-int.tes",
        &["--at", "2:7", "--budget", "3000"],
    )
    .unwrap();
    assert!(
        items(&typed)
            .iter()
            .any(|item| item["kind"] == "expression_type"
                && item["detail"] == "Int"
                && item["anchor"]["line"] == 2),
        "{typed}"
    );
}

#[test]
fn pages_deterministically_and_rejects_changed_source() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("summary.tes");
    let source = fs::read_to_string(SUMMARY).unwrap();
    fs::write(&path, &source).unwrap();
    let path = path.to_str().unwrap();
    let (full, full_size) = cli(path, &["summarize", "--budget", "7000"]).unwrap();
    let (empty, _) = cli(path, &["summarize", "--budget", "420"]).unwrap();
    assert!(items(&empty).is_empty());
    assert_eq!(empty["remaining"]["warning"], 1);
    let minimum = empty["minimum_budget"].as_u64().unwrap().to_string();
    let (resumed, _) = cli(
        path,
        &[
            "summarize",
            "--budget",
            &minimum,
            "--cursor",
            empty["next"].as_str().unwrap(),
        ],
    )
    .unwrap();
    assert_eq!(items(&resumed)[0]["kind"], "warning");
    let args = ["summarize", "--budget", "650"];
    let (first, size) = cli(path, &args).unwrap();
    assert!(size < full_size);
    assert_eq!(cli(path, &args).unwrap().0, first);
    assert!(!items(&first).is_empty());
    assert!(!first["remaining"].as_object().unwrap().is_empty());
    let first_cursor = first["next"].as_str().unwrap().to_owned();
    let mut observed = Vec::new();
    let mut page = first;
    loop {
        observed.extend_from_slice(items(&page));
        let Some(cursor) = page["next"].as_str() else {
            break;
        };
        let budget = page["minimum_budget"]
            .as_u64()
            .unwrap_or(650)
            .max(650)
            .to_string();
        let next = cli(
            path,
            &["summarize", "--budget", &budget, "--cursor", cursor],
        )
        .unwrap()
        .0;
        assert_ne!(next["next"], page["next"]);
        assert_eq!(next["snapshot"], full["snapshot"]);
        page = next;
    }
    assert_eq!(observed, items(&full));
    assert!(cli(path, &["report", "--cursor", &first_cursor]).is_err());
    assert!(cli(path, &["summarize", "--budget", "1"]).is_err());
    fs::write(path, format!("{source}\n# edited\n")).unwrap();
    assert!(
        cli(path, &["summarize", "--cursor", &first_cursor])
            .unwrap_err()
            .contains("stale")
    );
}

#[test]
fn reopens_static_failures_and_reports_resolution_errors() {
    let (page, _) = cli(BAD_SHAPE, &["main", "--budget", "3000"]).unwrap();
    let cause = &items(&page)[0];
    assert_eq!(cause["kind"], "cause", "{page}");
    assert_eq!(cause["anchor"]["line"], 2, "{page}");
    assert!(
        cause["detail"].as_str().unwrap().contains("shape"),
        "{page}"
    );
    let id = cause["id"].as_str().unwrap();
    let (reopened, _) = cli(BAD_SHAPE, &["--failure", id]).unwrap();
    assert_eq!(&items(&reopened)[0], cause);
    assert!(cli(SUMMARY, &["--failure", id]).is_err());

    let (page, _) = cli("tests/fixtures/backends/bad-import.tes", &["main"]).unwrap();
    assert_eq!(items(&page)[0]["kind"], "cause");
    assert_eq!(items(&page)[0]["anchor"]["line"], 1);
    assert_eq!(
        page["limitations"][0],
        "resolution_failed_entry_snapshot_only"
    );
}

#[test]
fn scopes_public_imports_and_withholds_secret_context() {
    let consumer = "examples/packages/analysis/src/main.tes";
    let (page, _) = cli(consumer, &["μ", "--budget", "4000"]).unwrap();
    assert!(items(&page).iter().any(|item| {
        item["kind"] == "definition"
            && item["anchor"]["file"]
                .as_str()
                .unwrap()
                .ends_with("/stats/src/basic.tes")
    }));
    assert!(items(&page).iter().any(|item| item["kind"] == "caller"));
    assert!(
        cli(consumer, &["s.center"])
            .unwrap_err()
            .contains("no visible")
    );

    let secret = "tests/fixtures/context/secret.tes";
    for args in [&["privateLength"][..], &["--at", "2:13"][..]] {
        let (page, _) = cli(secret, args).unwrap();
        assert_eq!(items(&page).len(), 1);
        assert_eq!(
            page["limitations"][0],
            "secret_or_unclassified_context_withheld"
        );
        assert!(!page.to_string().contains("private fixture canary"));
    }
}
