use tessera::{Specification::*, specification};
include!("support/contract.rs");

const PERM: &str = "ensures result permutation-of input";
const ASC: &str = "ensures result nondecreasing";

#[test]
fn standalone_headers_and_exit_status() {
    use std::{
        io::Write,
        process::{Command, Stdio},
    };
    for (source, ok, expected) in [
        (format!("{PERM}\n{ASC}"), true, "Complete:"),
        (
            contract!("../examples/specs/smallest-pair.tes").into(),
            false,
            "Ambiguous:",
        ),
        (
            format!("{PERM}\nensures result nonempty"),
            false,
            "No valid output for input []",
        ),
        (
            "requires input length = 1000".into(),
            false,
            "Inconclusive:",
        ),
    ] {
        let source = format!(
            "example(input)\n  spec\n    {}\n  ← ?",
            source.trim().replace('\n', "\n    ")
        );
        let mut child = Command::new(env!("CARGO_BIN_EXE_tessera"))
            .args(["spec", "-"])
            .env("TESSERA_LEAN", "/missing")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(source.as_bytes())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        assert_eq!(out.status.success(), ok);
        let text = String::from_utf8(out.stdout).unwrap();
        assert!(text.contains(expected) && !text.contains('\x1b'), "{text}");
    }
}

#[test]
fn declarations_are_independent_of_implementation() {
    let header = format!("{PERM}\n{ASC}");
    for suffix in [
        "",
        "\nf(x) ← x",
        "\nf(x) ← x → positive",
        "\nf(x) ← x → take(0) → take(1)",
    ] {
        assert!(matches!(
            specification(&format!("{header}{suffix}")).unwrap(),
            Complete(_)
        ));
        assert_eq!(
            specification(&format!("{PERM}{suffix}")).unwrap(),
            Ambiguous {
                input: vec![0, 1],
                first: vec![0, 1],
                second: vec![1, 0]
            }
        );
    }
    for body in ["f ← sum", "f(x) ← x / length(x)", "f(x) ← ⟨a:x ∥ b:x⟩", ""] {
        assert!(specification(body).is_err());
    }
}

#[test]
fn existence_and_uniqueness_are_separate() {
    for source in [
        "ensures result submultiset-of input\nensures result length = input\nensures result nonincreasing",
        "requires input distinct\nensures result permutation-of input\nensures result distinct\nensures result nondecreasing",
        "ensures result length = 0",
        "requires input length = 1\nensures result permutation-of input",
    ] {
        assert!(
            matches!(specification(source).unwrap(), Complete(_)),
            "{source}"
        );
    }
    for extra in ["positive", "distinct", "nonempty", "nonincreasing"] {
        let source = format!("{PERM}\n{ASC}\nensures result {extra}");
        assert!(
            matches!(specification(&source).unwrap(), NoOutput { .. }),
            "{source}"
        );
    }
    assert!(
        specification("requires input nonempty\nrequires input length = 0")
            .unwrap_err()
            .contains("Empty input domain")
    );
    assert!(matches!(
        specification(&format!("requires input length = 500\n{PERM}")).unwrap(),
        Inconclusive { tested: 0 }
    ));
    assert!(matches!(
        specification("ensures result length = 500").unwrap(),
        Inconclusive { tested: 1.. }
    ));
    let source = "requires input length = 8\nensures result length = 3\nensures result nondecreasing\nensures result submultiset-of input";
    assert!(matches!(specification(source).unwrap(), Ambiguous { .. }));
}

fn json_spec(source: &str, args: &[&str]) -> (bool, serde_json::Value) {
    use std::{
        io::Write,
        process::{Command, Stdio},
    };
    let mut child = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .args(["spec", "-", "--json"])
        .args(args)
        .env("TESSERA_LEAN", "/missing")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(source.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    let report = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stderr)));
    (out.status.success(), report)
}

