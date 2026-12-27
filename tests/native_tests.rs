use std::{fs, path::Path, process::Command};
use tessera::modules::{Project, TestDeclarationId, TestRowId, parse};

fn put(root: &Path, file: &str, text: &str) {
    let path = root.join(file);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn cli(root: &Path, args: &[&str]) -> Result<String, String> {
    let output = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .current_dir(root)
        .args(args)
        .output()
        .unwrap();
    if output.status.success() {
        Ok(String::from_utf8(output.stdout).unwrap())
    } else {
        Err(String::from_utf8(output.stderr).unwrap())
    }
}

const MANIFEST: &str = "[package]\nname = 'stats'\nversion = '1.0.0'\n";
const LIB: &str = "secret(xs) ← sum(xs)\npub total(xs) ← secret(xs)\n";

#[test]
fn generates_spec_tests_from_linked_requirements_and_guarantees() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    put(root, "tessera.toml", MANIFEST);
    put(
        root,
        "src/lib.tes",
        r#"use self.ops (total)

measure(values: Vec Int size) → Int
  spec
    requires size ≥ 1
    ensures result sum-of values
  ← total(values)

untouched(values)
  spec
    ensures result nondecreasing
  ← ?
"#,
    );
    put(root, "src/ops.tes", "pub total(xs) ← sum(xs)\n");
    assert!(
        cli(root, &["test", "--spec"])
            .unwrap_err()
            .contains("ambiguous")
    );
    let args = ["test", "--spec", "--only", "measure", "--json"];
    let first = cli(root, &args).unwrap();
    assert_eq!(first, cli(root, &args).unwrap());
    let report: serde_json::Value = serde_json::from_str(&first).unwrap();
    assert_eq!(report["suite"], "spec");
    assert_eq!(report["module"], "src/lib.tes");
    assert_eq!(report["status"], "passed");
    assert_eq!(report["generator"]["kind"], "exhaustive_int_vector");
    assert_eq!(report["generator"]["version"], 1);
    assert_eq!(report["max_length"], 4);
    assert_eq!(report["draws"], 1_555);
    assert_eq!(report["invalid_inputs"], 1);
    let returned = report["successful_returns"].as_u64().unwrap();
    // No sum is too large, also of draws at the ends of 64 bits.
    assert_eq!(report["checked_failures"]["arithmetic"], 0);
    assert_eq!(returned, 1_554);
    assert_eq!(report["vacuous_inputs"], 0);
    assert_eq!(report["guarantees"][0]["passed"], returned);
    assert_eq!(report["guarantees"][0]["line"], 6);
    assert!(!first.contains(root.to_str().unwrap()));
    assert_eq!(
        cli(root, &["test", "--list", "--json"]).unwrap().trim(),
        "[]"
    );

    put(
        root,
        "src/blocked.tes",
        "use super.ops (missing)\nblocked(values)\n  spec\n    ensures result nondecreasing\n  ← missing(values)\n",
    );
    put(
        root,
        "src/ops.tes",
        "pub total(xs) ← sum(xs)\npub missing(xs) ← ?\n",
    );
    for (path, name) in [("src/lib.tes", "untouched"), ("src/blocked.tes", "blocked")] {
        let error = cli(root, &["test", "--spec", path, "--only", name, "--json"]).unwrap_err();
        assert!(error.contains("has no implementation"), "{error}");
    }
}

