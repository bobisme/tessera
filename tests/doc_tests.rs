use serde_json::Value;
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

fn put(root: &Path, name: &str, source: &str) {
    let path = root.join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, source).unwrap();
}

fn cli(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_tessera"))
        .current_dir(root)
        .args(args)
        .output()
        .unwrap()
}

fn report(output: &Output, success: bool) -> Value {
    assert_eq!(
        output.status.success(),
        success,
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn docs_use_the_selected_public_interface_and_deduplicate_origins() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    put(
        root,
        "tessera.toml",
        "[package]\nname = 'stats'\nversion = '1.0.0'\n",
    );
    put(root, "src/main.tes", "main(xs) ← xs\n");
    put(
        root,
        "src/lib.tes",
        "pub use self.ops as math\npub use self.ops as other\npub use self.ops (total as renamed)\n",
    );
    let ops = r#"hidden(xs) ← sum(xs)
## Total computed from an in-memory fixture.
## ```tes
## use package (renamed as total)
## test "public alias and fixture"
##   fixture ← [2, 4]
# This comment is not part of the fence, but occupies a source line.
##   assert total(fixture) = 6
## ```
## ```tes compile-fail private
## use package.math as api
## test "the private helper is unavailable"
##   assert api.hidden([2]) = 2
## ```
## ~~~text
## ```tes
## broken but inside another language's fence
## ```
## ~~~
## ```tes illustration
## this is not a native test
## ```
## ```tes compile-fail name
## test "fixtures do not leak between fences"
##   assert fixture = [2, 4]
## ```
pub total(xs) ← hidden(xs)

## ```tes
## test "not part of the public interface"
##   assert false
## ```
unexported(xs) ← xs
"#;
    put(root, "src/ops.tes", ops);
    let args = ["test", "--doc", ".", "--json"];
    let output = cli(root, &args);
    let before = report(&output, true);
    assert_eq!(before["passed"], 3);
    assert_eq!(before["failed"], 0);
    assert_eq!(before["illustrations"], 1);
    assert_eq!(before["cases"][0]["fence"]["module"], "src/ops.tes");
    assert_eq!(before["cases"][0]["line"], 3);
    assert_eq!(before["cases"][1]["status"], "expected_diagnostic");
    assert_eq!(before["cases"][1]["diagnostic"], "private");
    assert_eq!(before["cases"][1]["line"], 13);
    assert_eq!(before["cases"][3]["diagnostic"], "name");
    assert_eq!(before, report(&cli(root, &args), true));

    put(
        root,
        "src/ops.tes",
        &ops.replace("hidden(xs) ← sum(xs)", "hidden(xs) ← sum(xs) + 1"),
    );
    let after = report(&cli(root, &args), false);
    assert_ne!(before["snapshot"], after["snapshot"]);
    assert_eq!(after["cases"][0]["status"], "execution_failed");
    assert_eq!(after["cases"][0]["line"], 8);
    assert!(cli(root, &["reference", "."]).status.success());
}

#[test]
fn opaque_constructor_renames_remain_private_in_doc_consumers() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    put(
        root,
        "api.tes",
        r#"## ```tes compile-fail private
## use package (UserId as Alias)
## test "cannot construct an opaque type through an alias"
##   assert Alias(1) = Alias(1)
## ```
pub opaque type UserId ← UserId(Int)
"#,
    );
    let output = report(&cli(root, &["test", "--doc", "api.tes", "--json"]), true);
    assert_eq!(output["passed"], 1);
    assert_eq!(output["cases"][0]["diagnostic"], "private");
}