#[test]
fn json_domain_and_relation_claims_do_not_mask_each_other() {
    use serde_json::json;
    let (ok, report) = json_spec(
        "f(xs)\n  spec\n    ensures nonempty result\n    ensures submultisetOf(result, xs)\n  ← ?",
        &[],
    );
    assert!(!ok);
    assert_eq!(report["domain"]["status"], "witnessed");
    assert_eq!(report["existence"]["status"], "refuted");
    assert_eq!(report["existence"]["witness"]["input"], json!([]));
    assert_eq!(report["determination"]["status"], "refuted");
    let witness = &report["determination"]["witness"];
    assert_ne!(witness["first"], witness["second"]);
    assert_eq!(
        report["implementation"]["successful_returns"]["status"],
        "missing"
    );

    let (_, report) = json_spec(
        "f(xs)\n  spec\n    requires nonempty xs\n    requires length xs = 0\n    ensures length result = 0\n  ← ?",
        &[],
    );
    assert_eq!(report["domain"]["status"], "empty");
    assert_eq!(report["existence"]["status"], "blocked");
    assert_eq!(report["determination"]["status"], "blocked");

    let (_, report) = json_spec(
        "f(xs)\n  spec\n    requires length xs = 1000\n    ensures length result = 0\n  ← ?",
        &[],
    );
    assert_eq!(report["domain"]["status"], "inconclusive");
    assert_eq!(report["existence"]["status"], "inconclusive");
    assert_eq!(report["determination"]["status"], "inconclusive");
    assert_eq!(report["search"]["admitted_inputs_tested"], 0);
    assert_eq!(report["search"]["exhausted"], true);
    assert_eq!(report["search"]["boundary_max_length"], 64);
}

#[test]
fn json_selected_field_still_requires_complete_legal_records() {
    let source = "f(xs)\n  spec\n    ensures length result.fixed = 0\n    ensures permutationOf(result.open, xs)\n  ← ?";
    let (ok, report) = json_spec(source, &[]);
    assert!(!ok);
    assert_eq!(report["existence"]["status"], "proved");
    assert_eq!(report["determination"]["status"], "refuted");
    assert_eq!(report["determination"]["witness"]["field"], "open");
    assert_eq!(
        report["determination"]["witness"]["first"]["fixed"],
        serde_json::json!([])
    );
    let (ok, report) = json_spec(source, &["--field", "fixed"]);
    assert!(ok);
    assert_eq!(report["selected_field"], "fixed");
    assert_eq!(report["determination"]["scope"], "admitted_domain");

    let contradiction = source.replace(
        "permutationOf(result.open, xs)",
        "length result.open = 1\n    ensures length result.open = 0",
    );
    let (ok, report) = json_spec(&contradiction, &["--field", "fixed"]);
    assert!(!ok);
    assert_eq!(report["existence"]["status"], "refuted");
    assert_eq!(report["determination"]["status"], "blocked");
}

#[test]
fn selected_frequency_products_have_concrete_scope_and_full_witnesses() {
    use serde_json::json;
    let source = include_str!("../examples/specs/frequency-ties.tes");
    let input = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/examples/specs/frequency-ties.txt"
    );
    let (ok, popular) = json_spec(
        source,
        &["--select", "product result.popular", "--input", input],
    );
    assert!(ok);
    let claim = &popular["determination"];
    assert_eq!(claim["status"], "proved");
    assert_eq!(claim["scope"], "concrete_input");
    assert_eq!(claim["witness"]["value"], 30);
    assert_eq!(
        popular["selection_search"]["all_legal_results_covered"],
        true
    );

    let (ok, rare) = json_spec(
        source,
        &["--select", "product(result.rare)", "--input", input],
    );
    assert!(!ok);
    let claim = &rare["determination"];
    assert_eq!(claim["status"], "refuted");
    assert_eq!(claim["scope"], "concrete_input");
    let witness = &claim["witness"];
    assert_eq!(witness["input"], json!([5, 5, 2, 2, 3, 3, 1, 7]));
    for (side, last, value) in [("first", 5, 35), ("second", 2, 14)] {
        assert_eq!(witness[side]["rare"], json!([1, 7, last]));
        let mut keys: Vec<i64> = serde_json::from_value(witness[side]["popular"].clone()).unwrap();
        keys.sort_unstable();
        assert_eq!(keys, [2, 3, 5]);
        assert_eq!(witness[format!("{side}_value")], value);
    }
    let (_, unselected) = json_spec(source, &[]);
    for key in ["domain", "existence", "implementation", "search"] {
        assert_eq!(popular[key], unselected[key], "{key}");
        assert_eq!(rare[key], unselected[key], "{key}");
    }
    let (_, global) = json_spec(source, &["--select", "result.popular → product"]);
    assert_eq!(global["determination"]["status"], "refuted");
}

