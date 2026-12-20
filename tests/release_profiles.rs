use serde_json::{Value, json};
use tessera::observe::{
    CapturePolicy, Classification, Grant,
    profile::{Attribution, Profile},
};

const BASELINE: &[u8] = include_bytes!("fixtures/release-profiles/baseline.json");
const CANDIDATE: &[u8] = include_bytes!("fixtures/release-profiles/candidate.json");

fn policy() -> CapturePolicy {
    let grant = Grant::Metadata;
    CapturePolicy::new(grant, grant, grant, grant)
}

fn read(bytes: &[u8]) -> Result<Profile, &'static str> {
    Profile::read(bytes, policy(), Classification::Public)
}

fn read_value(manifest: &Value) -> Result<Profile, &'static str> {
    read(&serde_json::to_vec(manifest).unwrap())
}

fn controlled_pair() -> (Value, Value) {
    let mut first: Value = serde_json::from_slice(BASELINE).unwrap();
    first["controlled_protocol"] = json!("paired-v1");
    first["groups"][0]["key"]["sampling"] = json!({"kind": "census"});
    first["groups"][0]["calls"]
        .as_array_mut()
        .unwrap()
        .truncate(3);
    let mut second = first.clone();
    second["release"] = json!("B");
    (first, second)
}

#[test]
fn compares_only_complete_pairs_and_preserves_missing_populations() {
    let baseline = read(BASELINE).unwrap();
    let candidate = read(CANDIDATE).unwrap();
    let report = serde_json::to_value(baseline.compare(&candidate)).unwrap();
    assert_eq!(report["attribution"], "controlled_rerun_required");
    assert_eq!(report["baseline"]["withheld_groups"]["count"], 0);
    assert_eq!(
        report["candidate"]["withheld_groups"],
        json!({"kind": "unknown"})
    );
    let groups = report["groups"].as_array().unwrap();
    assert_eq!(groups.len(), 2);

    let fallback = &groups[0];
    assert_eq!(fallback["key"]["path"], "fallback");
    assert!(fallback["baseline"].is_null());
    assert!(fallback["matched"].is_null());
    assert_eq!(fallback["candidate"]["eligible"], 1);

    let fused = &groups[1];
    assert_eq!(fused["key"]["path"], "fused");
    assert_eq!(fused["baseline"]["eligible"], 7);
    assert_eq!(fused["baseline"]["complete"], 5);
    assert_eq!(fused["baseline"]["quantiles"]["p50"], 800);
    assert!(fused["candidate"]["eligible"].is_null());
    assert_eq!(fused["candidate"]["known_eligible"], 7);
    assert_eq!(fused["candidate"]["complete"], 2);
    assert_eq!(
        fused["candidate"]["missing"],
        json!({"unsampled": 1, "lost": 1, "incomplete": 1, "withheld": 1, "unknown": 1})
    );
    assert_eq!(
        fused["matched"],
        json!({
            "eligible": null, "known_eligible": 6, "complete": 2, "missing": 4,
            "baseline_quantiles": {"p50": 10, "p95": 20, "p99": null},
            "candidate_quantiles": {"p50": 30, "p95": 50, "p99": null}
        })
    );
}

#[test]
fn every_grouping_dimension_and_clock_property_must_match() {
    let (first, second) = controlled_pair();
    let baseline = read_value(&first).unwrap();
    for (field, value) in [
        ("workload", json!("other")),
        ("target", json!("cuda")),
        ("shape", json!("32x64")),
        ("precision", json!("mixed")),
        ("path", json!("fallback")),
        ("sampling", json!({"kind": "sampled", "rule": "other"})),
        (
            "clock",
            json!({"kind": "device", "domain": "harness-v1", "unit": "ns"}),
        ),
        (
            "clock",
            json!({"kind": "host_monotonic", "domain": "other", "unit": "ns"}),
        ),
        (
            "clock",
            json!({"kind": "host_monotonic", "domain": "harness-v1", "unit": "ticks"}),
        ),
    ] {
        let mut second = second.clone();
        second["groups"][0]["key"][field] = value;
        let candidate = read_value(&second).unwrap();
        let comparison = baseline.compare(&candidate);
        assert_eq!(comparison.attribution, Attribution::ControlledRerunRequired);
        assert_eq!(comparison.groups.len(), 2, "{field}");
        assert!(
            comparison
                .groups
                .iter()
                .all(|group| group.matched.is_none())
        );
    }
    let sampled = read(BASELINE).unwrap();
    let mut different_rule: Value = serde_json::from_slice(BASELINE).unwrap();
    different_rule["groups"][0]["key"]["sampling"]["rule"] = json!("different-cohort");
    let different_rule = read_value(&different_rule).unwrap();
    assert_eq!(sampled.compare(&different_rule).groups.len(), 2);
}

