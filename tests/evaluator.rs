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
use tessera::modules::Project;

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

/// The program that has nothing but the evaluator and a part of the runtime.
fn example() -> PathBuf {
    cargo(&["build", "--example", "second-run"]);
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    root.join("target/test-evaluator/debug/examples/second-run")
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

fn plan(source: &Path) -> Vec<u8> {
    let linked = Project::load(source).and_then(|project| project.link());
    linked.unwrap().second_run_plan().unwrap()
}

/// `tessera` writes the plan of a program, and the evaluator alone runs it, with the
/// functions of the runtime that the plan asks for. Many of these leave 64 bits.
#[test]
fn it_runs_a_stored_plan_as_run_does() {
    let program = example();
    let folder = tempfile::tempdir().unwrap();
    let (source, stored) = (folder.path().join("x.tes"), folder.path().join("x.plan"));
    for (text, inputs) in [
        (
            "main(n: Int) → Int ← product(1..=n)\n",
            &["[5]", "[30]", "[0]"][..],
        ),
        (
            "type Row ← ⟨name: String ∥ n: Int⟩\nmain(rows: Seq Row) → Seq (String, Int) ← map(r ↦ (r.name, r.n × 4294967296 × 4294967296), rows)\n",
            &[r#"[[{"name":"é","n":3},{"name":"","n":0}]]"#],
        ),
        (
            "main(n: Int) → Int ← quotient(n × 9223372036854775807, n - 3)\n",
            &["[3]", "[4]", "[\"x\"]"],
        ),
        (
            "type Tree ← Leaf | Node(Tree, Int, Tree)\ntotal(t: Tree) → Int ← match t\n    Leaf → 0\n    Node(l, n, r) → total(l) × n + total(r) + n\nmain(n: Int) → Int ← total(Node(Node(Leaf(), n, Leaf()), 9223372036854775807, Leaf()))\n",
            &["[12]", "[-1]"],
        ),
        (
            "use std.text (lower, upper, normalize, NFD, NFKC, graphemeOffsets)\nmain(s: String) → (String, String, String, String, Seq String, Seq Int) ← (lower(s), upper(s), normalize(s, NFD()), normalize(s, NFKC()), graphemes(s), graphemeOffsets(s))\n",
            &["[\"Straße ﬁ e\u{301} ΑΣ\"]", "[\"\"]"],
        ),
        (
            "use std.text (isLetter, isUpper, isLower, isSpace)\nmain(s: String) → Seq (Bool, Bool, Bool, Bool) ← map(r ↦ (isLetter(r), isUpper(r), isLower(r), isSpace(r)), toRunes(s))\n",
            &["[\"aB 1é\"]"],
        ),
        (
            "use std.math as math\nuse std.math (sin, cos, tan, asin, acos, atan, atan2, tanh, ln, log2, log10, power)\nmain(x: F64) → Seq F64 ← [sin(x), cos(x), tan(x), asin(x), acos(x), atan(x), atan2(x, 2.0), tanh(x), math.exp(x), ln(x), log2(x), log10(x), power(x, 3.0)]\n",
            &["[0.5]", "[-0.5]"],
        ),
    ] {
        fs::write(&source, text).unwrap();
        fs::write(&stored, plan(&source)).unwrap();
        for input in inputs {
            let alone = finish(Command::new(&program).arg(&stored), input);
            let mut run = Command::new(env!("CARGO_BIN_EXE_tessera"));
            let run = finish(run.arg("run").arg(&source).arg("-"), input);
            assert_eq!(alone.status.code(), run.status.code(), "{text}{input}");
            assert_eq!(alone.stdout, run.stdout, "{text}{input} {alone:?}");
        }
    }
}

/// Before the first step, and by name. The build takes the symbols from the plan too, so
/// this cannot happen unless it drops one.
#[test]
fn a_function_that_the_program_lacks_is_an_error() {
    let program = example();
    let folder = tempfile::tempdir().unwrap();
    let (source, stored) = (folder.path().join("x.tes"), folder.path().join("x.plan"));
    fs::write(
        &source,
        "use std.text (upper)\nmain(s: String) → String ← if length(s) > 9 then upper(s) else s\n",
    )
    .unwrap();
    fs::write(&stored, plan(&source)).unwrap();
    for symbol in ["nc_unicode_upper_v1", "nc_utf8_release_v1"] {
        let alone = finish(Command::new(&program).arg(&stored).arg(symbol), r#"["a"]"#);
        assert_eq!(alone.status.code(), Some(1));
        let expected = format!("this program was built without {symbol}\n");
        assert_eq!(String::from_utf8_lossy(&alone.stderr), expected);
    }
}