#[test]
fn selected_products_handle_missing_results_limits_and_overflow() {
    use std::io::Write;
    let mut input = tempfile::NamedTempFile::new().unwrap();
    writeln!(input, "{} 2 1", i64::MAX).unwrap();
    let args = &[
        "--select",
        "product result",
        "--input",
        input.path().to_str().unwrap(),
    ];
    let source = "f(xs)\n  spec\n    ensures permutationOf(result, xs)\n  ← ?";
    let (ok, report) = json_spec(source, args);
    assert!(!ok);
    assert_eq!(report["determination"]["status"], "inconclusive");
    assert!(
        report["determination"]["reason"]
            .as_str()
            .unwrap()
            .contains("overflows")
    );

    let source = "f(xs)\n  spec\n    ensures length result = 1\n  ← ?";
    let (ok, report) = json_spec(source, args);
    assert!(!ok);
    assert_eq!(report["determination"]["status"], "refuted");
    assert_eq!(
        report["selection_search"]["all_legal_results_covered"],
        false
    );

    let (ok, report) = json_spec(source, &["--select", "length result", "--input", args[3]]);
    assert!(!ok);
    assert_eq!(report["determination"]["status"], "inconclusive");
    assert_eq!(report["determination"]["scope"], "bounded_search");

    let source = "f(xs)\n  spec\n    ensures length result.fixed = 0\n    ensures length result.other = 4\n    ensures submultisetOf(result.other, xs)\n  ← ?";
    let (_, report) = json_spec(source, &["--field", "fixed", "--input", args[3]]);
    assert_eq!(report["determination"]["status"], "blocked");
    assert_eq!(report["determination"]["witness"]["field"], "other");

    let mut larger_input = tempfile::NamedTempFile::new().unwrap();
    writeln!(larger_input, "1 2 3 4 5 6 7 8 9").unwrap();
    let source = "f(xs)\n  spec\n    ensures permutationOf(result, xs)\n  ← ?";
    let (ok, report) = json_spec(
        source,
        &[
            "--select",
            "product result",
            "--input",
            larger_input.path().to_str().unwrap(),
        ],
    );
    assert!(!ok);
    assert_eq!(report["determination"]["status"], "inconclusive");
    assert_eq!(
        report["selection_search"]["all_legal_results_covered"],
        false
    );
}

#[test]
fn json_checks_returns_failures_and_termination_independently() {
    let source = "f(xs)\n  spec\n    ensures nondecreasing result\n  ← xs → sort → take(1)";
    let (_, report) = json_spec(source, &[]);
    let implementation = &report["implementation"];
    assert_eq!(implementation["successful_returns"]["status"], "proved");
    assert_eq!(implementation["checked_failures"]["status"], "refuted");
    assert_eq!(
        implementation["checked_failures"]["witness"]["input"],
        serde_json::json!([])
    );
    assert_eq!(implementation["termination"]["status"], "proved");
    assert!(implementation["body_returns_observed"].as_u64().unwrap() > 0);

    let (_, report) = json_spec(&source.replace("xs → sort → take(1)", "xs"), &[]);
    let implementation = &report["implementation"];
    assert_eq!(implementation["successful_returns"]["status"], "refuted");
    assert_eq!(
        implementation["successful_returns"]["witness"]["field"],
        "result"
    );
    assert_eq!(implementation["checked_failures"]["status"], "proved");

    let never_returns =
        "f(xs)\n  spec\n    requires length xs = 0\n    ensures length result = 1\n  ← xs → take(1)";
    let (_, report) = json_spec(never_returns, &[]);
    assert_eq!(
        report["implementation"]["successful_returns"]["status"],
        "inconclusive"
    );
    assert_eq!(
        report["implementation"]["checked_failures"]["status"],
        "refuted"
    );
    assert_eq!(report["implementation"]["termination"]["status"], "proved");
    assert_eq!(report["implementation"]["body_returns_observed"], 0);
}

