//! `runtime/evaluator` compiles the source of `tessera run` once more, without what a
//! second run in a native program does not need (bn-ox7c5). It has to compile with the
//! features of each launcher, and give the same results.
#![cfg(all(target_os = "linux", target_env = "gnu", target_arch = "x86_64"))]

use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

fn cargo(arguments: &[&str]) -> Output {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let output = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()))
        .args(arguments)
        .args(["--locked", "--manifest-path"])
        .arg(root.join("runtime/evaluator/Cargo.toml"))
        .arg("--target-dir")
        .arg(root.join("target/test-evaluator"))
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{said}");
    assert!(!said.contains("warning: unused"), "{said}");
    output
}

fn finish(command: &mut Command, input: &str) -> Output {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

/// The launchers with sockets and with `std.regex` have more of it. The other test
/// compiles it without them.
#[test]
fn it_compiles_with_the_features_of_the_launchers() {
    cargo(&["check", "--features", "network,regex"]);
}

/// Programs that leave 64 bits, and others, with the evaluator alone.
#[test]
fn it_gives_the_results_of_run() {
    cargo(&["build", "--example", "second-run"]);
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let program: PathBuf = root.join("target/test-evaluator/debug/examples/second-run");
    let folder = tempfile::tempdir().unwrap();
    let source = folder.path().join("x.tes");
    for (text, inputs) in [
        (
            "main(n: Int) → Int ← product(1..=n)\n",
            &["[5]", "[30]", "[0]"][..],
        ),
        (
            "main(xs: Vec Int n) → Int ← sum(xs × xs)\n",
            &["9223372036854775807 2", "[[3, 4]]", "1 x"],
        ),
        (
            "main(xs: Vec Int n) → Vec Int n ← xs → scanSum\n",
            &["9223372036854775807 1 1", "1 2 3"],
        ),
        // The lengths come from the list, or from nowhere.
        (
            "main(m: Matrix Int a b) → Vec Int a ← m × m × m → sumAxis 1\n",
            &["[[[4294967296,2,3],[4,5,6]]]", "1 2 3 4"],
        ),
        (
            "type Row ← ⟨name: String ∥ n: Int⟩\nmain(rows: Seq Row) → Seq (String, Int) ← map(r ↦ (r.name, r.n × 4294967296 × 4294967296), rows)\n",
            &[r#"[[{"name":"é","n":3},{"name":"","n":0}]]"#],
        ),
        (
            "use std.text (words)\nmain(s: String) → Map String Int ← frequencies(words(s))\n",
            &[r#"["a b a"]"#],
        ),
        (
            "main(n: Int) → Int ← quotient(n × 9223372036854775807, n - 3)\n",
            &["[3]", "[4]"],
        ),
        // What only a program provides is refused by name.
        (
            "use std.text (upper)\nmain(s: String) → String ← upper(s)\n",
            &[],
        ),
    ] {
        fs::write(&source, text).unwrap();
        for input in inputs {
            let alone = finish(Command::new(&program).arg(&source), input);
            let mut run = Command::new(env!("CARGO_BIN_EXE_tessera"));
            let run = finish(run.arg("run").arg(&source).arg("-"), input);
            assert_eq!(alone.status.code(), run.status.code(), "{text}{input}");
            assert_eq!(alone.stdout, run.stdout, "{text}{input}");
        }
        if inputs.is_empty() {
            let alone = finish(Command::new(&program).arg(&source), r#"["a"]"#);
            let said = String::from_utf8_lossy(&alone.stderr);
            let expected = "this program was built without nc_unicode_upper_v1";
            assert!(!alone.status.success() && said.contains(expected), "{said}");
        }
    }
}
