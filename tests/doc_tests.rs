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
    let ops = r#"hidden(xs) ← sum xs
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
pub total(xs) ← hidden xs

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
        &ops.replace("hidden(xs) ← sum xs", "hidden(xs) ← sum xs + 1"),
    );
    let after = report(&cli(root, &args), false);
    assert_ne!(before["snapshot"], after["snapshot"]);
    assert_eq!(after["cases"][0]["status"], "execution_failed");
    assert_eq!(after["cases"][0]["line"], 8);
    assert!(cli(root, &["reference", "."]).status.success());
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
