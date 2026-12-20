use std::io::Write;
use std::process::{Command, Stdio};

// util-linux script gives the child a real tty even under cargo test.
#[cfg(target_os = "linux")]
#[test]
fn terminal_and_pipe_formats() {
    let tty = |args: &str, term: &str, no_color: &str| {
        let output = Command::new("script")
            .env("TESSERA_BIN", env!("CARGO_BIN_EXE_tessera"))
            .env("TERM", term)
            .env("NO_COLOR", no_color)
            .env("SHELL", "/bin/sh")
            .args(["-qec", &format!("\"$TESSERA_BIN\" {args}"), "/dev/null"])
            .output()
            .unwrap();
        String::from_utf8(output.stdout)
            .unwrap()
            .replace("\r\n", "\n")
    };
    let pipe = |args: &str| {
        let output = Command::new(env!("CARGO_BIN_EXE_tessera"))
            .env("TERM", "xterm")
            .env_remove("NO_COLOR")
            .args(args.split_whitespace())
            .output()
            .unwrap();
        assert!(output.status.success());
        assert!(!output.stdout.contains(&27));
        String::from_utf8(output.stdout).unwrap()
    };
    for (args, heading) in [
        ("learn corpus/learning", "learned1"),
        (
            "synth examples/specs/smallest-three.tes --no-lean",
            "Generated program",
        ),
        ("spec examples/sort.tes", "Complete:"),
        ("suggest examples/prefixes.tes", "New promises on return"),
        ("check examples/contract.tes --no-lean", "Entry contract"),
        (
            "inspect examples/day1.tes examples/day1.txt",
            "%1 → keysByCount(desc)",
        ),
        ("plan examples/day1.tes", "Execution plan"),
        ("run examples/day1.tes examples/day1.txt", "Result"),
    ] {
        let colored = tty(args, "xterm", "");
        assert!(
            colored.contains("\x1b[1;36m") && colored.contains(heading),
            "{colored}"
        );
        let mono = tty(args, "xterm", "1");
        assert!(!mono.contains('\x1b') && mono.contains(heading), "{mono}");
        assert_eq!(tty(args, "dumb", ""), pipe(args));
    }
    let lean = "plan examples/day1.tes --lean";
    let theorem = "learn corpus/quotas --lean learned1";
    let exported = pipe(theorem);
    assert!(exported.contains("theorem learned1_contract (k : Nat)"));
    assert_eq!(tty(theorem, "xterm", ""), exported);
    let learned = "learn corpus/learning --source learned1";
    assert_eq!(tty(learned, "xterm", ""), pipe(learned));
    let synth = "synth examples/specs/smallest-three.tes --no-lean --source";
    assert_eq!(tty(synth, "xterm", ""), pipe(synth));
    assert_eq!(tty(lean, "xterm", ""), pipe(lean));
    let header = "suggest examples/prefixes.tes --header";
    assert_eq!(tty(header, "xterm", ""), pipe(header));
    let error = tty("check examples/stats.tes --find-failure", "xterm", "");
    assert!(error.contains("\x1b[1;31m✗") && error.contains("Failure witness: []"));
}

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