#[test]
fn reports_distinct_spec_test_outcomes() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    put(
        root,
        "outcomes.tes",
        r#"wrong(values)
  spec
    ensures result.ordered nondecreasing
    ensures length result.prefix = 1
  ← ⟨ordered: values ∥ prefix: values⟩

unreached(values)
  spec
    requires length values ≥ 5
    ensures result nondecreasing
  ← values

alwaysFails(values)
  spec
    ensures result nondecreasing
  ← values → take(5)

miscounted(values)
  spec
    requires length values = 2
    ensures result sum-of values
  ← length(values)

guard(values)
  spec
    requires length values ≥ 1
  ← values

callsGuard(values)
  spec
    ensures result permutation-of values
  ← guard(values)
"#,
    );
    let report = |name| {
        let output = Command::new(env!("CARGO_BIN_EXE_tessera"))
            .current_dir(root)
            .args(["test", "--spec", "outcomes.tes", "--only", name, "--json"])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1));
        assert!(
            output.stderr.is_empty(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap()
    };
    let wrong = report("wrong");
    assert_eq!(wrong["status"], "failed");
    assert_eq!(wrong["guarantees"][1]["first_failure_draw"], 0);
    assert!(wrong["guarantees"][0]["violated"].as_u64().unwrap() > 0);
    assert_eq!(wrong["guarantees"][1]["violated"], 1_549);
    assert!(wrong["checked_failures"]["postcondition"].as_u64().unwrap() > 0);

    let unreached = report("unreached");
    assert_eq!(unreached["status"], "inconclusive");
    assert_eq!(unreached["invalid_inputs"], 1_555);
    assert_eq!(unreached["vacuous_inputs"], 0);
    assert_eq!(unreached["guarantees"][0]["passed"], 0);

    let always_fails = report("alwaysFails");
    assert_eq!(always_fails["status"], "inconclusive");
    assert_eq!(always_fails["invalid_inputs"], 0);
    assert_eq!(always_fails["successful_returns"], 0);
    assert_eq!(always_fails["checked_failures"]["bounds"], 1_555);
    assert_eq!(always_fails["vacuous_inputs"], 1_555);

    // The sum in the clause is defined for every draw.
    let miscounted = report("miscounted");
    let failures = &miscounted["checked_failures"];
    assert_eq!(failures["predicate_evaluation"], 0);
    assert_eq!(failures["arithmetic"], 0);
    assert!(failures["postcondition"].as_u64().unwrap() > 0);
    assert_eq!(miscounted["vacuous_inputs"], 0);
    assert_eq!(
        miscounted["guarantees"][0]["violated"],
        failures["postcondition"]
    );

    let guard = report("guard");
    assert_eq!(guard["status"], "inconclusive");
    assert_eq!(guard["successful_returns"], 1_554);
    assert_eq!(guard["guarantees"], serde_json::json!([]));

    let error = cli(
        root,
        &["test", "--spec", "outcomes.tes", "--only", "callsGuard"],
    )
    .unwrap_err();
    assert!(
        error.contains("guard: helper contracts: cannot establish"),
        "{error}"
    );
}

#[test]
fn lists_selected_package_and_resolves_private_colocated_helpers() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    put(
        root,
        "tessera.toml",
        &format!("{MANIFEST}\n[dependencies]\nupstream = {{path = 'vendor'}}\n"),
    );
    put(root, "vendor/tessera.toml", MANIFEST);
    put(
        root,
        "vendor/src/lib.tes",
        "pub fromDep(xs) ← sum(xs)\ntest \"broken dependency suite\"\n  [missing\n",
    );
    put(root, "tests/nested/tessera.toml", MANIFEST);
    put(
        root,
        "tests/nested/src/lib.tes",
        "not a source in this package",
    );
    put(
        root,
        "src/lib.tes",
        &format!(
            "{LIB}## Private access.\n\
             test \"private # helper\"\n  assert secret([3]) = 3\n\
             property \"same length\"\n  for xs : Vec Int n, k : Int\n    requires k ≥ 0\n    assert length(xs) = n\n"
        ),
    );
    put(
        root,
        "src/extra/mod.tes",
        "helper(xs) ← sum(xs)\ntest helper\n  \"singleton\": [2] ⇒ 2\n  [1, 2] ⇒ 3\n",
    );
    put(
        root,
        "tests/public.tes",
        "use package as api\nuse upstream (fromDep)\n\
         test api.total\n  [2, 3] ⇒ fromDep([2, 3])\n",
    );

    let suite = Project::discover_tests(root).unwrap();
    assert_eq!(suite.cases.len(), 5);
    assert_eq!(suite.cases[0].id.module, "src/extra");
    assert_eq!(
        suite.cases[0].id.row,
        Some(TestRowId::Label("singleton".into()))
    );
    assert_eq!(suite.cases[1].id.row, Some(TestRowId::Ordinal(2)));
    assert_eq!(
        suite.cases[2].id.declaration,
        TestDeclarationId::Test("private # helper".into())
    );
    assert_eq!(
        suite.cases[2].references[0].target.definition.as_deref(),
        Some("secret")
    );
    assert_eq!(
        suite.cases[3].id.declaration,
        TestDeclarationId::Property("same length".into())
    );
    assert!(suite.cases[3].references.is_empty());
    let property = &suite.project.files[&root.join("src/lib.tes")].module.tests[1];
    assert_eq!(property.generators[0].name.text, "xs");
    assert_eq!(property.generators[0].ty.text, "Vec Int n");
    assert_eq!(property.generators[1].name.text, "k");
    assert_eq!(
        suite.cases[4]
            .target
            .as_ref()
            .unwrap()
            .definition
            .as_deref(),
        Some("total")
    );
    assert_eq!(
        suite.cases[4].references[0].target.definition.as_deref(),
        Some("fromDep")
    );

    let ids = cli(root, &["test", "--list", "--json"]).unwrap();
    assert_eq!(
        ids,
        cli(
            &root.join("src"),
            &["test", "../tests/public.tes", "--json", "--list"]
        )
        .unwrap()
    );
    assert!(!ids.contains(root.to_str().unwrap()));
    let before = fs::read_to_string(root.join("src/extra/mod.tes")).unwrap();
    put(
        root,
        "src/extra/mod.tes",
        &format!(
            "# shift declarations\r\n\r\n{}",
            before.replace('\n', "\r\n")
        ),
    );
    assert_eq!(ids, cli(root, &["test", "--list", "--json"]).unwrap());
}

