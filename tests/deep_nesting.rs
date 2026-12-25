//! Deeply nested programs work or are refused with a message under the usual
//! stack limit of 8 MB, never with a stack overflow.
#![cfg(target_os = "linux")]

use std::fs;
use std::process::Command;

/// `tessera ARGS` under 8 MB of stack: whether it succeeded, and what it said.
fn tessera(dir: &tempfile::TempDir, args: &str) -> (bool, String) {
    let script = format!("ulimit -c 0; ulimit -s 8192 && exec \"$0\" {args}");
    let output = Command::new("sh")
        .current_dir(dir)
        .args(["-c", &script, env!("CARGO_BIN_EXE_tessera")])
        .output()
        .unwrap();
    assert!(output.status.code().is_some(), "{args}: {output:?}");
    let text = [output.stdout, output.stderr].concat();
    (output.status.success(), String::from_utf8(text).unwrap())
}

fn else_ifs(count: usize) -> String {
    let arms: String = (0..count)
        .map(|i| format!("  else if x = -{i} then {i} + x\n"))
        .collect();
    format!("f(x: Int) → Int ←\n  if x > 9999 then 0\n{arms}  else x\n")
}

fn shapes(depth: usize) -> [(&'static str, String); 4] {
    let around = |before: &str, x: &str, after: &str| {
        let (before, after) = (before.repeat(depth), after.repeat(depth));
        format!("f(x: Int) → Int ← {before}{x}{after}\n")
    };
    [
        ("else-if", else_ifs(depth)),
        ("parentheses", around("(0 + ", "x", ")")),
        ("records", around("⟨a: ", "x", "⟩.a")),
        ("minus", around("-(", "x", ")")),
    ]
}

#[test]
fn deep_programs_work_and_deeper_ones_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let main = "main(xs: Seq Int) → Seq Int ← parMap(f, xs)\n";
    fs::write(dir.path().join("xs"), "[[1, 2, 3, 4, 5, 6, 7, 8]]").unwrap();
    let commands = ["check p.tes --no-lean", "run p.tes xs", "inspect p.tes xs"];
    for (name, text) in shapes(240) {
        fs::write(dir.path().join("p.tes"), text + main).unwrap();
        for command in commands {
            let (ok, text) = tessera(&dir, command);
            assert!(ok, "{name}, {command}: {text}");
        }
    }
    fs::write(dir.path().join("p.tes"), else_ifs(980) + main).unwrap();
    for command in commands {
        let (ok, text) = tessera(&dir, command);
        assert!(ok, "{command}: {text}");
    }
    for (name, text) in shapes(3000) {
        fs::write(dir.path().join("p.tes"), text + main).unwrap();
        for command in commands.iter().chain(&["build --backend rust p.tes -o p"]) {
            let (ok, text) = tessera(&dir, command);
            assert!(
                !ok && text.contains("expressions are nested more than 1000 deep here"),
                "{name}, {command}: {text}"
            );
            // The call of `f` is a level too, but `check` starts at `f`.
            let line = match name {
                "else-if" if command.starts_with("check") => 1001,
                "else-if" => 1000,
                _ => 1,
            };
            assert!(text.contains(&format!("line {line}:")), "{name}: {text}");
        }
        // It can refuse, but not crash.
        tessera(&dir, "fmt p.tes");
    }
}

#[test]
fn long_chains_work_and_longer_ones_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let sum = |terms: usize| format!("main(x: Int) → Int ← x{}\n", " + 1".repeat(terms));
    fs::write(dir.path().join("x"), "[1]").unwrap();
    fs::write(dir.path().join("p.tes"), sum(4900)).unwrap();
    let (ok, text) = tessera(&dir, "run p.tes x");
    assert!(ok && text.contains("4901"), "{text}");
    fs::write(dir.path().join("p.tes"), sum(20_000)).unwrap();
    for command in ["check p.tes --no-lean", "run p.tes x"] {
        let (ok, text) = tessera(&dir, command);
        assert!(
            !ok && text.contains("p.tes:1:") && text.contains("too many operations in a row"),
            "{command}: {text}"
        );
    }
}
