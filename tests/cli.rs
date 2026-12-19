use std::io::Write;
use std::process::{Command, Stdio};

#[test]
fn control_and_trace() {
    let output = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .args(["inspect", "examples/day1.tes", "examples/day1.txt"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let trace = String::from_utf8(output.stdout).unwrap();
    assert_eq!(trace.matches("Frequencies").count(), 1);
    assert!(trace.contains("OrderedCounts[6]"));
    assert!(trace.ends_with("⟨most: 186276, least: 193050⟩\n"));
}

#[test]
fn diagnostics() {
    for (file, data, message) in [
        (
            "examples/day1.tes",
            "2 2 3",
            "line 3: take 3 requires length ≥ 3, got 2",
        ),
        ("examples/day1.tes", "1\nx", "line 2: expected i64"),
        ("examples/day1.txt", "", "line 1: expected a name"),
    ] {
        let mut child = Command::new(env!("CARGO_BIN_EXE_tessera"))
            .args(["run", file])
            .stdin(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(data.as_bytes())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains(message));
    }
}