#[test]
fn external_tests_can_only_import_exported_apis() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    put(root, "tessera.toml", MANIFEST);
    put(root, "src/lib.tes", LIB);
    put(root, "src/internal.tes", "pub extra(xs) ← sum(xs)\n");
    for (source, message) in [
        (
            "use package (secret)\ntest secret\n  [1] ⇒ 1\n",
            "private name 'secret'",
        ),
        (
            "use package as api\ntest api.secret\n  [1] ⇒ 1\n",
            "private name 'secret'",
        ),
        (
            "use package as api\ntest \"private reference\"\n  assert api.secret([1]) = 1\n",
            "private name 'secret'",
        ),
        (
            "use package.internal (extra)\ntest extra\n  [1] ⇒ 1\n",
            "no export 'internal'",
        ),
        (
            "use internal (extra)\ntest extra\n  [1] ⇒ 1\n",
            "external test imports",
        ),
    ] {
        put(root, "tests/check.tes", source);
        let err = cli(root, &["test", "--list"]).unwrap_err();
        assert!(err.contains(message), "{err}");
    }
}

#[test]
fn production_does_not_resolve_or_emit_test_code() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    put(root, "tessera.toml", MANIFEST);
    put(root, "src/lib.tes", LIB);
    put(
        root,
        "src/main.tes",
        "use package (total)\nmain(xs) ← total xs\n\
         ## This documentation exists only in tests.\n\
         test \"not production\"\n  local ← unknown(xs)\n  assert local = \"unterminated\n",
    );
    put(root, "tests/broken.tes", "not a module\n");
    put(root, "input.txt", "2 3\n");
    let graph = Project::load(root).unwrap().link().unwrap();
    assert!(!graph.source.contains("unknown"));
    assert!(!graph.source.contains("not production"));
    assert_eq!(
        cli(root, &["run", ".", "input.txt"]).unwrap().trim(),
        "⟨result: 5⟩"
    );
    // Only `check` and `test` read the tests.
    let checked = cli(root, &["check", ".", "--no-lean"]).unwrap_err();
    assert!(checked.contains("main.tes:6:18: unterminated string"));
    assert!(checked.contains("tests/broken.tes"), "{checked}");
    cli(root, &["build", "--backend", "rust", ".", "-o", "binary"]).unwrap();
    assert!(
        cli(root, &["test", "--list"])
            .unwrap_err()
            .contains("unterminated string")
    );
    assert!(
        cli(root, &["run", "tests/broken.tes", "input.txt"])
            .unwrap_err()
            .contains("escapes package")
    );

    let code = "sumValues(xs) ← sum(xs)\n\
                test \"standalone case\"\n  assert missing([1]) = 1\n";
    assert_eq!(
        tessera::parse(code)
            .unwrap()
            .run(vec![2, 3], false)
            .unwrap(),
        "⟨result: 5⟩"
    );
}

