use std::{fs, path::Path, process::Command};
use tessera::{
    FailureClass,
    composite::Program,
    modules::{EffectBindings, EffectGrants, Project, VirtualProvider},
    observe::{
        CapturePolicy, Classification, Grant::Metadata, Mode, coverage::OrderedScalarCoverage,
    },
    types::describe,
};

const SENTINEL: &str = "synthetic-fixture-value";

#[test]
fn comparison_keying_and_serialization_reject_nested_secret_types() {
    for (input, result, body, operation) in [
        ("⟨item: (Int, Secret String)⟩", "Bool", "x = x", "equality"),
        ("(Int, Secret Int)", "Bool", "x < x", "order"),
        (
            "Seq (Secret Int)",
            "Seq (Secret Int)",
            "distinct(x)",
            "distinct",
        ),
        (
            "Map Int (⟨nested: Seq (Secret String)⟩)",
            "String",
            "serializeSorted(x)",
            "serializeSorted",
        ),
        ("(Secret Int,)", "Bool", "equalEach(x, x)", "equalEach"),
        ("Secret Bool", "Int", "if x then 1 else 2", "if"),
        (
            "(Bool, Secret Int)",
            "Int",
            "match x\n  (true, _) → 1\n  (false, _) → 0",
            "match",
        ),
    ] {
        let source = format!("f : {input} → {result}\nf(x) ← {body}");
        let error = describe(&source).unwrap_err();
        assert!(
            error.contains(operation) && error.contains("Secret"),
            "{error}"
        );
    }
    let source = "f : Map (Secret Int) String → Unit\nf(x) ← ()";
    assert!(describe(source).unwrap_err().contains("not a hashable key"));
}

#[test]
fn length_does_not_make_a_classified_collection_public() {
    for (result, expression, diagnostic) in [
        ("Int", "amount", "result cannot disclose Secret"),
        (
            "⟨count: Int⟩",
            "⟨count: amount⟩",
            "result cannot disclose Secret",
        ),
        ("Bool", "item.count = 0", "equality cannot disclose Secret"),
        (
            "String",
            "f\"count {item.count}\"",
            "interpolation cannot disclose Secret",
        ),
    ] {
        let source = format!(
            "f : Seq (Secret String) → {result}\nf(x) ←\n  amount ← length(x)\n  item ← ⟨count: amount⟩\n  {expression}"
        );
        let error = describe(&source).unwrap_err();
        assert!(error.contains(diagnostic), "{error}");
    }
    let source = "f : ⟨first: Secret String ∥ title: String⟩ → String\nf(x) ← f\"{x.first}\"";
    assert!(
        describe(source)
            .unwrap_err()
            .contains("interpolation cannot disclose Secret")
    );

    let program = Program::parse("f : () → (Seq (Secret String),)\nf() ← ([],)").unwrap();
    let error = program.run_scalars("", false).unwrap_err();
    assert!(
        error
            .message
            .contains("result formatting cannot disclose Secret")
    );
}

