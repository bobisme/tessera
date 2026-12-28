//! Any error becomes text that keeps its cause.
#[path = "support/builds.rs"]
mod builds;

use std::{fs, path::Path, process::Command};

const TESSERA: &str = env!("CARGO_BIN_EXE_tessera");

fn text(command: &mut Command, input: &str, dir: &Path) -> String {
    let file = dir.join("input");
    fs::write(&file, input).unwrap();
    let stdin = fs::File::open(file).unwrap();
    let output = command.stdin(stdin).output().unwrap();
    String::from_utf8([output.stdout, output.stderr].concat()).unwrap()
}

#[test]
fn context_keeps_the_cause_when_run_and_when_built() {
    for backend in builds::backends() {
        let dir = tempfile::tempdir().unwrap();
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/error-context.tes");
        let binary = dir.path().join("app");
        let built = Command::new(TESSERA)
            .args(["build", "--backend", backend])
            .arg(&source)
            .arg("-o")
            .arg(&binary)
            .output()
            .unwrap();
        assert!(
            built.status.success(),
            "{}",
            String::from_utf8_lossy(&built.stderr)
        );
        let root = format!("--fs-root={}", dir.path().display());
        let grants = [root.as_str(), "--read=absent"];
        for (input, result) in [
            ("0", "Ok(0)"),
            ("1", r#"Err("top 1: first: Bad(1, \"q\\\"\")")"#),
            ("2", r#"Err("top 2: second: Other(Empty())")"#),
            (
                "3",
                r#"Err("top 3: third: ⟨offset: 0 ∥ code: ExpectedDigit()⟩")"#,
            ),
            ("4", r#"Err("top 4: fourth: NotFound")"#),
        ] {
            let run = text(
                Command::new(TESSERA)
                    .arg("run")
                    .arg(&source)
                    .arg("-")
                    .args(grants),
                input,
                dir.path(),
            );
            assert!(run.contains(result), "{run}");
            let values = format!(
                r#"⟨a: 1 ∥ b: Some(\"x\\n\")⟩ Map [(\"k\", 'z')] [1, 2.5] ({input}, true, ()) Some('q') q"#
            );
            assert!(run.contains(&values), "{run}");
            let native = text(Command::new(&binary).args(grants), input, dir.path());
            assert_eq!(native, run);
        }
    }
}

#[test]
fn values_without_a_text_form_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("refused.tes");
    for (source, message) in [
        (
            "use std.path\nmain(n: Int) → String ←\n  p ← (n, path.fromText(\"a\"))\n  f\"{p}\"\n",
            "interpolation cannot format (Int, Path)",
        ),
        (
            "use std.time\nmain(n: Int) → String ←\n  t ← Some(time.monotonicNow())\n  f\"{t}\"\n",
            "interpolation cannot format Option",
        ),
    ] {
        fs::write(&file, source).unwrap();
        let error = text(
            Command::new(TESSERA).arg("check").arg(&file),
            "",
            dir.path(),
        );
        assert!(error.contains(message), "{error}");
    }
}