#[test]
fn native_declarations_parse_labels_and_preserve_argument_shape() {
    let source = "pair(x, y) ← x\n\
                  test pair\n  \"a ⇒ # b\": ((1, 2),) ⇒ 1\n  (1, 2) ⇒ [\n    1, 2\n  ]\n\
                  ## A checked failure.\n\
                  test \"empty average\"\n  expectFailure(Precondition, () ↦ mean([]))\n";
    let parsed = parse("sample.tes", source).unwrap();
    let first = &parsed.tests[0];
    assert_eq!(first.rows[0].id, TestRowId::Label("a ⇒ # b".into()));
    assert_eq!(first.rows[0].arguments.text, "((1, 2),)");
    assert_eq!(first.rows[1].arguments.text, "(1, 2)");
    assert_eq!(first.rows[1].expected.text, "[\n    1, 2\n  ]");
    assert_eq!(parsed.tests[1].docs[0].text, "## A checked failure.");
    for (src, message) in [
        ("test x\n  1 ⇒\n", "expected arguments and expected value"),
        (
            "test x\n  \"a\": 1 ⇒ 2\n  \"\\u{61}\": 2 ⇒ 3\n",
            "duplicate table row label",
        ),
        (
            "test \"a\"\n  assert true\ntest \"\\u{61}\"\n  assert false\n",
            "duplicate native test declaration",
        ),
        ("pub test \"a\"\n  assert true\n", "cannot be public"),
        (
            "property \"a\"\n  assert true\n",
            "expected 'for' generators",
        ),
        (
            "property \"a\"\n  for x : Int, x : Int\n    assert x = x\n",
            "duplicate property generator",
        ),
        (
            "property \"a\"\n  for x\n    assert true\n",
            "expected a generator 'name : Type'",
        ),
    ] {
        let err = parse("sample.tes", src).unwrap_err();
        assert!(err.contains(message), "{err}");
    }
}

#[test]
fn standalone_discovery_preserves_contextual_definition_names() {
    let dir = tempfile::tempdir().unwrap();
    put(
        dir.path(),
        "example.tes",
        "test(xs) ← sum xs\nproperty\n  ← sum\ntest test\n  [2] ⇒ 2\n",
    );
    assert_eq!(
        cli(dir.path(), &["test", "example.tes", "--list"]).unwrap(),
        "src/example::test test [1]\n"
    );
}

#[test]
fn runs_unit_and_table_cases_with_real_results_and_typed_failures() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    put(root, "tessera.toml", MANIFEST);
    put(
        root,
        "src/lib.tes",
        "\
use std.test (expectFailure as fails, assertNear as near)
use std.stats (mean)
only(xs)
  spec
    requires length xs ≥ 1
  ← xs → take(1)
divide(xs) ← sum(xs) ÷ length(xs)
pub add(a, b) ← a + b
id(x) ← x
empty() ← []

test \"private helpers and checked calls\"
  xs ← [4, 8]
  assert only(xs) = [4]
  fails(Precondition, only, () ↦ only([]))
  fails(Arithmetic, divide, () ↦ divide([]))
  near(mean(xs), 6.0001, 0.001, 0)
  assert only(xs) = [4]

test only
  [2, 3] ⇒ [2]
  \"fresh\": [9] ⇒ [9]

test id
  ((1, 2),) ⇒ (1, 2)
  ((4,),) ⇒ (4,)

test empty
  () ⇒ []
",
    );
    put(
        root,
        "tests/public.tes",
        "\
use package as api
use std.test as checks
test api.add
  (3, 4) ⇒ 7
  (
    1,
    5,
  ) ⇒ 6
test \"relative tolerance\"
  checks.assertNear([100.0, 20.0], [100.1, 20.0], 0, 0.001)
",
    );
    let json = cli(root, &["test", "--json"]).unwrap();
    let summary: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(summary["suite"], "unit", "{json}");
    assert_eq!(summary["passed"], 9, "{json}");
    assert_eq!(summary["failed"], 0, "{json}");
    assert_eq!(
        json,
        cli(root, &["test", "tests/public.tes", "--json"]).unwrap()
    );
    assert!(!json.contains(root.to_str().unwrap()));
}