#[test]
fn a_json_argument_cannot_supply_a_secret_even_when_ignored() {
    let program = Program::parse("f : (Secret String,) → Int\nf(x) ← 1").unwrap();
    for inspect in [false, true] {
        let failure = program
            .run_scalars(&format!(r#"[["{SENTINEL}"]]"#), inspect)
            .unwrap_err();
        let (class, operation) = if inspect {
            (FailureClass::Diagnostic, "inspect")
        } else {
            (FailureClass::Precondition, "input")
        };
        assert_eq!(failure.class, class);
        assert_eq!(failure.operation.as_deref(), Some(operation));
        assert!(!failure.to_string().contains(SENTINEL));
        assert!(failure.message.contains(if inspect {
            "inspection"
        } else {
            "JSON arguments"
        }));
    }
}

#[test]
fn classified_sum_payloads_cannot_be_inspected_or_supplied_as_input() {
    for ty in [
        "Option (Secret String)",
        "Result (Secret String) Int",
        "Result Int (Option (Secret String))",
    ] {
        let program = Program::parse(&format!("f : {ty} → Int\nf(x) ← 1")).unwrap();
        for (inspect, operation) in [(true, "inspect"), (false, "input")] {
            let failure = program.run_scalars(SENTINEL, inspect).unwrap_err();
            assert_eq!(failure.operation.as_deref(), Some(operation), "{failure}");
            assert!(!failure.to_string().contains(SENTINEL));
        }
    }
}

#[test]
fn classified_sums_cannot_drive_match_propagation_or_callback_control() {
    for (source, expected) in [
        (
            "f : Option (Secret Int) → Int\nf(x) ← match x\n  None → 0\n  Some(_) → 1",
            "match cannot disclose Secret",
        ),
        (
            "f : Result Int (Secret Int) → Int\nf(x) ← match x\n  Ok(_) → 0\n  Err(_) → 1",
            "match cannot disclose Secret",
        ),
        (
            "f : Result Int (Secret Int) → Result Int (Secret Int)\nf(x) ← Ok(x?)",
            "? cannot disclose Secret",
        ),
        (
            "f : Result (Option (Secret Int)) Int → Result Int Int\nf(x) ←\n  _ ← x?\n  Ok(1)",
            "? cannot disclose Secret",
        ),
        (
            "f : Result Int (Secret Int) → Result Int Int\nf(x) ← x → mapErr(e ↦ 1)",
            "mapErr cannot disclose Secret",
        ),
        (
            "f : Option (Secret Int) → Secret Int\nf(x) ← getOr(x, 0)",
            "getOr cannot disclose Secret",
        ),
    ] {
        let error = Program::parse(source).err().expect(source);
        assert!(error.contains(expected), "{error}");
    }
}

#[test]
fn nested_classified_sums_cannot_escape_through_declared_results() {
    let source = "f : () → Result (Option (Secret Int)) (Secret Int)\nf() ← Ok(None)";
    let program = Program::parse(source).unwrap();
    let failure = program.run_scalar_entry("").unwrap_err();
    assert_eq!(failure.operation.as_deref(), Some("result"));
    assert!(failure.message.contains("cannot disclose Secret"));
    let failure = program.run_scalars("", true).unwrap_err();
    assert_eq!(failure.operation.as_deref(), Some("inspect"));

    let source = "f : Seq (Secret String) → Result (Option Int) Int\nf(x) ← Ok(Some(length(x)))";
    let error = Program::parse(source).err().unwrap();
    assert!(error.contains("result cannot disclose Secret"), "{error}");
}

#[test]
fn interpolation_formats_public_fields_and_escaped_braces() {
    let source = "f : ⟨n: Int ∥ label: String⟩ → String\nf(x) ← f\"{{{x.n}}}: {x.label}\"";
    let program = Program::parse(source).unwrap();
    let (output, _) = program
        .run_scalars(r#"[{"n":7,"label":"hi"}]"#, false)
        .unwrap();
    assert_eq!(output, r#"⟨result: "{7}: hi"⟩"#);
}

#[test]
fn interpolation_of_a_lexical_capture_preserves_classification() {
    let source = "f : ⟨name: String ∥ count: Int⟩ → String
f(record) ←
  render ← () ↦ f\"{record.name}: {record.count}\"
  render()";
    let program = Program::parse(source).unwrap();
    assert_eq!(
        program
            .run_scalars(r#"[{"name":"item","count":3}]"#, false)
            .unwrap()
            .0,
        r#"⟨result: "item: 3"⟩"#
    );
    let classified = source.replace("name: String", "name: Secret String");
    let error = describe(&classified).unwrap_err();
    assert!(
        error.contains("interpolation cannot disclose Secret"),
        "{error}"
    );
}

#[test]
fn provider_can_return_public_data_but_inspection_and_coverage_cannot_observe_secret_slots() {
    let entry = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/secret-data/entry.tes");
    let project = Project::load(&entry).unwrap();
    assert!(project.warnings().next().is_none());
    let linked = project.link().unwrap();
    let plan = linked.ordered_plan().unwrap().unwrap();
    let grants = EffectGrants::default().read("public");
    let mut world = VirtualProvider::default().with_file("public", SENTINEL);
    let mut bindings = EffectBindings::new(&mut world, &grants, &grants, &grants);
    for reference in [false, true] {
        let mut run = |inspect| {
            if reference {
                plan.reference(r#"["public"]"#, inspect, &mut bindings)
            } else {
                plan.run(r#"["public"]"#, inspect, &mut bindings)
            }
        };
        let error = run(true).unwrap_err();
        assert!(error.message.contains("inspection") && !error.to_string().contains(SENTINEL));
        assert_eq!(
            run(false).unwrap().0,
            format!("⟨result: Ok(\"{SENTINEL}\")⟩")
        );
    }
    let policy = CapturePolicy::new(Metadata, Metadata, Metadata, Metadata);
    let error = OrderedScalarCoverage::new(&plan, Mode::Optimized, policy, Classification::Public)
        .err()
        .unwrap();
    assert!(error.contains("coverage cannot disclose Secret"));
}

#[test]
fn linked_aliases_cannot_downgrade_a_secret_at_a_helper_boundary() {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("entry.tes");
    fs::write(
        dir.path().join("library.tes"),
        include_str!("fixtures/secret-data/library.tes"),
    )
    .unwrap();
    for (source, diagnostic) in [
        (
            "use library (empty, count)\npub main() : () → Int ← count(empty())",
            "result cannot disclose Secret",
        ),
        (
            "use library (empty, count)\npublicValue(x) : Int → Int ← x\nmain() : () → Int ← publicValue(count(empty()))",
            "type ascription cannot erase a Secret classification",
        ),
        (
            "use library (empty, count)\npub leak(x) ← count(empty())\nmain(x) ← x",
            "requires an explicit signature",
        ),
        (
            "use library (empty, count)\nuse std.io (tryPrint)\nmain() : () → Result Unit IOError ← tryPrint(count(empty()))",
            "tryPrint cannot disclose Secret",
        ),
    ] {
        fs::write(&entry, source).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_tessera"))
            .arg("type")
            .arg(&entry)
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        let error = String::from_utf8(output.stderr).unwrap();
        assert!(error.contains(diagnostic), "{error}");
    }
}

#[test]
fn opacity_and_recursive_nominal_payloads_do_not_hide_classification() {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("entry.tes");
    fs::write(
        &entry,
        "type PrivateRows ← Seq (Secret String)\n\
         pub opaque type Parent ← Parent(Seq Child)\n\
         type Child ← Recur(Seq Parent) | Payload(PrivateRows)\n\
         main() : () → Parent ← Parent([])",
    )
    .unwrap();
    let linked = Project::load(&entry).unwrap().link().unwrap();
    let program = linked.composite_program().unwrap();
    assert!(
        program
            .run_scalars("", false)
            .unwrap_err()
            .message
            .contains("result formatting cannot disclose Secret")
    );
}

#[test]
fn classified_results_fail_before_provider_effects() {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("entry.tes");
    fs::write(
        &entry,
        r#"use std.io (tryPrint)
main() : () → ⟨result: Seq (Secret String)⟩ ←
  _ ← tryPrint("synthetic-fixture-value")
  ⟨result: []⟩
"#,
    )
    .unwrap();
    let linked = Project::load(&entry).unwrap().link().unwrap();
    let plan = linked.ordered_plan().unwrap().unwrap();
    let grants = EffectGrants::default().stdout();
    let mut provider = VirtualProvider::default();
    let mut bindings = EffectBindings::new(&mut provider, &grants, &grants, &grants);
    let error = plan.run_entry("", false, &mut bindings).unwrap_err();
    assert_eq!(error.class, FailureClass::Diagnostic);
    assert_eq!(error.operation.as_deref(), Some("result"));
    assert!(!error.to_string().contains(SENTINEL));
    assert!(provider.stdout().is_empty());
}

#[test]
fn classified_result_in_an_error_arm_is_rejected_before_effects_or_error_formatting() {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("entry.tes");
    fs::write(
        dir.path().join("library.tes"),
        include_str!("fixtures/secret-data/library.tes"),
    )
    .unwrap();
    fs::write(
        &entry,
        "use library (empty, count)\n\
         use std.io (tryPrint)\n\
         main() : () → Result Unit (Option (Secret Int)) ←\n  \
           _ ← discard(tryPrint(\"must not dispatch\"))\n  \
           Err(Some(count(empty())))\n",
    )
    .unwrap();
    let linked = Project::load(&entry).unwrap().link().unwrap();
    let plan = linked.ordered_plan().unwrap().unwrap();
    let grants = EffectGrants::default().stdout();
    let mut provider = VirtualProvider::default();
    let mut bindings = EffectBindings::new(&mut provider, &grants, &grants, &grants);
    let error = plan.run_entry("", false, &mut bindings).unwrap_err();
    assert_eq!(error.class, FailureClass::Diagnostic);
    assert_eq!(error.operation.as_deref(), Some("result"));
    assert_eq!(
        error.message,
        "result formatting cannot disclose Secret data"
    );
    assert!(provider.stdout().is_empty());
}

#[test]
fn cli_diagnostics_reject_classified_input_without_opening_it_or_exporting() {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("entry.tes");
    let input = dir.path().join(SENTINEL);
    let executable = dir.path().join("native");
    fs::write(&entry, "main(x) : Secret String → Int ← 1").unwrap();
    let tessera = || Command::new(env!("CARGO_BIN_EXE_tessera"));
    for (command, operation, class) in [
        ("run", "input", "precondition"),
        ("inspect", "inspect", "diagnostic"),
    ] {
        let output = tessera()
            .arg(command)
            .arg(&entry)
            .arg(&input)
            .arg("--json")
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        let diagnostic: serde_json::Value = serde_json::from_slice(&output.stderr).unwrap();
        assert_eq!(diagnostic["operation"], operation);
        assert_eq!(diagnostic["class"], class);
        assert!(!diagnostic.to_string().contains(SENTINEL));
    }
    let output = tessera()
        .args(["build", "--backend", "rust"])
        .arg(&entry)
        .arg("-o")
        .arg(&executable)
        .arg("--json")
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(!executable.exists());
    let diagnostic: serde_json::Value = serde_json::from_slice(&output.stderr).unwrap();
    assert!(
        diagnostic["message"]
            .as_str()
            .unwrap()
            .contains("Secret data")
    );
    let training = tessera()
        .arg("build")
        .arg(&entry)
        .arg("-o")
        .arg(&executable)
        .arg("--train")
        .arg(&input)
        .arg("--json")
        .output()
        .unwrap();
    assert!(!training.status.success());
    assert!(!executable.exists());
    let diagnostic: serde_json::Value = serde_json::from_slice(&training.stderr).unwrap();
    assert!(!diagnostic.to_string().contains(SENTINEL));

    let policy = CapturePolicy::new(Metadata, Metadata, Metadata, Metadata);
    let program = Program::parse("f : Secret String → Int\nf(x) ← 1").unwrap();
    let error =
        tessera::observe::coverage::ScalarCoverage::new(&program, policy, Classification::Public)
            .err()
            .unwrap();
    assert!(error.contains("coverage cannot disclose Secret"));
}