#[test]
fn attribution_requires_a_reported_controlled_rerun_of_the_full_population() {
    let (first, second) = controlled_pair();
    let baseline = read_value(&first).unwrap();
    let candidate = read_value(&second).unwrap();
    let comparison = baseline.compare(&candidate);
    assert_eq!(comparison.attribution, Attribution::ControlledRerunReported);
    assert_eq!(
        comparison.groups[0].matched.as_ref().unwrap().eligible,
        Some(3)
    );

    let mut hidden = second.clone();
    hidden["withheld_groups"] = json!({"kind": "known", "count": 1});
    let mut unmatched = second.clone();
    unmatched["groups"][0]["calls"][0]["id"] = json!(4);
    let mut lost = second.clone();
    lost["groups"][0]["calls"][0]["timing"] = json!({"kind": "lost"});
    let mut unattested = second.clone();
    unattested["controlled_protocol"] = Value::Null;
    let mut partial = second;
    partial["groups"][0]["eligible_inventory_complete"] = json!(false);
    for changed in [hidden, unmatched, lost, unattested, partial] {
        let candidate = read_value(&changed).unwrap();
        assert_eq!(
            baseline.compare(&candidate).attribution,
            Attribution::ControlledRerunRequired
        );
    }
}

#[test]
fn p99_threshold_uses_the_timed_population_on_both_sides_of_a_pair() {
    let (mut first, mut second) = controlled_pair();
    let calls: Vec<_> = (1..=10_000)
        .rev()
        .map(|id| json!({"id": id, "timing": {"kind": "complete", "duration": id}}))
        .collect();
    first["groups"][0]["calls"] = json!(calls);
    second["groups"][0]["calls"] = first["groups"][0]["calls"].clone();
    second["groups"][0]["calls"][0]["timing"] = json!({"kind": "lost"});
    let baseline = read_value(&first).unwrap();
    let candidate = read_value(&second).unwrap();
    let comparison = baseline.compare(&candidate);
    let group = &comparison.groups[0];
    assert_eq!(group.baseline.as_ref().unwrap().quantiles.p99, Some(9900));
    assert_eq!(group.candidate.as_ref().unwrap().quantiles.p99, None);
    let matched = group.matched.as_ref().unwrap();
    assert_eq!(matched.complete, 9999);
    assert_eq!(matched.baseline_quantiles.p99, None);
    assert_eq!(matched.candidate_quantiles.p99, None);
}

#[test]
fn rejects_unauthorized_and_inconsistent_profiles() {
    for (policy, class) in [
        (CapturePolicy::default(), Classification::Public),
        (policy(), Classification::Unknown),
    ] {
        assert_eq!(
            Profile::read(b"not parsed", policy, class).err(),
            Some("observation withheld by policy")
        );
    }
    let (first, _) = controlled_pair();
    let mut wrong_version = first.clone();
    wrong_version["version"] = json!(2);
    let mut duplicate_group = first.clone();
    duplicate_group["groups"]
        .as_array_mut()
        .unwrap()
        .push(first["groups"][0].clone());
    let mut duplicate_call = first.clone();
    duplicate_call["groups"][0]["calls"][0]["id"] = json!(2);
    let mut census = first.clone();
    census["groups"][0]["calls"][0]["timing"] = json!({"kind": "unsampled"});
    let mut hidden_but_timed = first;
    hidden_but_timed["groups"][0]["calls"][0]["timing"]["kind"] = json!("withheld");
    for invalid in [
        wrong_version,
        duplicate_group,
        duplicate_call,
        census,
        hidden_but_timed,
    ] {
        assert!(read_value(&invalid).is_err(), "{invalid}");
    }
}

#[cfg(unix)]
#[test]
fn trace_compare_reads_private_profiles_and_prints_the_report() {
    use std::{io::Write, process::Command};

    let dir = tempfile::tempdir().unwrap();
    for (name, bytes) in [("a.json", BASELINE), ("b.json", CANDIDATE)] {
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        file.write_all(bytes).unwrap();
        file.persist(dir.path().join(name)).unwrap();
    }
    let compare = |baseline| {
        Command::new(env!("CARGO_BIN_EXE_tessera"))
            .current_dir(dir.path())
            .args(["trace", "compare", baseline, "b.json"])
            .output()
            .unwrap()
    };
    let output = compare("a.json");
    assert!(output.status.success(), "{output:?}");
    let baseline = read(BASELINE).unwrap();
    let candidate = read(CANDIDATE).unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout).unwrap(),
        serde_json::to_value(baseline.compare(&candidate)).unwrap()
    );
    std::os::unix::fs::symlink("a.json", dir.path().join("link.json")).unwrap();
    assert!(!compare("link.json").status.success());
}