#[test]
fn reports_real_mismatches_and_never_accepts_the_wrong_failure() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    put(
        root,
        "checks.tes",
        "\
use std.test (assertNear)
prefix(xs) ← xs → take(2)
other(xs) ← xs → take(2)
identity(x) ← x
test \"worst floating point index\"
  assertNear([1.0, 2.0, 3.0], [1.25, 7.5, 2.5], 0.1, 0)
test \"unexpected checked failure\"
  assert prefix([]) = []
test \"wrong failure class\"
  expectFailure(Arithmetic, () ↦ prefix([]))
test \"wrong failure origin\"
  expectFailure(Bounds, other, () ↦ prefix([]))
test \"diagnostic does not match a checked failure\"
  expectFailure(Bounds, () ↦ prefix(1))
test \"failure outside the thunk\"
  resultBefore ← prefix([])
  expectFailure(Bounds, () ↦ prefix(resultBefore))
test identity
  \"arity\": (4, 5) ⇒ 4
  \"exact\": [0.1 + 0.2] ⇒ [0.3]
  \"incompatible\": 1 ⇒ true
  \"runs afterward\": 42 ⇒ 42
",
    );
    let output = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .current_dir(root)
        .args(["test", "checks.tes", "--json"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stderr.is_empty(), "{output:?}");
    let summary: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let text = String::from_utf8(output.stdout).unwrap();
    assert_eq!(summary["passed"], 1, "{text}");
    assert_eq!(summary["failed"], 9, "{text}");
    let cases = summary["cases"].as_array().unwrap();
    assert!(cases[0]["detail"].as_str().unwrap().contains("index [1]"));
    assert_eq!(cases[1]["failure"]["class"], "bounds");
    assert_eq!(cases[1]["failure"]["declaration"]["file"], "checks.tes");
    assert!(
        cases[2]["detail"]
            .as_str()
            .unwrap()
            .contains("expected Arithmetic, got Bounds")
    );
    assert!(
        cases[3]["detail"]
            .as_str()
            .unwrap()
            .contains("different declaration")
    );
    assert!(cases[4]["failure"].is_null());
    assert!(
        cases[5]["detail"]
            .as_str()
            .unwrap()
            .contains("unexpected Bounds")
    );
    assert!(
        cases[6]["detail"]
            .as_str()
            .unwrap()
            .contains("expects 1 argument(s), got 2")
    );
    assert!(
        cases[8]["detail"]
            .as_str()
            .unwrap()
            .contains("incompatible comparison types")
    );
}

