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
const LIB: &str = "secret(xs) ← sum xs\npub total(xs) ← secret xs\n";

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
        "pub fromDep(xs) ← sum xs\ntest \"broken dependency suite\"\n  [missing\n",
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
        "helper(xs) ← sum xs\ntest helper\n  \"singleton\": [2] ⇒ 2\n  [1, 2] ⇒ 3\n",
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
    put(root, "src/internal.tes", "pub extra(xs) ← sum xs\n");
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
    cli(root, &["check", ".", "--no-lean"]).unwrap();
    cli(root, &["build", ".", "-o", "binary"]).unwrap();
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

    let code = "sumValues(xs) ← sum xs\n\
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
