use serde_json::{Value, json};
use std::{collections::BTreeSet, process::Command};
use tessera::catalogue::{PRIMITIVES, find, query};

fn cli(args: &[&str]) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn catalogue_has_unique_overloads_and_matches_cli() {
    assert_eq!(cli(&["primitives", "--json"]), query(None).unwrap());
    assert_eq!(
        cli(&["primitives", "∏", "--json"]),
        query(Some("product")).unwrap()
    );
    let mut overloads = BTreeSet::new();
    for p in PRIMITIVES {
        for target in p.targets {
            assert!(overloads.insert((p.name, p.arity, target)));
        }
        assert_eq!(p.arguments.len(), p.arity);
        assert!(p.targets.contains(&"cpu") || p.targets == ["interpreter"]);
        assert!(!p.signature.is_empty() && !p.shape.is_empty());
    }
    for name in tessera::modules::PRELUDE {
        if name.starts_with(char::is_lowercase) {
            assert!(find(name).next().is_some(), "{name}");
        }
    }
    let map = query(Some("map")).unwrap();
    assert_eq!(cli(&["primitives", "map", "--json"]), map);
    assert_eq!(map["primitives"].as_array().unwrap().len(), 2);
    assert_eq!(map["primitives"][0]["targets"], json!(["cpu"]));
    assert_eq!(map["primitives"][1]["targets"], json!(["interpreter"]));
    assert_eq!(map["primitives"][0]["simulation"], "pure");
    assert_eq!(map["primitives"][1]["simulation"], "depends on callback");
    assert_eq!(find("einsum").map(|p| p.arity).collect::<Vec<_>>(), [1, 2]);
}

#[test]
fn lowered_plans_identify_primitive_semantics() {
    let day = cli(&["plan", "examples/day1.tes", "--primitives"]);
    let glyph = cli(&["plan", "examples/day1-glyph.tes", "--primitives"]);
    let operations = |plan: &Value| {
        plan["slots"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["primitive"].clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(operations(&day), operations(&glyph));
    assert!(operations(&day).contains(&query(Some("keysByCount")).unwrap()["primitives"][0]));
    assert_eq!(day["slots"][0]["primitive"]["ties"], "first occurrence");
    let arrays = cli(&["plan", "examples/channels.tes", "--primitives"]);
    assert!(operations(&arrays).iter().any(|p| p["name"] == "sumAxis"));
    assert_eq!(
        query(Some("sumAxis")).unwrap()["primitives"][0]["targets"],
        json!(["cpu"])
    );
}

#[test]
fn map_plan_catalogue_reports_the_overload_it_executes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("app.tes");
    for (input, output, body, operation, target) in [
        (
            "Vec Int 3",
            "Vec Int 3",
            "xs → map(x ↦ x + 1)",
            "map",
            "cpu",
        ),
        (
            "Vec Int 3",
            "Seq Int",
            "xs → map(x ↦ x + 1)",
            "map",
            "interpreter",
        ),
        (
            "Seq Int",
            "Seq Int",
            "xs → map(x ↦ x + 1)",
            "map",
            "interpreter",
        ),
        (
            "Vec Int 3",
            "Vec Int 3",
            "stack(map(x ↦ x + 1, xs))",
            "map",
            "interpreter",
        ),
        (
            "Matrix Int 2 3",
            "Matrix Int 2 3",
            "xs → mapRows(x ↦ x + 1)",
            "mapRows",
            "cpu",
        ),
    ] {
        std::fs::write(&path, format!("pub main(xs) : {input} → {output} ← {body}")).unwrap();
        let plan = cli(&["plan", path.to_str().unwrap(), "--primitives"]);
        let selected = plan["slots"]
            .as_array()
            .unwrap()
            .iter()
            .find(|slot| slot["primitive"]["name"] == operation)
            .unwrap_or_else(|| panic!("missing {operation}: {plan}"));
        assert_eq!(selected["primitive"]["targets"], json!([target]));
    }
}

#[test]
fn unsupported_target_identifies_the_operation_before_build() {
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("program");
    let output = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .args([
            "build",
            "examples/channels.tes",
            "--target",
            "cuda",
            "--json",
            "-o",
        ])
        .arg(&dest)
        .output()
        .unwrap();
    assert!(!output.status.success() && !dest.exists());
    let error: Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(error["class"], "unsupported_target");
    assert_eq!(error["operation"], "sumAxis");
    assert!(
        error["message"].as_str().unwrap().contains("sumAxis"),
        "{error}"
    );
}