#[test]
fn native_tests_destructure_and_project_checked_products() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    put(
        root,
        "products.tes",
        "stats(xs) ← ⟨items: (length(xs), sum(xs))⟩
test \"products\"
  result ← stats([1, 2, 3])
  ⟨items: (count, _)⟩ ← result
  assert count = 3
  assert result.items.1 = 6
  assert result.items = (3, 6)
",
    );
    let output = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .current_dir(root)
        .args(["test", "products.tes"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn a_work_budget_failure_does_not_spend_the_next_cases_budget() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut source = String::from("test \"bounded\"\n  branch0 ← (42,)\n");
    for i in 1..23 {
        let previous = i - 1;
        source.push_str(&format!(
            "  branch{i} ← (branch{previous}, branch{previous})\n"
        ));
    }
    source.push_str(
        "  assert true\n\
                     test \"runs with its own budget\"\n  assert true\n\
                     property \"explicitly unsupported\"\n  for x : Vec Int n\n    assert x = x\n",
    );
    put(root, "budget.tes", &source);
    let output = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .current_dir(root)
        .args(["test", "budget.tes"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(
        text.contains("case exhausted its 1000000-unit work budget"),
        "{text}"
    );
    assert!(
        text.contains("PASS src/budget::test \"runs with its own budget\""),
        "{text}"
    );
    assert!(
        text.ends_with("unit: 1 passed; 1 failed; 1 unsupported; 0 inconclusive\n"),
        "{text}"
    );
}

fn mutations(root: &Path, path: &str, code: i32) -> serde_json::Value {
    let output = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .current_dir(root)
        .args(["test", "--mutate", path, "--json"])
        .output()
        .unwrap();
    assert_eq!(
        output.status.code(),
        Some(code),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stderr.is_empty(), "{output:?}");
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn square_mutant_survives_two_but_three_kills_it() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for (fixture, source, code, status, cases) in [
        (
            "mutation-survives.tes",
            include_str!("../examples/mutation-survives.tes"),
            1,
            "surviving",
            1,
        ),
        (
            "mutation-killed.tes",
            include_str!("../examples/mutation-killed.tes"),
            0,
            "killed",
            2,
        ),
    ] {
        put(root, fixture, source);
        let report = mutations(root, fixture, code);
        assert_eq!(report, mutations(root, fixture, code));
        assert_eq!(report["suite"], "mutation");
        assert_eq!(report["baseline_cases"], cases);
        assert_eq!(report["counts"][status], 1);
        assert_eq!(report["mutants"].as_array().unwrap().len(), 1);
        let mutant = &report["mutants"][0];
        assert_eq!(mutant["site"]["file"], fixture);
        assert_eq!(mutant["status"], status);
        assert_eq!(mutant["original"], "multiply");
        assert_eq!(mutant["replacement"], "add");
        assert_eq!(mutant["affected_cases"], cases);
        if code == 0 {
            assert_eq!(mutant["case"]["row"]["value"], "three");
            assert!(
                mutant["detail"]
                    .as_str()
                    .unwrap()
                    .contains("actual 6, expected 9")
            );
        }
        assert_eq!(fs::read_to_string(root.join(fixture)).unwrap(), source);
        cli(root, &["test", fixture]).unwrap();
    }
}

#[test]
fn builds_each_site_alone_and_changes_all_its_inlined_occurrences() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let source = "\
square(x) ← x × x
cancel(x) ← square(x) − (x × x)
test \"multiple inlines\"
  assert square(2) = 4
  assert square(3) = 9
test \"cancellation\"
  assert cancel(3) = 0
  assert 3 * 3 = 9
";
    put(root, "isolation.tes", source);
    let report = mutations(root, "isolation.tes", 0);
    assert_eq!(report["counts"]["killed"], 3, "{report}");
    let sites = report["mutants"].as_array().unwrap();
    assert_eq!(sites.len(), 3);
    assert_eq!(sites[0]["affected_cases"], 2);
    assert!(
        sites[0]["detail"]
            .as_str()
            .unwrap()
            .starts_with("isolation.tes:5:"),
        "{report}"
    );
    for mutant in sites {
        let site = &mutant["site"];
        let line = source
            .lines()
            .nth(site["line"].as_u64().unwrap() as usize - 1)
            .unwrap();
        let start = site["start"].as_u64().unwrap() as usize;
        let end = site["end"].as_u64().unwrap() as usize;
        assert!(matches!(&line[start..end], "×" | "−"), "{report}");
    }
}

#[test]
fn distinguishes_typed_rejection_equivalence_and_runtime_budget() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut source = String::from(
        "\
identity(x) ← x + 0
ratio(x) ← x ÷ 2
expensive(x) ←
  start ← x ÷ (x - x)
  branch0 ← (start,)
",
    );
    for i in 1..23 {
        let previous = i - 1;
        source.push_str(&format!(
            "  branch{i} ← (branch{previous}, branch{previous})\n"
        ));
    }
    source.push_str(
        "  branch22
test identity
  7 ⇒ 7
test ratio
  3 ⇒ 1.5
test \"a failure skips work\"
  expectFailure(Arithmetic, expensive, () ↦ expensive(7))
property \"excluded\"
  for xs : Vec Int n, k : Int
    assert length(xs) = n
",
    );
    put(root, "outcomes.tes", &source);
    let report = mutations(root, "outcomes.tes", 1);
    assert_eq!(
        report["counts"],
        serde_json::json!({
            "killed": 0, "surviving": 0, "proved_equivalent": 1, "invalid": 2, "timed_out": 1
        }),
        "{report}"
    );
    assert_eq!(report["excluded_properties"], 1);
    assert!(
        report["mutants"][1]["detail"]
            .as_str()
            .unwrap()
            .contains("F64 to Int"),
        "{report}"
    );
    assert!(
        report["mutants"][3]["detail"]
            .as_str()
            .unwrap()
            .contains("work budget"),
        "{report}"
    );
    cli(root, &["test", "outcomes.tes"]).unwrap();
}

#[test]
fn refuses_to_classify_mutants_when_the_baseline_fails() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    put(
        root,
        "baseline.tes",
        "square(x) ← x × x\ntest square\n  3 ⇒ 6\n",
    );
    let error = cli(root, &["test", "--mutate", "baseline.tes", "--json"]).unwrap_err();
    assert!(error.contains("mutation baseline"), "{error}");
    for incompatible in ["--ci", "--spec", "--doc", "--list"] {
        let error = cli(root, &["test", "--mutate", incompatible, "baseline.tes"]).unwrap_err();
        assert!(error.contains("usage:"), "{error}");
    }
}