#[test]
fn diagnostics_are_phase_specific_and_withhold_values_and_source() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    put(root, "private.txt", "secret host file contents");
    put(
        root,
        "api.tes",
        r#"use std.fs (readText)
pub read(path) ← readText(path)

## ```tes compile-fail capability
## use package as api
## test "do not access the host"
##   assert api.read("private.txt") = 0
## ```
## ```tes compile-fail syntax
## test "malformed"
##   assert (true
## ```
## ```tes compile-fail compile
## test "wrong arity"
##   assert sum([1], [2]) = 3
## ```
## ```tes compile-fail name
## test "wrong diagnostic"
##   assert (true
## ```
## ```tes compile-fail name
## test "the example compiles and must never execute"
##   assert false
## ```
## ```tes
## test "secret case label"
##   assert 2468101214 = 0
## ```
## ```tes
## use super as escape
## test "cannot import from a host directory"
##   assert true
## ```
## ```tes compile-fail
## test "truncated or invalid fence"
##   assert true
pub answer ← 42
"#,
    );
    let args = ["test", "--doc", "api.tes"];
    let text = cli(root, &args);
    let output = cli(root, &["test", "--doc", "api.tes", "--json"]);
    let cases = report(&output, false);
    assert_eq!(cases["passed"], 3);
    assert_eq!(cases["failed"], 5);
    assert_eq!(cases["cases"][0]["diagnostic"], "capability");
    assert_eq!(cases["cases"][0]["line"], 7);
    assert_eq!(cases["cases"][1]["diagnostic"], "syntax");
    assert_eq!(cases["cases"][2]["diagnostic"], "compile");
    assert_eq!(cases["cases"][3]["status"], "unexpected_diagnostic");
    assert_eq!(cases["cases"][3]["expected"], "name");
    assert_eq!(cases["cases"][4]["status"], "unexpected_pass");
    assert_eq!(cases["cases"][5]["reason"], "assertion");
    assert_eq!(cases["cases"][5]["line"], 27);
    assert_eq!(cases["cases"][6]["diagnostic"], "import");
    assert_eq!(cases["cases"][7]["diagnostic"], "fence");
    for bytes in [output.stdout, output.stderr, text.stdout, text.stderr] {
        let printed = String::from_utf8(bytes).unwrap();
        for secret in [
            "2468101214",
            "secret case label",
            "secret host file contents",
            "private.txt",
        ] {
            assert!(!printed.contains(secret), "{printed}");
        }
    }
    assert!(
        !cli(root, &["test", "--doc", "api.tes", "--spec"])
            .status
            .success()
    );
}