#[test]
fn json_forwarding_claim_names_only_the_reachable_hole() {
    let source = "\
helper(xs)
  spec
    requires length xs ≥ 1
    ensures length result = 1
  ← ?
unused(xs) ← ?
f(xs)
  spec
    requires length xs ≥ 1
    ensures length result = 1
  ← helper(xs)";
    let (_, report) = json_spec(source, &["--only", "f"]);
    let implementation = &report["implementation"];
    assert_eq!(
        implementation["successful_returns"]["status"],
        "conditional"
    );
    assert_eq!(
        implementation["successful_returns"]["scope"],
        "assumed_contracts"
    );
    assert_eq!(implementation["checked_failures"]["status"], "blocked");
    assert_eq!(implementation["termination"]["status"], "blocked");
    assert_eq!(
        implementation["dependencies"],
        serde_json::json!([{"module": "-", "definition": "helper"}])
    );
    assert_eq!(implementation["body_returns_observed"], 0);

    let (_, report) = json_spec(
        &source.replace("← helper(xs)", "← helper(helper(xs))"),
        &["--only", "f"],
    );
    assert_eq!(
        report["implementation"]["successful_returns"]["status"],
        "blocked"
    );
    assert_eq!(
        report["implementation"]["dependencies"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn json_checked_formula_can_fail_without_a_body() {
    let (_, report) = json_spec(include_str!("../examples/specs/report.tes"), &[]);
    assert_eq!(report["domain"]["status"], "witnessed");
    assert_eq!(report["existence"]["status"], "refuted");
    assert_eq!(report["determination"]["status"], "blocked");
    assert_eq!(
        report["implementation"]["successful_returns"]["status"],
        "missing"
    );
}

#[test]
fn json_rank_ambiguity_has_universal_existence_and_concrete_disagreement() {
    let (_, report) = json_spec(include_str!("../examples/specs/median.tes"), &[]);
    assert_eq!(report["domain"]["status"], "witnessed");
    assert_eq!(report["existence"]["status"], "proved");
    assert_eq!(report["existence"]["scope"], "admitted_domain");
    assert_eq!(report["determination"]["status"], "refuted");
    assert_eq!(report["determination"]["scope"], "concrete_input");
    assert_eq!(report["determination"]["witness"]["first"]["result"], 0);
    assert_eq!(report["determination"]["witness"]["second"]["result"], 1);
}

#[test]
fn json_includes_result_length_from_a_supported_signature() {
    let source = "f(xs: Vec Int n) → Vec Int 0\n  spec\n    ensures nondecreasing result\n  ← ?";
    let (ok, report) = json_spec(source, &[]);
    assert!(ok);
    assert_eq!(report["existence"]["status"], "proved");
    assert_eq!(report["determination"]["status"], "proved");
}

#[test]
fn json_reports_resolved_import_origin_for_conditional_forwarding() {
    use std::{fs, process::Command};
    let temp = tempfile::tempdir().unwrap();
    let dependency = temp.path().join("dep.tes");
    fs::write(
        &dependency,
        "pub helper(xs)\n  spec\n    requires length xs ≥ 1\n    ensures length result = 1\n  ← ?",
    )
    .unwrap();
    let entry = temp.path().join("entry.tes");
    let caller = "\
use dep (helper as short)
main(xs)
  spec
    requires length xs ≥ 1
    ensures length result = 1
  ← short(xs)";
    let run = |source: &str| {
        fs::write(&entry, source).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_tessera"))
            .args(["spec", "--json"])
            .arg(&entry)
            .output()
            .unwrap();
        serde_json::from_slice::<serde_json::Value>(&out.stdout).unwrap()
    };
    let report = run(caller);
    assert_eq!(
        report["implementation"]["successful_returns"]["status"],
        "conditional"
    );
    assert_eq!(
        report["implementation"]["dependencies"],
        serde_json::json!([{
            "module": dependency.canonicalize().unwrap(), "definition": "helper"
        }])
    );
    let report = run(&caller.replace("length xs ≥ 1", "length xs ≥ 0"));
    assert_eq!(
        report["implementation"]["successful_returns"]["status"],
        "blocked"
    );
}
