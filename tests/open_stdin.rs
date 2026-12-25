//! A program without parameters must not wait for input. These tests hold stdin
//! open and never write to it.

use std::{
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

const BIN: &str = env!("CARGO_BIN_EXE_tessera");

/// Run a shell command on a real terminal, with util-linux script.
fn on_terminal(command: &str) -> Command {
    let mut script = Command::new("script");
    script
        .env("SHELL", "/bin/sh")
        .args(["-qec", command, "/dev/null"]);
    script
}

fn finishes(name: &str, command: &mut Command) -> String {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    // Keep the pipe open: wait_with_output would close it.
    let stdin = child.stdin.take();
    let start = Instant::now();
    while child.try_wait().unwrap().is_none() {
        if start.elapsed() > Duration::from_secs(30) {
            child.kill().unwrap();
            panic!("{name} waited for input");
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    drop(stdin);
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{name}");
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn pure_programs_without_parameters_do_not_wait_for_a_terminal() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("three.tes");
    std::fs::write(&file, "main() : () → Int ← 3\n").unwrap();
    for command in ["run", "inspect"] {
        let output = finishes(
            command,
            &mut on_terminal(&format!("'{BIN}' {command} '{}'", file.display())),
        );
        assert!(output.contains('3'), "{output}");
    }
    let binary = dir.path().join("three");
    let built = Command::new(BIN)
        .args(["build", "--backend", "rust"])
        .arg(&file)
        .arg("-o")
        .arg(&binary)
        .output()
        .unwrap();
    assert!(built.status.success());
    let output = finishes(
        "native build",
        &mut on_terminal(&format!("'{}'", binary.display())),
    );
    assert_eq!(output.trim(), "⟨result: 3⟩");
}

#[test]
fn programs_with_file_access_do_not_read_stdin() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let output = finishes(
        "tstat",
        Command::new(BIN)
            .current_dir(root)
            .args(["run", "examples/packages/tstat", "--args", "--stdout"])
            .args(["--fs-root=examples", "--read=runs.csv", "--"])
            .args(["summary", "runs.csv", "--by", "bench", "--value", "ms"]),
    );
    assert!(output.contains("parse,1,3.25"), "{output}");
}
