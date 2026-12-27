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

#[test]
fn json_failure_is_one_document_even_when_a_name_shadows_the_prelude() {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("main.tes");
    let input = dir.path().join("input");
    std::fs::write(
        &entry,
        "sort(xs: Vec I64 n) → I64 ← sum(xs)\nmain(xs: Vec I64 n) → I64 ← sort(xs)",
    )
    .unwrap();
    std::fs::write(&input, format!("{} 1", i64::MAX)).unwrap();
    let run = |extra: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_tessera"))
            .arg("run")
            .arg(&entry)
            .arg(&input)
            .args(extra)
            .output()
            .unwrap()
    };
    assert!(String::from_utf8_lossy(&run(&[]).stderr).contains("shadows"));
    let result = run(&["--json"]);
    assert!(!result.status.success());
    let error: serde_json::Value = serde_json::from_slice(&result.stderr).unwrap();
    assert_eq!(error["class"], "arithmetic");
    assert_eq!(error["operation"], "sum");
}

#[test]
fn structured_run_failure_keeps_linked_origins_and_first_operation() {
    let dir = tempfile::tempdir().unwrap();
    let helper = dir.path().join("reducers.tes");
    let entry = dir.path().join("entry.tes");
    std::fs::write(&helper, "# checked reducer\npub total(xs) ← sum(xs)\n").unwrap();
    std::fs::write(
        &entry,
        "use reducers (total)\nmain(xs: Vec I64 n) → ⟨total: I64 ∥ later: F64⟩ ←\n  a ← total(xs)\n  ⟨total: a ∥ later: a ÷ length(xs)⟩\n",
    )
    .unwrap();
    let input = dir.path().join("input.txt");
    std::fs::write(&input, format!("{} 1", i64::MAX)).unwrap();

    for cmd in ["run", "inspect"] {
        let output = Command::new(env!("CARGO_BIN_EXE_tessera"))
            .arg(cmd)
            .arg(&entry)
            .arg(&input)
            .arg("--json")
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        let error: serde_json::Value = serde_json::from_slice(&output.stderr).unwrap();
        assert_eq!(error["class"], "arithmetic");
        assert_eq!(error["operation"], "sum");
        assert_eq!(
            error["declaration"],
            serde_json::json!({
                "file":helper,"line":2,"start":18,"end":21
            })
        );
        assert_eq!(
            error["call"],
            serde_json::json!({
                "file":entry,"line":3,"start":8,"end":13
            })
        );
    }
}

#[test]
fn structured_planning_rejection_and_array_size_limit() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("array.tes");
    let input = dir.path().join("empty.txt");
    let artifact = dir.path().join("native");
    std::fs::write(&source, "f(xs: Vec F32 n) → F32 ← sum(xs)\n").unwrap();
    std::fs::write(&input, "").unwrap();

    let result = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .arg("run")
        .arg(&source)
        .arg(&input)
        .args(["--dims", "n=16777217", "--json"])
        .output()
        .unwrap();
    assert!(!result.status.success());
    let error: serde_json::Value = serde_json::from_slice(&result.stderr).unwrap();
    assert_eq!(error["class"], "resource_limit");
    assert_eq!(error["operation"], "input_shape");
    assert_eq!(
        error["counts"],
        serde_json::json!({
            "unit":"elements","observed":16777217,"permitted":16777216
        })
    );
    assert_eq!(error["declaration"]["line"], 1);

    std::fs::write(&input, "3e38 3e38").unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .arg("run")
        .arg(&source)
        .arg(&input)
        .arg("--json")
        .output()
        .unwrap();
    assert!(!result.status.success());
    let error: serde_json::Value = serde_json::from_slice(&result.stderr).unwrap();
    assert_eq!(error["class"], "arithmetic");
    assert_eq!(error["operation"], "sum");
    assert_eq!(error["declaration"]["line"], 1);

    let result = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .args(["build", "--backend", "rust"])
        .arg(&source)
        .args(["--target", "invalid", "-o"])
        .arg(&artifact)
        .arg("--json")
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(!artifact.exists());
    let error: serde_json::Value = serde_json::from_slice(&result.stderr).unwrap();
    assert_eq!(error["class"], "unsupported_target");
    assert_eq!(error["operation"], "build");
    assert_eq!(error["target"], "invalid");
}

#[cfg(unix)]
#[test]
fn structured_build_failure_reports_aborted_compiler() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let rustc = dir.path().join("rustc");
    std::fs::write(&rustc, "#!/bin/sh\nkill -TERM \"$$\"\n").unwrap();
    std::fs::set_permissions(&rustc, std::fs::Permissions::from_mode(0o755)).unwrap();
    let artifact = dir.path().join("native");
    let result = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .env("PATH", dir.path())
        .args(["build", "--backend", "rust", "examples/day1.tes", "-o"])
        .arg(&artifact)
        .arg("--json")
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(!artifact.exists());
    let error: serde_json::Value = serde_json::from_slice(&result.stderr).unwrap();
    assert_eq!(error["class"], "host_abort");
    assert_eq!(error["operation"], "rustc");
}

#[test]
fn structured_link_failure_reports_reachable_hole() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("hole.tes");
    std::fs::write(&source, "missing(xs) ← ?\nmain(xs) ← missing(xs)\n").unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .arg("run")
        .arg(&source)
        .arg("--json")
        .output()
        .unwrap();
    assert!(!result.status.success());
    let error: serde_json::Value = serde_json::from_slice(&result.stderr).unwrap();
    assert_eq!(error["class"], "missing_implementation");
    assert_eq!(
        error["declaration"],
        serde_json::json!({
            "file": source, "line": 1, "start": 0, "end": 7
        })
    );
}
