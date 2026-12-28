use std::{fs, process::Command};
use tessera::language::Language;

fn cli(source: &str, input: &str, subcommand: &str) -> Result<String, String> {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("main.tes"), source).unwrap();
    fs::write(dir.path().join("input"), input).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_tessera"));
    command
        .current_dir(dir.path())
        .args([subcommand, "main.tes"]);
    if matches!(subcommand, "run" | "inspect") {
        command.arg("input");
    }
    let output = command.output().unwrap();
    if output.status.success() {
        Ok(String::from_utf8(output.stdout).unwrap())
    } else {
        Err(String::from_utf8(output.stderr).unwrap())
    }
}

#[test]
fn nominal_matches_bind_in_guards_and_select_lazy_product_results() {
    let source = "\
type Choice ← Left(Int) | Right(Bool)
pick(x: Choice) → (Int, Bool) ← match x
  Left(x) if x > 0 → (x, true)
  Left(x) →
    local ← 0 - x
    (local, false)
  Right(x) →
    local ← match x
      true → 42
      false → quotient(1, 0)
    (local, x)
main(x: Int) → (Int, Bool) ← pick(if x = 0 then Right(true) else Left(x))
";
    for (input, result) in [
        ("9", "(9, true)"),
        ("-7", "(7, false)"),
        ("0", "(42, true)"),
    ] {
        assert_eq!(
            cli(source, input, "run").unwrap().trim(),
            format!("⟨result: {result}⟩")
        );
    }
    let trace = cli(source, "0", "inspect").unwrap();
    assert!(trace.contains("(42, true)"));
    assert!(cli(source, "", "type").unwrap().contains("lazy arms"));
    let formatted = tessera::format::format(source, Language::Today).unwrap();
    assert_eq!(
        cli(&formatted, "-7", "run").unwrap().trim(),
        "⟨result: (7, false)⟩"
    );
}

