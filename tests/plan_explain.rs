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
    let timed: serde_json::Value = serde_json::from_str(&run("--costs")).unwrap();
    let model = &timed["planning"]["modeled"];
    assert_eq!(model["count_index_builds"], 1);
    assert_eq!(model["count_table_reuses"], 1);
    assert_eq!(model["strict_take_checks"], 2);
    assert_eq!(model["prefix_proof_obligations"], 2);
    assert_eq!(timed["steps"], json["steps"]);
    assert!(json["planning"]["measured"].is_null());
    let times = &timed["planning"]["measured"];
    assert!(times["parse_and_lower_ns"].is_number());
    assert!(times["use_counts_and_prefix_search_ns"].is_number());
    for field in ["execution_ns", "native_compile_ns", "proof_check_ns"] {
        assert_eq!(times.get(field), Some(&serde_json::Value::Null));
    }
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
            "f(x) ← x → frequencies → {pipeline} → take(3) → product"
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
        ("f(x) ← x → sort → take(17)", "cutoff 16"),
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
    let g = parse("f(x) ← sum(x)").unwrap();
    let report = serde_json::to_value(g.explain_plan()).unwrap();
    assert_eq!(report["additional_assumptions"], serde_json::json!([]));
    assert!(
        report["steps"][0]["rejected"][0]["counterexample"]
            .as_str()
            .unwrap()
            .contains("MAX+1")
    );
    for inspect in [false, true] {
        // Any order gives this sum, but native code would stop in this one.
        let result = g.run(vec![i64::MAX, 1, -1], inspect).unwrap();
        assert!(
            result.ends_with("⟨result: 9223372036854775807⟩"),
            "{result}"
        );
        assert!(g.run(vec![1, -1, i64::MAX], inspect).is_ok());
    }
}
