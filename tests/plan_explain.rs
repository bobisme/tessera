use std::process::Command;
use tessera::parse;

#[test]
fn cli_reports_the_same_choices_and_tie_witness() {
    let run = |flag: &str| {
        let result = Command::new(env!("CARGO_BIN_EXE_tessera"))
            .args(["plan", "examples/day1.tes", flag])
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        String::from_utf8(result.stdout).unwrap()
    };
    let text = run("--explain");
    let json: serde_json::Value = serde_json::from_str(&run("--json")).unwrap();
    let steps = json["steps"].as_array().unwrap();
    assert_eq!(steps[0]["uses"], 2);
    for i in [1, 4] {
        assert_eq!(steps[i]["inputs"][0], 1);
        assert_eq!(steps[i]["model_law"], "StableTop.correct");
        let example = steps[i]["rejected"][0]["counterexample"].as_str().unwrap();
        assert!(text.contains(example) && example.contains("30") && example.contains("105"));
    }
    for (pipeline, expected) in [
        ("keysByCount(desc)", 30),
        ("keysByCount(asc) → reverse", 105),
    ] {
        let g = parse(&format!(
            "f(x) ← x → frequencies → {pipeline} → take 3 → product"
        ))
        .unwrap();
        for inspect in [false, true] {
            let result = g.run_with(vec![2, 3, 5, 7], inspect, Clone::clone).unwrap();
            assert_eq!(result.fields[0].1, tessera::Value::Int(expected));
        }
    }
}

#[test]
fn explains_cutoff_sharing_and_checked_failure_without_changing_the_domain() {
    for (source, reason) in [
        ("f(x) ← x → sort → take 17", "cutoff 16"),
        ("f(x) ← r ← x → sort ⟨all:r ∥ top:r → take 2⟩", "2 uses"),
    ] {
        let graph = parse(source).unwrap();
        assert!(graph.obligations().is_empty());
        let report = graph.explain_plan().to_string();
        assert!(
            report.contains(reason) && !report.contains("Removed:"),
            "{report}"
        );
    }
    let g = parse("f(x) ← sum x").unwrap();
    let report = serde_json::to_value(g.explain_plan()).unwrap();
    assert_eq!(report["additional_assumptions"], serde_json::json!([]));
    assert!(
        report["steps"][0]["rejected"][0]["counterexample"]
            .as_str()
            .unwrap()
            .contains("MAX+1")
    );
    for inspect in [false, true] {
        assert!(g.run(vec![i64::MAX, 1, -1], inspect).is_err());
        assert!(g.run(vec![1, -1, i64::MAX], inspect).is_ok());
    }
}