fn preview(root: &Path, flags: &[&str]) -> String {
    let output = cli(root, &[&["reference", "app"][..], flags].concat());
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn reference_displays_public_usage_and_invalidates_reports() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    put(
        root,
        "app/tessera.toml",
        "[package]\nname = 'app'\nversion = '1.0.0'\n[dependencies]\nops = { path = '../ops' }\n",
    );
    put(
        root,
        "ops/tessera.toml",
        "[package]\nname = 'ops'\nversion = '1.0.0'\n",
    );
    let api = "pub use ops (total as renamed)\npub use ops as math\n";
    put(root, "app/src/lib.tes", api);
    let ops = r#"## Sums inputs. <script>alert(1)</script> [open](https://example.com)
## 1. This text must not start a Markdown list.
## ```tes usage
## use package (renamed)
## use std.math (square)
## test renamed
##   "usage": [2, 3] ⇒ 5
##   [7] ⇒ 7
## ```
## ```tes compile-fail private
## use package.math as ops
## test "private test label"
##   assert ops.hidden([2]) = 2
## ```
## ```tes compile-fail capability
## use package.math as ops
## test "host read"
##   assert ops.read("private.txt") = ""
## ```
pub total(xs) ← hidden(xs)
hidden(xs) ← sum(xs)
use std.fs (readText)
pub read(path) ← readText(path)

## Never invent a result.
pub missing(x) ← ?

test hidden
  [999] ⇒ 999
"#;
    put(root, "ops/src/lib.tes", ops);
    put(root, "private.txt", "secret host file contents");
    let plain = preview(root, &[]);
    for text in [
        "## `renamed`",
        "## `math.total`",
        "Alias chain:",
        "Sums inputs.",
        "&#60;script&#62;",
        "1&#46; This text",
        "Usage (expected rows): renamed",
        "[2, 3] ⇒ 5",
        "implementation missing",
        "unchecked",
    ] {
        assert!(plain.contains(text), "{text}\n{plain}");
    }
    for text in [
        "[Source snapshot]",
        "https://",
        "<script>",
        "private test label",
        "ops.hidden",
        "private.txt",
        "[999]",
    ] {
        assert!(!plain.contains(text), "{text}\n{plain}");
    }
    let args = ["test", "--doc", "app", "--json"];
    let checked = report(&cli(root, &args), true);
    assert_eq!(checked["passed"], 3);
    let save = |value: &Value| put(root, "evidence.json", &value.to_string());
    save(&checked);
    let with_evidence = ["--evidence", "evidence.json"];
    let page = preview(
        root,
        &["--evidence", "evidence.json", "--grant-source-links"],
    );
    assert_eq!(page.matches("passed (reference CPU)").count(), 2, "{page}");
    assert_eq!(page.matches("rejected as expected").count(), 4, "{page}");
    assert!(page.contains("[Source snapshot](#source-"), "{page}");
    assert_eq!(page.matches("<a id=").count(), 3, "{page}");
    assert!(!page.contains("secret host file contents"), "{page}");
    assert!(!page.contains(root.to_str().unwrap()), "{page}");

    for key in ["environment", "toolchain"] {
        let mut outdated = checked.clone();
        outdated[key] = Value::String("different model".into());
        save(&outdated);
        let page = preview(root, &with_evidence);
        assert!(page.contains("evidence: stale") && !page.contains("passed (reference CPU)"));
    }
    let mut incomplete = checked.clone();
    incomplete["passed"] = 0.into();
    save(&incomplete);
    assert!(preview(root, &with_evidence).contains("evidence: stale"));
    let mut inconsistent = checked.clone();
    let case = inconsistent["cases"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|case| case["status"] == "expected_diagnostic")
        .unwrap();
    case["status"] = "passed".into();
    save(&inconsistent);
    assert!(preview(root, &with_evidence).contains("evidence: stale"));
    let mut incomplete = checked.clone();
    incomplete["cases"].as_array_mut().unwrap().pop();
    save(&incomplete);
    assert!(preview(root, &with_evidence).contains("evidence: stale"));
    save(&checked);
    put(root, "app/src/lib.tes", &api.replace("renamed", "newAlias"));
    let renamed = preview(root, &with_evidence);
    assert!(renamed.contains("## `newAlias`") && !renamed.contains("## `renamed`"));
    assert!(renamed.contains("evidence: stale") && !renamed.contains("passed (reference CPU)"));
    put(root, "app/src/lib.tes", api);
    put(
        root,
        "ops/src/lib.tes",
        &ops.replace("sum(xs)", "sum(xs) + 1"),
    );
    let page = preview(root, &with_evidence);
    assert!(page.contains("evidence: stale") && !page.contains("passed (reference CPU)"));
    let failed = report(&cli(root, &args), false);
    save(&failed);
    let page = preview(root, &with_evidence);
    assert!(page.contains("evidence: current") && page.contains(": failed"));
    assert!(!page.contains("assertion"), "{page}");
}

#[test]
fn local_publication_requires_a_destination_grant_and_successful_checks() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let source = "## ```tes\n## test \"example\"\n##   assert true\n## ```\npub value ← 1\n";
    put(root, "api.tes", source);
    for flags in [
        vec!["--publish", "page.md"],
        vec!["--publish", "page.md", "--grant-destination", "other.md"],
        vec![
            "--publish",
            "https://example.com/page.md",
            "--grant-destination",
            "https://example.com/page.md",
        ],
    ] {
        let output = cli(root, &[&["test", "--doc", "api.tes"][..], &flags].concat());
        assert!(!output.status.success());
        assert!(!root.join("page.md").exists());
    }
    let publish = [
        "test",
        "--doc",
        "api.tes",
        "--publish",
        "page.md",
        "--grant-destination",
        "page.md",
    ];
    put(root, "api.tes", &source.replace("true", "false"));
    assert!(cli(root, &["reference", "api.tes"]).status.success());
    assert!(!cli(root, &publish).status.success());
    assert!(!root.join("page.md").exists());
    put(root, "api.tes", source);
    assert!(cli(root, &publish).status.success());
    let page = fs::read_to_string(root.join("page.md")).unwrap();
    assert!(page.contains("passed (reference CPU)"));
    assert!(!cli(root, &publish).status.success());
    assert_eq!(fs::read_to_string(root.join("page.md")).unwrap(), page);
}