#[test]
fn nested_option_and_result_patterns_check_and_execute() {
    let source = "\
main(value: Result (Option Bool) Int) → Int ← match value
  Ok(Some(true)) → 1
  Ok(Some(false)) → 2
  Ok(None) → 3
  Err(code) → code
";
    for (input, expected) in [
        (r#"[{"ok":{"some":true}}]"#, 1),
        (r#"[{"ok":{"some":false}}]"#, 2),
        (r#"[{"ok":null}]"#, 3),
        (r#"[{"err":42}]"#, 42),
    ] {
        assert_eq!(
            cli(source, input, "run").unwrap().trim(),
            format!("⟨result: {expected}⟩")
        );
    }
    let missing = source.replace("  Ok(Some(false)) → 2\n", "");
    let error = cli(&missing, "", "type").unwrap_err();
    assert!(error.contains("missing Ok(Some(false))"), "{error}");
    let duplicate = format!("{source}  Err(_) → 4\n");
    let error = cli(&duplicate, "", "type").unwrap_err();
    assert!(error.contains("unreachable match arm"), "{error}");
    let wrong_sum = source.replace("Ok(None)", "None");
    let error = cli(&wrong_sum, "", "type").unwrap_err();
    assert!(
        error.contains("pattern None cannot match Result"),
        "{error}"
    );
}

#[test]
fn a_closure_in_a_match_arm_captures_that_arms_binding() {
    let source = "\
type Choice ← Left(Int) | Right
step(x) ← x + 1
main(x: Int) → Int ←
  match if x = 0 then Right else Left(x)
    Left(x) →
      add ← y ↦ step(x + y)
      add(2)
    Right → 7
";
    assert_eq!(cli(source, "10", "run").unwrap().trim(), "⟨result: 13⟩");
    assert_eq!(cli(source, "0", "run").unwrap().trim(), "⟨result: 7⟩");
}

#[test]
fn pattern_matrix_finds_nested_witnesses_and_combined_subsumption() {
    let prefix = "\
type Choice ← Left(⟨flag: Bool ∥ code: Int[0..3]⟩) | Right
main(x) : Bool → Int ←
  match if x then Right else Left(⟨flag: false ∥ code: toInt[0..3](3)⟩)
";
    let arms = "    Left(⟨flag: true ∥ code: _⟩) → 0
    Left(⟨flag: false ∥ code: 0..2⟩) → 1
    Right → 2
";
    let error = cli(&format!("{prefix}{arms}"), "", "type").unwrap_err();
    assert!(
        error.contains("missing Left(⟨flag: false, code: 3⟩)"),
        "{error}"
    );
    let arms = format!("{arms}    Left(⟨flag: false ∥ code: 3⟩) → 3\n");
    assert_eq!(
        cli(&format!("{prefix}{arms}"), "false", "run")
            .unwrap()
            .trim(),
        "⟨result: 3⟩"
    );
    let error = cli(&format!("{prefix}{arms}    Left(_) → 4\n"), "", "type").unwrap_err();
    assert!(
        error.contains("line 8") && error.contains("unreachable match arm"),
        "{error}"
    );
}

#[test]
fn checks_guard_types_binding_scope_and_opaque_boundaries() {
    for (arms, expected) in [
        ("    true if true → 1\n    false → 2\n", "missing true"),
        ("    value if 1 → 1\n    _ → 2\n", "guard needs a Bool"),
        ("    true → 1\n    false → false\n", "common arm type"),
        (
            "    true → 1\n    bound if bound → 2\n    false → bound\n",
            "unknown",
        ),
    ] {
        let source = format!("main(x) : Bool → Int ←\n  match x\n{arms}");
        let error = cli(&source, "", "type").unwrap_err();
        assert!(error.contains(expected), "{error}");
    }
    let repeated = "\
main(x: Bool) → Bool ←
  match (x, x)
    (same, same) → same
";
    assert!(
        cli(repeated, "", "type")
            .unwrap_err()
            .contains("repeated pattern binder")
    );
    let opaque = "\
pub opaque type Token ← Alpha | Beta
main(x: Bool) → Int ←
  match if x then Alpha else Beta
    Alpha → 1
    Beta → 2
";
    assert_eq!(cli(opaque, "false", "run").unwrap().trim(), "⟨result: 2⟩");
}

#[test]
fn full_integer_ranges_do_not_enumerate_or_overflow() {
    let source = "\
main(x: I64) → Int ←
  match x
    -9223372036854775808..-1 → -1
    0..9223372036854775807 → 1
";
    assert_eq!(
        cli(source, "-9223372036854775808", "run").unwrap().trim(),
        "⟨result: -1⟩"
    );
    assert_eq!(
        cli(source, "9223372036854775807", "run").unwrap().trim(),
        "⟨result: 1⟩"
    );
}

/// An Int will have any size (bn-1rkna), so all numbers of 64 bits do not
/// cover it. Its bounds do, and so does a last arm for the rest.
#[test]
fn numbers_alone_do_not_cover_an_int() {
    let all = "-9223372036854775808..-1 → -1\n    0..9223372036854775807 → 1\n";
    let fix =
        "an Int has no largest value, so numbers alone cannot cover it: end with an arm `_ → …`";
    for (ty, arms, missing) in [
        ("Int", all.to_owned(), "missing _;"),
        (
            "Option Int",
            "None → 0\n    Some(-9223372036854775808..9223372036854775807) → 1\n".into(),
            "missing Some(_);",
        ),
        (
            "Seq (Int, Bool)",
            "[(-9223372036854775808..9223372036854775807, _), ..] → 1\n    [] → 0\n".into(),
            "missing [(_, false)];",
        ),
    ] {
        let source = format!("main(x) : {ty} → Int ←\n  match x\n    {arms}");
        let error = cli(&source, "", "type").unwrap_err();
        assert!(error.contains(missing) && error.contains(fix), "{error}");
        let fixed = format!("{source}    _ → 2\n");
        cli(&fixed, "", "type").unwrap();
    }
    // A number that is missing is still named, and needs no advice.
    let error = cli("main(x: Int) → Int ←\n  match x\n    0 → 1\n", "", "type").unwrap_err();
    assert!(error.contains("missing -9223372036854775808"), "{error}");
    assert!(!error.contains(fix), "{error}");
    for ty in ["Int[-9223372036854775808..9223372036854775807]", "I64"] {
        let source = format!("main(x) : {ty} → Int ←\n  match x\n    {all}");
        cli(&source, "", "type").unwrap();
    }
}
