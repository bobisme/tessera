use super::*;
use serde_json::{Value, json};

pub(super) fn verify(
    root: &Path,
    backend: &str,
    tools: &Path,
    build: impl Fn(&Path, &Path) -> Command,
) {
    let source = root.join("provider.tes");
    fs::write(
        &source,
        r#"use std.io (printOrFail as print, printError)

main(text, n) : String × Int → Int ←
  _ ← print(text)
  result ← match printError("diagnostic")
    Ok(_) → quotient(8, n)
    Err(_) → -1
  _ ← print("after")
  result
"#,
    )
    .unwrap();
    let binary = root.join(format!("{backend}-provider"));
    let result = build(&source, &binary)
        .args(["--native-effects", "--dependency-inventory"])
        .output()
        .unwrap();
    success(&result);
    let report: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(report["launcher"], "native-provider-v1");
    assert_eq!(report["runtime_components"], json!(["cpu-core-v1"]));
    assert_eq!(report["host_effects"], json!(["io.stdout", "io.stderr"]));
    assert_eq!(report["storage"], json!([]));
    assert_eq!(report["external_services"], json!([]));

    for (flags, input, stdout, status) in [
        (
            &["--stdout", "--stderr"][..],
            "[\"é\\u0000\",2]",
            "é\0\nafter\n⟨result: 4⟩\n",
            0,
        ),
        (
            &["--stdout", "--stderr"][..],
            r#"["first",0]"#,
            "first\n",
            1,
        ),
        (&["--stdout"][..], "malformed", "", 1),
        (&["--stderr"][..], "malformed", "", 1),
        (&[][..], "malformed", "", 1),
    ] {
        let actual = call(
            Command::new(&binary).args(flags).arg("--json"),
            tools,
            input,
        );
        let expected = call(
            Command::new(TESSERA)
                .arg("run")
                .arg(&source)
                .args(flags)
                .arg("--json"),
            tools,
            input,
        );
        assert_eq!(actual.status.code(), Some(status), "{backend}: {actual:?}");
        assert_eq!(actual.stdout, stdout.as_bytes(), "{backend}: {actual:?}");
        assert_eq!(
            (actual.status, actual.stdout, actual.stderr),
            (expected.status, expected.stdout, expected.stderr),
            "{backend}: {flags:?} {input}"
        );
    }
    let modeled = root.join("provider-modeled.tes");
    fs::write(
        &modeled,
        "use std.io (tryPrint)\nmain() : () → Result Unit IOError ← tryPrint(\"payload\")\n",
    )
    .unwrap();
    let modeled_binary = root.join(format!("{backend}-provider-modeled"));
    success(
        &build(&modeled, &modeled_binary)
            .arg("--native-effects")
            .output()
            .unwrap(),
    );
    let success_result = call(Command::new(&modeled_binary).arg("--stdout"), tools, "");
    success(&success_result);
    assert_eq!(
        success_result.stdout,
        "payload\n⟨result: Ok(())⟩\n".as_bytes()
    );
    let broken_pipe = |command: &mut Command| {
        let (reader, writer) = std::io::pipe().unwrap();
        drop(reader);
        command
            .args(["--stdout", "--json"])
            .stdin(Stdio::null())
            .stdout(writer)
            .stderr(Stdio::piped())
            .env("PATH", tools)
            .output()
            .unwrap()
    };
    let actual = broken_pipe(&mut Command::new(&modeled_binary));
    let expected = broken_pipe(Command::new(TESSERA).arg("run").arg(&modeled));
    assert_eq!(actual.status.code(), Some(1), "{actual:?}");
    assert_eq!(
        (actual.status, actual.stderr),
        (expected.status, expected.stderr)
    );

    let unmodeled = root.join("provider-unmodeled.tes");
    fs::write(
        &unmodeled,
        "use std.io (printOrFail)\nmain() : () → Unit ← printOrFail(\"payload\")\n",
    )
    .unwrap();
    let unmodeled_binary = root.join(format!("{backend}-provider-unmodeled"));
    success(
        &build(&unmodeled, &unmodeled_binary)
            .arg("--native-effects")
            .output()
            .unwrap(),
    );
    let actual = broken_pipe(&mut Command::new(&unmodeled_binary));
    let expected = broken_pipe(Command::new(TESSERA).arg("run").arg(&unmodeled));
    assert_eq!(actual.status.code(), Some(1), "{actual:?}");
    assert_eq!(
        (actual.status, actual.stderr),
        (expected.status, expected.stderr)
    );

    let package = root.join(format!("{backend}-denied-package"));
    fs::create_dir_all(package.join("src")).unwrap();
    fs::write(
        package.join("tessera.toml"),
        "[package]\nname = 'app'\nversion = '0.1.0'\n[grants]\nstdout = false\n",
    )
    .unwrap();
    fs::copy(&modeled, package.join("src/main.tes")).unwrap();
    let denied_binary = root.join(format!("{backend}-provider-denied"));
    success(
        &build(&package, &denied_binary)
            .arg("--native-effects")
            .output()
            .unwrap(),
    );
    let actual = call(
        Command::new(&denied_binary).args(["--stdout", "--json"]),
        tools,
        "",
    );
    let expected = call(
        Command::new(TESSERA)
            .arg("run")
            .arg(&package)
            .args(["--stdout", "--json"]),
        tools,
        "",
    );
    assert_eq!(actual.status.code(), Some(1), "{actual:?}");
    assert!(actual.stdout.is_empty());
    assert_eq!(
        (actual.status, actual.stdout, actual.stderr),
        (expected.status, expected.stdout, expected.stderr)
    );

    for extra in ["--native-snapshots", "--native-fusion"] {
        let refused = root.join(format!("{backend}-{extra}-refused"));
        let dump = refused.with_extension("ssa");
        let output = build(&source, &refused)
            .args(["--native-effects", extra, "--json", "--dump-ssa"])
            .arg(&dump)
            .output()
            .unwrap();
        assert!(!output.status.success() && !refused.exists() && !dump.exists());
        assert!(String::from_utf8_lossy(&output.stderr).contains("cannot be combined"));
    }
    let file = root.join("provider-file.tes");
    fs::write(
        &file,
        "use std.fs (withFile, readUpTo)\nmain(path) : String → Result Bytes IOError ← withFile(path, ReadOnly, file ↦ readUpTo(1, file))\n",
    ).unwrap();
    let refused = root.join(format!("{backend}-provider-file"));
    let dump = refused.with_extension("ssa");
    let result = build(&file, &refused)
        .args(["--native-effects", "--json", "--dump-ssa"])
        .arg(&dump)
        .output()
        .unwrap();
    assert!(!result.status.success() && !refused.exists() && !dump.exists());
    let failure: Value = serde_json::from_slice(&result.stderr).unwrap();
    assert_eq!(failure["class"], "unsupported_target", "{failure}");
    assert_eq!(failure["operation"], "readUpTo", "{failure}");

    let stream = root.join("provider-stream.tes");
    fs::write(
        &stream,
        "use std.fs (streamFile)\nmain(path) : String → Unit ← cancelStream(streamFile(4, path))\n",
    )
    .unwrap();
    let refused = root.join(format!("{backend}-provider-stream"));
    let result = build(&stream, &refused)
        .args(["--native-effects", "--json"])
        .output()
        .unwrap();
    assert!(!result.status.success() && !refused.exists());
    let failure: Value = serde_json::from_slice(&result.stderr).unwrap();
    assert_eq!(failure["class"], "unsupported_target", "{failure}");
    assert_eq!(failure["operation"], "streamFile", "{failure}");

    first_failure_fixture(root, backend, tools, &build);
}

fn first_failure_fixture(
    root: &Path,
    backend: &str,
    tools: &Path,
    build: impl Fn(&Path, &Path) -> Command,
) {
    let source = root.join("first-failure-order.tes");
    fs::write(&source, include_str!("../fixtures/first-failure-order.tes")).unwrap();
    for (entry, overflow_call, division_call) in [
        ("bindings", 13, 14),
        ("arguments", 19, 19),
        ("pipeline", 24, 24),
        ("fields", 29, 29),
    ] {
        let binary = root.join(format!("{backend}-first-failure-{entry}"));
        let built = build(&source, &binary)
            .args([
                "--native-effects",
                "--require-first-failure",
                "--only",
                entry,
            ])
            .output()
            .unwrap();
        assert!(
            built.status.success(),
            "{backend}/{entry}: {}",
            String::from_utf8_lossy(&built.stderr)
        );
        for (input, operation, declaration_line, call_line) in [
            ("9223372036854775807", "add", 3, overflow_call),
            ("1", "quotient", 4, division_call),
        ] {
            let actual = call(
                Command::new(&binary).args(["--stdout", "--json"]),
                tools,
                input,
            );
            let expected = call(
                Command::new(TESSERA)
                    .arg("run")
                    .arg(&source)
                    .args(["--only", entry, "--stdout", "--json"]),
                tools,
                input,
            );
            assert_eq!(
                actual.status.code(),
                Some(1),
                "{backend}/{entry}: {actual:?}"
            );
            assert_eq!(
                actual.stdout, b"committed\n",
                "{backend}/{entry}: {actual:?}"
            );
            let failure: Value = serde_json::from_slice(&actual.stderr).unwrap();
            assert_eq!(failure["class"], "arithmetic");
            assert_eq!(failure["operation"], operation);
            assert_eq!(failure["declaration"]["line"], declaration_line);
            assert_eq!(failure["call"]["line"], call_line);
            assert_eq!(
                (actual.status, actual.stdout, actual.stderr),
                (expected.status, expected.stdout, expected.stderr)
            );
        }
    }

    let success_source = root.join("effect-fields-success.tes");
    fs::write(
        &success_source,
        include_str!("../fixtures/native-coverage/effect-fields-success.tes"),
    )
    .unwrap();
    let binary = root.join(format!("{backend}-fields-success"));
    success(
        &build(&success_source, &binary)
            .arg("--native-effects")
            .output()
            .unwrap(),
    );
    let actual = call(
        Command::new(&binary).args(["--stdout", "--json"]),
        tools,
        "7 true -0.0 2.5",
    );
    success(&actual);
    assert!(actual.stderr.is_empty());
    assert_eq!(
        actual.stdout,
        "committed\n⟨z: 7, write: (), b: true, f: -0, r: 2.5⟩\n".as_bytes()
    );

    let unsupported_source = root.join("effect-fields-owned.tes");
    fs::write(&unsupported_source, "use std.io (printOrFail as print)\nmain(s) : String → ⟨text: String ∥ effect: Unit⟩ ← ⟨text: s ∥ effect: print(s)⟩\n").unwrap();
    let binary = root.join(format!("{backend}-fields-owned"));
    let dump = binary.with_extension("ssa");
    let rejected = build(&unsupported_source, &binary)
        .args(["--native-effects", "--json", "--dump-ssa"])
        .arg(&dump)
        .output()
        .unwrap();
    assert_eq!(rejected.status.code(), Some(1), "{rejected:?}");
    assert!(!binary.exists() && !dump.exists());
    let failure: Value = serde_json::from_slice(&rejected.stderr).unwrap();
    assert_eq!(failure["class"], "unsupported_target");
    assert_eq!(
        failure["message"],
        "standalone effects require unrefined primitive or Unit results"
    );
}
