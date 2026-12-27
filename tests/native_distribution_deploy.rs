#![cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]

#[path = "support/clean_cpu.rs"]
#[allow(dead_code)]
mod clean_cpu;
#[path = "support/contract_programs.rs"]
mod contract_programs;
#[path = "../examples/native-runtime-distribution.rs"]
#[allow(dead_code)]
mod distribution;

use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    fs,
    io::Write,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

const TESSERA: &str = env!("CARGO_BIN_EXE_tessera");

fn run(command: &mut Command, input: &[u8]) -> Output {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    child.wait_with_output().unwrap()
}

#[track_caller]
fn ok(result: &Output) {
    assert!(
        result.status.success(),
        "status={} stdout={} stderr={}",
        result.status,
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
}

/// `TESSERA_TEST_LINKER` selects `builtin` (the default) with no tools at all,
/// `auto`, `mold`, `system`, or with `absent` a build namespace whose
/// tools do not include mold.
fn linker() -> String {
    std::env::var("TESSERA_TEST_LINKER").unwrap_or_else(|_| "builtin".into())
}

/// The value of `--linker`, and the linker that must run.
fn linker_choice() -> (&'static str, &'static str) {
    match linker().as_str() {
        "auto" if Path::new("/usr/bin/ld.mold").exists() => ("auto", "mold"),
        "auto" | "absent" => ("auto", "system"),
        "mold" => ("mold", "mold"),
        "system" => ("system", "system"),
        "builtin" => ("builtin", "builtin"),
        name => panic!("unknown TESSERA_TEST_LINKER {name:?}"),
    }
}

fn toolbin(root: &Path) -> PathBuf {
    let tools = root.join("tools");
    fs::create_dir(&tools).unwrap();
    let mut names = vec!["cc", "ld"];
    if linker() == "builtin" {
        names.clear();
    } else if linker() != "absent" && Path::new("/usr/bin/ld.mold").exists() {
        names.push("ld.mold");
    }
    for name in names {
        let path = Path::new("/usr/bin").join(name);
        assert!(path.is_file(), "release gate requires {}", path.display());
        symlink(path, tools.join(name)).unwrap();
    }
    tools
}

/// Compiler runtime, application source, prebuilt runtime, system C/LLVM tools,
/// writable output and temporary storage only. The full Tessera source tree and
/// distribution compiler sources are not mounted.
fn build_sandbox(root: &Path) -> Command {
    let mut command = Command::new("bwrap");
    command.args([
        "--die-with-parent",
        "--unshare-all",
        "--ro-bind",
        "/usr",
        "/usr",
        "--symlink",
        "usr/bin",
        "/bin",
        "--symlink",
        "usr/lib",
        "/lib",
        "--symlink",
        "usr/lib64",
        "/lib64",
        "--dev",
        "/dev",
        "--tmpfs",
        "/tmp",
        "--tmpfs",
        "/usr/local",
    ]);
    // Some hosts install these as links, to rustup or to x86_64-linux-gnu-nm,
    // others as binaries. A file outside /usr is not mounted anyway.
    for name in ["rustup", "rustc", "cargo", "nm"] {
        if let Ok(path) = fs::canonicalize(Path::new("/usr/bin").join(name))
            && path.starts_with("/usr")
        {
            command.args(["--ro-bind", "/dev/null"]).arg(&path);
        }
    }
    command
        .arg("--ro-bind")
        .arg(TESSERA)
        .arg("/compiler/tessera")
        .arg("--ro-bind")
        .arg(root.join("inputs"))
        .arg("/inputs")
        .arg("--ro-bind")
        .arg(root.join("runtime"))
        .arg("/runtime-package")
        .arg("--ro-bind")
        .arg(root.join("requirement.json"))
        .arg("/config/requirement.json")
        .arg("--ro-bind")
        .arg(root.join("tools"))
        .arg("/tools")
        .arg("--bind")
        .arg(root.join("output"))
        .arg("/output")
        .args([
            "--clearenv",
            "--setenv",
            "PATH",
            "/tools",
            "--setenv",
            "HOME",
            "/nonexistent",
            "--setenv",
            "TMPDIR",
            "/tmp",
            "--setenv",
            "CUDA_VISIBLE_DEVICES",
            "",
            "--chdir",
            "/output",
            "--",
        ]);
    command
}

fn build(root: &Path, backend: &str, input: &str, output: &str) -> Output {
    run(
        build_sandbox(root).args([
            "/compiler/tessera",
            "build",
            input,
            "-o",
            output,
            "--backend",
            backend,
            "--runtime-dir",
            "/runtime-package",
            "--runtime-requirement",
            "/config/requirement.json",
            "--dependency-inventory",
            "--linker",
            linker_choice().0,
        ]),
        b"",
    )
}

fn traced_build(root: &Path, backend: &str, fixture: &str, snapshots: bool) -> Output {
    let (suffix, flags) = if snapshots {
        ("-snapshot", &["--native-snapshots"][..])
    } else {
        ("", &[][..])
    };
    traced_profile(root, backend, fixture, suffix, flags)
}

fn traced_profile(
    root: &Path,
    backend: &str,
    fixture: &str,
    suffix: &str,
    flags: &[&str],
) -> Output {
    let mut sandbox = build_sandbox(root);
    sandbox.args([
        "/compiler/tessera",
        "build",
        &format!("/inputs/{fixture}.tes"),
        "-o",
        &format!("/output/{backend}-{fixture}{suffix}"),
        "--backend",
        backend,
        "--runtime-dir",
        "/runtime-package",
        "--runtime-requirement",
        "/config/requirement.json",
        "--dependency-inventory",
        "--linker",
        linker_choice().0,
    ]);
    sandbox.args(flags);
    let trace_path = root
        .join("output")
        .join(format!("{backend}-{fixture}{suffix}.execve"));
    let mut trace = Command::new("/usr/bin/strace");
    trace
        .args(["-f", "-qq", "-e", "trace=execve", "-o"])
        .arg(&trace_path)
        .arg(sandbox.get_program())
        .args(sandbox.get_args());
    let result = run(&mut trace, b"");
    ok(&result);
    let log = fs::read_to_string(&trace_path).expect("strace must record subprocesses");
    let used = linker_choice().1;
    assert_eq!(
        log.contains("execve(\"/tools/cc\""),
        used != "builtin",
        "{backend}: {log}"
    );
    let ran = |name: &str| {
        let end = format!("/{name}\", ");
        log.lines()
            .any(|line| line.contains(&end) && line.ends_with(" = 0"))
    };
    assert_eq!(
        (ran("ld.mold"), ran("ld")),
        (used == "mold", used == "system"),
        "{backend}: {log}"
    );
    for tool in ["as", "readelf"] {
        assert!(!ran(tool), "{backend}: unexpected {tool}: {log}");
    }
    assert_eq!(ran("tessera-llvm"), backend == "llvm", "{backend}: {log}");
    let mut programs = BTreeSet::new();
    for line in log.lines() {
        if let Some((_, rest)) = line.split_once("execve(\"") {
            let program = rest.split('"').next().unwrap();
            programs.insert(program.to_owned());
            assert!(
                !["rustc", "cargo", "nvcc", "cuda"]
                    .iter()
                    .any(|s| program.contains(s)),
                "{backend}: forbidden process {program}: {line}"
            );
            let basename = Path::new(program)
                .file_name()
                .and_then(|v| v.to_str())
                .unwrap_or("");
            assert!(
                !(basename == "nm" || basename.ends_with("-nm")),
                "{backend}/{fixture}: nm must not be invoked: {line}"
            );
        }
    }
    println!("{backend}/{fixture}{suffix} build execve paths: {programs:?}");
    if used == "builtin" {
        let own = ["/bwrap", "/tessera", "/tessera-llvm"];
        programs.retain(|p| !own.iter().any(|name| p.ends_with(name)));
        assert!(programs.is_empty(), "{backend}: {programs:?}");
    }
    result
}

fn inventory(binary: &Path, backend: &str, report: &Value) -> clean_cpu::Elf {
    let launcher = match report["large_ints"]["evaluator"] == "included" {
        true => "native-second-run-v1",
        false => "native-launcher-v1",
    };
    inventory_with_launcher(binary, backend, report, launcher, &["cpu-core-v1"])
}

fn inventory_with_launcher(
    binary: &Path,
    backend: &str,
    report: &Value,
    launcher: &str,
    components: &[&str],
) -> clean_cpu::Elf {
    assert_eq!(report["version"], 1);
    assert_eq!(report["target"], "cpu");
    assert_eq!(report["os"], "linux");
    assert_eq!(report["arch"], "x86_64");
    assert_eq!(report["target_cpu"], "x86-64-baseline");
    assert_eq!(report["linker"], linker_choice().1);
    assert_eq!(report["backend"], backend);
    assert_eq!(report["launcher"], launcher);
    assert_eq!(report["runtime_components"], json!(components));
    assert_eq!(report["external_services"], json!([]));
    assert_eq!(report["storage"], json!([]));
    let actual = clean_cpu::inspect(binary).unwrap();
    assert_eq!(report["elf_interpreter"], actual.interpreter);
    let claimed: BTreeSet<_> = report["system_libraries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_owned())
        .collect();
    assert_eq!(
        claimed.len(),
        report["system_libraries"].as_array().unwrap().len()
    );
    assert_eq!(claimed, actual.libraries);
    actual
}

/// No compiler, source tree, package, tools, CUDA device, home or network.
/// Only the executable and its explicitly inspected loader/libraries are mounted.
fn execution_sandbox(binary: &Path, elf: &clean_cpu::Elf) -> Command {
    execution_sandbox_with(binary, elf, None, None)
}

fn execution_sandbox_without(
    binary: &Path,
    elf: &clean_cpu::Elf,
    omitted: Option<&str>,
) -> Command {
    execution_sandbox_with(binary, elf, omitted, None)
}

fn execution_sandbox_with(
    binary: &Path,
    elf: &clean_cpu::Elf,
    omitted: Option<&str>,
    captures: Option<&Path>,
) -> Command {
    let mut command = Command::new("bwrap");
    command.args([
        "--die-with-parent",
        "--unshare-all",
        "--clearenv",
        "--setenv",
        "LD_LIBRARY_PATH",
        "/runtime",
    ]);
    if omitted != Some(elf.interpreter.as_str()) {
        command
            .arg("--ro-bind")
            .arg(&elf.interpreter)
            .arg(&elf.interpreter);
    }
    for name in &elf.libraries {
        if omitted == Some(name.as_str()) {
            continue;
        }
        let host = [
            "/usr/lib/x86_64-linux-gnu",
            "/usr/lib64",
            "/usr/lib",
            "/lib/x86_64-linux-gnu",
            "/lib64",
        ]
        .iter()
        .map(|d| Path::new(d).join(name))
        .find(|p| p.is_file())
        .unwrap_or_else(|| panic!("missing system library {name}"));
        command
            .arg("--ro-bind")
            .arg(host)
            .arg(format!("/runtime/{name}"));
    }
    if let Some(captures) = captures {
        command.arg("--bind").arg(captures).arg("/captures");
    }
    command.arg("--ro-bind").arg(binary).arg("/app").args([
        "--chdir",
        "/",
        "--remount-ro",
        "/",
        "--",
        "/app",
    ]);
    command
}

#[test]
#[ignore = "release gate: requires bubblewrap, private namespaces, tessera-llvm and native-cranelift"]
fn real_cli_build_and_execution_are_isolated_for_both_backends() {
    assert!(
        cfg!(feature = "native-cranelift"),
        "release gate requires --features native-cranelift; refusing a zero-coverage run"
    );
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    for name in ["inputs", "runtime", "output", "captures"] {
        fs::create_dir(root.join(name)).unwrap();
    }
    toolbin(root);
    fs::write(root.join("inputs/main.tes"),
        "use helper (twice)\nmain(x, y) : Int × Int → Int ← if x < 0 then x else twice(quotient(x, y))\n").unwrap();
    fs::write(
        root.join("inputs/helper.tes"),
        "pub twice(x) : Int → Int ← x + x\n",
    )
    .unwrap();
    fs::write(
        root.join("inputs/vector.tes"),
        "f(xs) : Vec I64 n → I64 ← xs → positive → sum\n",
    )
    .unwrap();
    fs::write(
        root.join("inputs/vector-output.tes"),
        "f(xs) ← xs → positive\n",
    )
    .unwrap();
    fs::write(
        root.join("inputs/matrix.tes"),
        "main(x,y) : Matrix I64 k m × Matrix I64 k n → Matrix I64 m n ← (x → transpose) @ y\n",
    )
    .unwrap();
    fs::write(
        root.join("inputs/text.tes"),
        include_str!("../performance/native-ir/fixtures/text.tes"),
    )
    .unwrap();
    fs::write(
        root.join("inputs/numerical.tes"),
        include_str!("fixtures/native-deployment/numerical.tes"),
    )
    .unwrap();
    fs::write(
        root.join("inputs/unsupported.tes"),
        "main(n) : Int → Int ← loopDecreasing(x ↦ if x < 1 then Stop(x) else Continue(x - 1), n)\n",
    )
    .unwrap();
    fs::write(
        root.join("inputs/flat.tes"),
        "main(xs, i) : Seq Int × Int → Seq Int ← if xs[i] > 0 then map(x ↦ x + 1, xs) else xs\n",
    )
    .unwrap();
    fs::write(
        root.join("inputs/task-pair.tes"),
        include_str!("fixtures/tasks/concurrent-pair.tes"),
    )
    .unwrap();
    fs::write(
        root.join("inputs/task-cancel.tes"),
        include_str!("fixtures/tasks/native-continuation-cancel.tes"),
    )
    .unwrap();
    fs::write(
        root.join("inputs/provider.tes"),
        "use std.io (printOrFail as print, printError)\nmain(n) : Int → Int ←\n  _ ← print(\"before\")\n  r ← match printError(\"diagnostic\")\n    Ok(_) → quotient(4, n)\n    Err(_) → -1\n  _ ← print(\"after\")\n  r\n",
    ).unwrap();
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("runtime/native_cpu/package_core_v1.c");
    let requirement = distribution::build(&root.join("runtime"), &source, "cc").unwrap();
    let packaged = fs::read(root.join("runtime/tessera-native-NOTICES.txt")).unwrap();
    let notices = fs::read(source.with_file_name("NOTICES.txt")).unwrap();
    assert_eq!(packaged, notices);
    let identity: Value = serde_json::from_str(&requirement).unwrap();
    assert!(
        identity["identity"]["features"]
            .as_array()
            .unwrap()
            .contains(&json!("text"))
    );
    assert!(
        identity["identity"]["features"]
            .as_array()
            .unwrap()
            .contains(&json!("snapshot"))
    );
    fs::write(root.join("requirement.json"), requirement).unwrap();
    let probe_exe = root.join("absence-probe");
    let compiled = Command::new("cc")
        .arg(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures/native_deploy_absence_probe.c"),
        )
        .arg("-o")
        .arg(&probe_exe)
        .output()
        .unwrap();
    ok(&compiled);
    let probe_elf = clean_cpu::inspect(&probe_exe).unwrap();
    let isolated_probe = run(&mut execution_sandbox(&probe_exe, &probe_elf), b"");
    ok(&isolated_probe);
    assert_eq!(isolated_probe.stdout, b"runtime isolation paths absent\n");
    // This asserts absence in the build namespace, not merely the parent PATH.
    let probe = run(build_sandbox(root).args(["/usr/bin/sh", "-c",
        "test ! -x /usr/bin/rustc && test ! -x /usr/bin/cargo && test ! -x /usr/bin/nm && ! command -v rustc && ! command -v cargo && ! command -v nm && ! command -v nvcc && test ! -e /usr/local/cuda && test ! -e /dev/nvidia0 && test ! -e /home/bob/src && test ! -e /runtime-package/package_core_v1.c"]), b"");
    ok(&probe);
    let supported_interpreter = run(
        build_sandbox(root).args([
            "/compiler/tessera",
            "run",
            "/inputs/unsupported.tes",
            "--json",
        ]),
        b"7",
    );
    ok(&supported_interpreter);

    for backend in ["cranelift", "llvm"] {
        for (fixture, rows) in [
            (
                "task-pair",
                &[
                    "[[4,-3,2]]",
                    "[[7,9223372036854775807,-9223372036854775808]]",
                ][..],
            ),
            ("task-cancel", &[""]),
        ] {
            let build = traced_profile(root, backend, fixture, "-opt-in", &["--native-tasks"]);
            let report: Value = serde_json::from_slice(&build.stdout).unwrap();
            let executable = root
                .join("output")
                .join(format!("{backend}-{fixture}-opt-in"));
            let elf = inventory_with_launcher(
                &executable,
                backend,
                &report,
                "native-provider-v1",
                &["cpu-core-v1"],
            );
            for input in rows {
                let reference = run(
                    build_sandbox(root).args([
                        "/compiler/tessera",
                        "run",
                        &format!("/inputs/{fixture}.tes"),
                        "--json",
                    ]),
                    input.as_bytes(),
                );
                let actual = run(
                    execution_sandbox(&executable, &elf).arg("--json"),
                    input.as_bytes(),
                );
                assert_eq!(
                    (actual.status.code(), actual.stdout, actual.stderr),
                    (reference.status.code(), reference.stdout, reference.stderr),
                    "{backend}/{fixture}: {input}",
                );
            }
        }
        // The entry and inputs of the Rust backend's clean-namespace gate.
        let numerical = traced_build(root, backend, "numerical", false);
        let report: Value = serde_json::from_slice(&numerical.stdout).unwrap();
        let executable = root.join("output").join(format!("{backend}-numerical"));
        let elf = inventory(&executable, backend, &report);
        let mut incomplete = report.clone();
        incomplete["system_libraries"]
            .as_array_mut()
            .unwrap()
            .retain(|library| library != "libc.so.6");
        assert!(
            std::panic::catch_unwind(|| inventory(&executable, backend, &incomplete)).is_err(),
            "{backend}: an inventory without libc must be rejected"
        );
        for (input, class) in [
            ("1 2 3 400", None),
            ("1 2", Some("bounds")),
            ("9223372036854775807 1 1", Some("resource_limit")),
        ] {
            let reference = run(
                build_sandbox(root).args([
                    "/compiler/tessera",
                    "run",
                    "/inputs/numerical.tes",
                    "--json",
                ]),
                input.as_bytes(),
            );
            let actual = run(
                execution_sandbox(&executable, &elf).arg("--json"),
                input.as_bytes(),
            );
            assert_eq!(actual.status.success(), class.is_none(), "{actual:?}");
            if let Some(class) = class {
                let failure: Value = serde_json::from_slice(&actual.stderr).unwrap();
                assert_eq!(failure["class"], class, "{backend}/numerical: {input}");
                if class == "resource_limit" {
                    // An Int has any size in `run` (bn-1rkna).
                    ok(&reference);
                    assert!(actual.stdout.is_empty(), "{actual:?}");
                    assert_eq!(
                        reference.stdout,
                        "⟨result: 9223372036854775809⟩\n".as_bytes()
                    );
                    continue;
                }
            }
            assert_eq!(
                (actual.status.code(), actual.stdout, actual.stderr),
                (reference.status.code(), reference.stdout, reference.stderr),
                "{backend}/numerical: {input}",
            );
        }
        let flat = traced_build(root, backend, "flat", false);
        let report: Value = serde_json::from_slice(&flat.stdout).unwrap();
        let flat_executable = root.join("output").join(format!("{backend}-flat"));
        let flat_elf = inventory(&flat_executable, backend, &report);
        for input in ["[[1,2],0]", "[[-1,2],0]", "[[],0]", "[[1,2],-1]"] {
            let reference = run(
                build_sandbox(root).args([
                    "/compiler/tessera",
                    "run",
                    "/inputs/flat.tes",
                    "--json",
                ]),
                input.as_bytes(),
            );
            let actual = run(
                execution_sandbox(&flat_executable, &flat_elf).arg("--json"),
                input.as_bytes(),
            );
            assert_eq!(
                (actual.status.code(), actual.stdout, actual.stderr),
                (reference.status.code(), reference.stdout, reference.stderr),
                "{backend}/flat {input}",
            );
        }
        let result = traced_build(root, backend, "main", false);
        ok(&result);
        let report: Value = serde_json::from_slice(&result.stdout).unwrap();
        let executable = root.join("output").join(format!("{backend}-main"));
        let elf = inventory(&executable, backend, &report);
        let again = report["large_ints"]["evaluator"] == "included";
        println!(
            "{backend} runtime: interpreter={} direct-libraries={:?}",
            elf.interpreter, elf.libraries
        );
        let no_loader = run(
            &mut execution_sandbox_without(&executable, &elf, Some(&elf.interpreter)),
            b"",
        );
        assert!(!no_loader.status.success());
        assert!(
            String::from_utf8_lossy(&no_loader.stderr).contains("No such file"),
            "missing loader control: {no_loader:?}"
        );
        assert!(elf.libraries.contains("libc.so.6"));
        let no_libc = run(
            &mut execution_sandbox_without(&executable, &elf, Some("libc.so.6")),
            b"",
        );
        assert!(!no_libc.status.success());
        assert!(
            String::from_utf8_lossy(&no_libc.stderr).contains("libc.so.6"),
            "missing library control: {no_libc:?}"
        );

        for (input, expected_output) in [
            ("6 3", Some("⟨result: 4⟩\n")),
            ("-7 0", Some("⟨result: -7⟩\n")),
            ("1 0", None),
            // It starts over with the evaluator, if it has one.
            (
                "9223372036854775807 1",
                again.then_some("⟨result: 18446744073709551614⟩\n"),
            ),
            ("one two", None),
        ] {
            let reference = run(
                build_sandbox(root).args([
                    "/compiler/tessera",
                    "run",
                    "/inputs/main.tes",
                    "--json",
                ]),
                input.as_bytes(),
            );
            let actual = run(
                execution_sandbox(&executable, &elf).arg("--json"),
                input.as_bytes(),
            );
            if input == "9223372036854775807 1" && expected_output.is_none() {
                // An Int has any size in `run` (bn-1rkna).
                ok(&reference);
                assert_eq!(
                    reference.stdout,
                    "⟨result: 18446744073709551614⟩\n".as_bytes()
                );
                assert_eq!(actual.status.code(), Some(1), "{actual:?}");
                assert!(actual.stdout.is_empty(), "{actual:?}");
                let failure: Value = serde_json::from_slice(&actual.stderr).unwrap();
                assert_eq!(failure["class"], "resource_limit", "{failure}");
                assert_eq!(failure["operation"], "add", "{failure}");
                continue;
            }
            assert_eq!(
                actual.status.code(),
                reference.status.code(),
                "{backend}, {input}: {actual:?}, {reference:?}"
            );
            assert_eq!(actual.stdout, reference.stdout, "{backend}, {input}");
            if let Some(text) = expected_output {
                ok(&actual);
                assert_eq!(actual.stdout, text.as_bytes());
                assert!(actual.stderr.is_empty());
            } else {
                assert_eq!(actual.status.code(), Some(1), "{actual:?}");
                let diagnostic: Value = serde_json::from_slice(&actual.stderr).unwrap();
                let expected: Value = serde_json::from_slice(&reference.stderr).unwrap();
                assert_eq!(diagnostic, expected, "{backend}, {input}");
                if input == "1 0" {
                    assert_eq!(diagnostic["class"], "arithmetic");
                    assert_eq!(diagnostic["operation"], "quotient");
                    assert!(
                        diagnostic["message"]
                            .as_str()
                            .unwrap()
                            .contains("division by zero")
                    );
                    assert!(
                        diagnostic["declaration"]["line"].is_number(),
                        "{diagnostic}"
                    );
                }
            }
        }

        let snapshot_build = traced_build(root, backend, "main", true);
        let report: Value = serde_json::from_slice(&snapshot_build.stdout).unwrap();
        let instrumented = root.join("output").join(format!("{backend}-main-snapshot"));
        let snapshot_elf = inventory(&instrumented, backend, &report);
        println!(
            "{backend}/snapshot runtime: interpreter={} direct-libraries={:?}",
            snapshot_elf.interpreter, snapshot_elf.libraries
        );
        let captures = root.join("captures");
        let ordinary_capture = format!("{backend}-ordinary-refused.json");
        let ordinary_path = format!("/captures/{ordinary_capture}");
        let refused = run(
            execution_sandbox_with(&executable, &elf, None, Some(&captures)).args([
                "--json",
                "--snapshot",
                &ordinary_path,
            ]),
            b"6 3",
        );
        assert!(!refused.status.success());
        assert!(refused.stdout.is_empty());
        assert!(!captures.join(ordinary_capture).exists());
        for (index, input) in ["6 3", "-7 0", "1 0", "9223372036854775807 1"]
            .into_iter()
            .enumerate()
        {
            let off = run(
                execution_sandbox(&instrumented, &snapshot_elf).arg("--json"),
                input.as_bytes(),
            );
            // Snapshots are of native code, so this build never starts over.
            let limited = input == "9223372036854775807 1" && again;
            let expected = if limited {
                assert!(String::from_utf8_lossy(&off.stderr).contains("resource_limit"));
                off.clone()
            } else {
                run(
                    execution_sandbox(&executable, &elf).arg("--json"),
                    input.as_bytes(),
                )
            };
            assert_eq!(
                (off.status, &off.stdout, &off.stderr),
                (expected.status, &expected.stdout, &expected.stderr),
                "{backend} capture off {input}"
            );
            let name = format!("{backend}-{index}.json");
            let capture_path = format!("/captures/{name}");
            let actual =
                run(
                    execution_sandbox_with(&instrumented, &snapshot_elf, None, Some(&captures))
                        .args(["--json", "--snapshot", &capture_path]),
                    input.as_bytes(),
                );
            assert_eq!(
                (actual.status, &actual.stdout, &actual.stderr),
                (expected.status, &expected.stdout, &expected.stderr),
                "{backend} capture on {input}"
            );
            let bytes = fs::read(captures.join(&name)).unwrap();
            let capture: Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(capture["version"], 1);
            assert_eq!(capture["status"], i32::from(!actual.status.success()));
            let events = capture["values"].as_array().unwrap();
            let locations = capture["locations"].as_array().unwrap();
            assert!(!events.is_empty());
            for event in events {
                assert!(
                    locations
                        .iter()
                        .any(|location| location["slot"] == event["slot"])
                );
            }
            if actual.status.success() {
                assert!(capture["failure"].is_null());
                if input == "6 3" {
                    assert!(events.iter().any(|event| event["value"] == "4"));
                }
            } else {
                assert_eq!(
                    capture["failure"]["diagnostic"],
                    serde_json::from_slice::<Value>(&expected.stderr).unwrap()
                );
                assert!(capture["failure"]["site"].is_number());
            }
            let collision =
                run(
                    execution_sandbox_with(&instrumented, &snapshot_elf, None, Some(&captures))
                        .args(["--json", "--snapshot", &capture_path]),
                    input.as_bytes(),
                );
            assert!(!collision.status.success());
            assert!(collision.stdout.is_empty());
            assert_eq!(fs::read(captures.join(&name)).unwrap(), bytes);
        }
        let invalid_name = format!("{backend}-invalid.json");
        let invalid_path = format!("/captures/{invalid_name}");
        let invalid = run(
            execution_sandbox_with(&instrumented, &snapshot_elf, None, Some(&captures)).args([
                "--json",
                "--snapshot",
                &invalid_path,
            ]),
            b"one two",
        );
        let expected = run(
            execution_sandbox(&executable, &elf).arg("--json"),
            b"one two",
        );
        assert_eq!(
            (invalid.status, invalid.stdout, invalid.stderr),
            (expected.status, expected.stdout, expected.stderr)
        );
        assert!(!captures.join(invalid_name).exists());

        let vector_cases: &[(&str, &[&str], bool, &[&str])] = &[
            ("-1 2 3", &[], true, &["5"]),
            ("9223372036854775807 1", &[], false, &[]),
        ];
        let vector_output_cases: &[(&str, &[&str], bool, &[&str])] =
            &[("-1 2 3", &[], true, &["2", "3"]), ("", &[], true, &["[]"])];
        let matrix_cases: &[(&str, &[&str], bool, &[&str])] = &[
            (
                "1 2 3 4 5 6 7 8",
                &["--dims", "m=2,k=2,n=2"],
                true,
                &["26", "30", "38", "44"],
            ),
            ("", &["--dims", "m=2,k=0,n=3"], true, &["0"]),
            (
                "9223372036854775807 2",
                &["--dims", "m=1,k=1,n=1"],
                false,
                &[],
            ),
        ];
        for (fixture, cases) in [
            ("vector", vector_cases),
            ("vector-output", vector_output_cases),
            ("matrix", matrix_cases),
        ] {
            let result = traced_build(root, backend, fixture, false);
            ok(&result);
            let report: Value = serde_json::from_slice(&result.stdout).unwrap();
            let executable = root.join("output").join(format!("{backend}-{fixture}"));
            let elf = inventory(&executable, backend, &report);
            println!(
                "{backend}/{fixture} runtime: interpreter={} direct-libraries={:?}",
                elf.interpreter, elf.libraries
            );
            for &(input, args, succeeds, expected_fragments) in cases {
                let source = format!("/inputs/{fixture}.tes");
                let mut reference_command = build_sandbox(root);
                reference_command
                    .args(["/compiler/tessera", "run", &source])
                    .args(args)
                    .arg("--json");
                let reference = run(&mut reference_command, input.as_bytes());
                let mut app = execution_sandbox(&executable, &elf);
                app.args(args).arg("--json");
                let actual = run(&mut app, input.as_bytes());
                assert_eq!(
                    actual.status.code(),
                    reference.status.code(),
                    "{backend}/{fixture} {input:?} {args:?}: {actual:?} {reference:?}"
                );
                assert_eq!(
                    actual.stdout, reference.stdout,
                    "{backend}/{fixture} {input:?} {args:?}"
                );
                if succeeds {
                    ok(&actual);
                    assert!(actual.stderr.is_empty());
                    let text = String::from_utf8_lossy(&actual.stdout);
                    for fragment in expected_fragments {
                        assert!(text.contains(fragment), "{backend}/{fixture}: {text}");
                    }
                } else {
                    assert_eq!(actual.status.code(), Some(1), "{actual:?}");
                    assert!(actual.stdout.is_empty());
                    let diagnostic: Value = serde_json::from_slice(&actual.stderr).unwrap();
                    let expected: Value = serde_json::from_slice(&reference.stderr).unwrap();
                    assert_eq!(
                        diagnostic, expected,
                        "{backend}/{fixture} {input:?} {args:?}"
                    );
                }
            }
        }

        let result = traced_build(root, backend, "text", false);
        ok(&result);
        let report: Value = serde_json::from_slice(&result.stdout).unwrap();
        let executable = root.join("output").join(format!("{backend}-text"));
        let elf = inventory(&executable, backend, &report);
        let frozen: Vec<Value> = serde_json::from_str(include_str!(
            "../src/composite/arrays/native_ssa/tests/trial_inputs.json"
        ))
        .unwrap();
        let mut inputs: Vec<Vec<u8>> = frozen
            .iter()
            .filter(|row| row["name"] == "text")
            .map(|row| serde_json::to_vec(&json!([row["input"]])).unwrap())
            .collect();
        assert_eq!(inputs.len(), 8);
        let errors: &[&[u8]] = &[
            b"[\"\xff\"]",
            b"[\"a\0b\"]",
            br#"["\ud800"]"#,
            b"[]",
            b"[false]",
        ];
        inputs.extend(errors.iter().map(|bytes| bytes.to_vec()));
        for (index, input) in inputs.iter().enumerate() {
            for flags in [&[][..], &["--json"][..]] {
                let reference = run(
                    build_sandbox(root)
                        .args(["/compiler/tessera", "run", "/inputs/text.tes"])
                        .args(flags),
                    input,
                );
                let actual = run(execution_sandbox(&executable, &elf).args(flags), input);
                assert_eq!(
                    actual.status.code(),
                    Some(i32::from(index >= 8)),
                    "{backend}/text case {index}: {actual:?}"
                );
                assert_eq!(
                    (actual.status, actual.stdout, actual.stderr),
                    (reference.status, reference.stdout, reference.stderr),
                    "{backend}/text case {index} {flags:?}"
                );
            }
        }

        let result = traced_profile(root, backend, "provider", "", &["--native-effects"]);
        let report: Value = serde_json::from_slice(&result.stdout).unwrap();
        assert_eq!(report["host_effects"], json!(["io.stdout", "io.stderr"]));
        let executable = root.join("output").join(format!("{backend}-provider"));
        let elf = inventory_with_launcher(
            &executable,
            backend,
            &report,
            "native-provider-v1",
            &["cpu-core-v1"],
        );
        for (input, grants, stdout) in [
            (
                "2",
                &["--stdout", "--stderr"][..],
                "before\nafter\n⟨result: 2⟩\n",
            ),
            ("0", &["--stdout", "--stderr"][..], "before\n"),
            ("malformed", &["--stdout"][..], ""),
        ] {
            let expected = run(
                build_sandbox(root)
                    .args(["/compiler/tessera", "run", "/inputs/provider.tes", "--json"])
                    .args(grants),
                input.as_bytes(),
            );
            let actual = run(
                execution_sandbox(&executable, &elf)
                    .arg("--json")
                    .args(grants),
                input.as_bytes(),
            );
            assert_eq!(actual.stdout, stdout.as_bytes(), "{backend}: {actual:?}");
            assert_eq!(
                (actual.status, actual.stdout, actual.stderr),
                (expected.status, expected.stdout, expected.stderr)
            );
        }

        let rejected = build(
            root,
            backend,
            "/inputs/unsupported.tes",
            &format!("/output/{backend}-unsupported"),
        );
        assert!(!rejected.status.success());
        assert!(
            !root
                .join("output")
                .join(format!("{backend}-unsupported"))
                .exists()
        );
        assert!(
            String::from_utf8_lossy(&rejected.stderr).contains("the operation 'loopDecreasing'"),
            "{rejected:?}"
        );
    }
    let requirement_path = root.join("requirement.json");
    let original = fs::read(&requirement_path).unwrap();
    let mut no_provider: Value = serde_json::from_slice(&original).unwrap();
    no_provider["identity"]["features"]
        .as_array_mut()
        .unwrap()
        .retain(|feature| feature != "ordered-values-v18");
    fs::write(&requirement_path, serde_json::to_vec(&no_provider).unwrap()).unwrap();
    for backend in ["cranelift", "llvm"] {
        let binary = format!("{backend}-missing-provider");
        let result = provider_build(root, backend, &binary);
        assert!(!result.status.success() && !root.join("output").join(binary).exists());
        assert!(
            String::from_utf8_lossy(&result.stderr)
                .contains("does not advertise ordered effects with general values")
        );
    }
    fs::write(&requirement_path, &original).unwrap();
    // The identity advertises the provider, but the manifest must also
    // contain the independently selected and verified provider object.
    let manifest_path = root.join("runtime/runtime-manifest.json");
    let original_manifest = fs::read(&manifest_path).unwrap();
    let mut missing_component: Value = serde_json::from_slice(&original_manifest).unwrap();
    for field in ["components", "component_requirements"] {
        assert!(
            missing_component[field]
                .as_object_mut()
                .unwrap()
                .remove("native-provider-v1")
                .is_some()
        );
    }
    let tools = missing_component["tools"].as_object_mut().unwrap();
    assert!(tools.remove("native-provider-v1-image").is_some());
    fs::write(
        &manifest_path,
        serde_json::to_vec(&missing_component).unwrap(),
    )
    .unwrap();
    for backend in ["cranelift", "llvm"] {
        let binary = format!("{backend}-missing-provider-object");
        let result = provider_build(root, backend, &binary);
        assert!(!result.status.success() && !root.join("output").join(binary).exists());
        let stderr = String::from_utf8_lossy(&result.stderr);
        let missing = match linker_choice().1 {
            "builtin" => "is not in both the runtime package and its requirement",
            _ => "is missing",
        };
        assert!(
            stderr.contains("native-provider-v1") && stderr.contains(missing),
            "{stderr}"
        );
    }
    fs::write(&manifest_path, &original_manifest).unwrap();
    // Model a matching legacy requirement that does not advertise the new
    // capability. This exercises the CLI capability check before linking.
    let mut old_snapshot: Value = serde_json::from_slice(&original).unwrap();
    old_snapshot["identity"]["features"]
        .as_array_mut()
        .unwrap()
        .retain(|v| v != "snapshot");
    fs::write(
        &requirement_path,
        serde_json::to_vec(&old_snapshot).unwrap(),
    )
    .unwrap();
    for backend in ["cranelift", "llvm"] {
        let output = format!("/output/{backend}-old-snapshot");
        let rejected = run(
            build_sandbox(root).args([
                "/compiler/tessera",
                "build",
                "/inputs/main.tes",
                "-o",
                &output,
                "--backend",
                backend,
                "--runtime-dir",
                "/runtime-package",
                "--runtime-requirement",
                "/config/requirement.json",
                "--native-snapshots",
            ]),
            b"",
        );
        assert!(!rejected.status.success());
        assert!(
            String::from_utf8_lossy(&rejected.stderr).contains("does not advertise snapshots"),
            "{rejected:?}"
        );
        assert!(
            !root
                .join("output")
                .join(format!("{backend}-old-snapshot"))
                .exists()
        );
    }
    fs::write(&requirement_path, &original).unwrap();
    let mut wrong_abi: Value = serde_json::from_slice(&original).unwrap();
    wrong_abi["identity"]["abi"] = "tessera-native-cpu-v99.0".into();
    fs::write(&requirement_path, serde_json::to_vec(&wrong_abi).unwrap()).unwrap();
    for backend in ["cranelift", "llvm"] {
        let output = format!("/output/{backend}-wrong-abi");
        let rejected = build(root, backend, "/inputs/main.tes", &output);
        assert!(!rejected.status.success());
        assert!(
            String::from_utf8_lossy(&rejected.stderr)
                .contains("requirement is not for this Tessera build")
        );
        assert!(
            !root
                .join("output")
                .join(format!("{backend}-wrong-abi"))
                .exists()
        );
    }
    let mut old_launcher: Value = serde_json::from_slice(&original).unwrap();
    old_launcher["components"] = json!(["cpu-core-v1", "scalar-launcher-v1"]);
    fs::write(
        &requirement_path,
        serde_json::to_vec(&old_launcher).unwrap(),
    )
    .unwrap();
    for backend in ["cranelift", "llvm"] {
        let output = format!("/output/{backend}-old-launcher");
        let rejected = build(root, backend, "/inputs/main.tes", &output);
        assert!(!rejected.status.success());
        assert!(
            String::from_utf8_lossy(&rejected.stderr)
                .contains("must select cpu-core-v1 and native-launcher-v1")
        );
        assert!(
            !root
                .join("output")
                .join(format!("{backend}-old-launcher"))
                .exists()
        );
    }
    fs::write(&requirement_path, &original).unwrap();
    // An optional real older distribution may be supplied by the release
    // operator. It is copied into the test's private namespace, never edited.
    if let Some(legacy) = std::env::var_os("TESSERA_OLD_RUNTIME_DISTRIBUTION") {
        let legacy = PathBuf::from(legacy);
        let old_root = root.join("historical");
        for name in ["inputs", "runtime", "output"] {
            fs::create_dir_all(old_root.join(name)).unwrap();
        }
        toolbin(&old_root);
        for name in ["main.tes", "helper.tes"] {
            fs::copy(
                root.join("inputs").join(name),
                old_root.join("inputs").join(name),
            )
            .unwrap();
        }
        for name in ["cpu-core-v1.o", "launcher-v1.o", "runtime-manifest.json"] {
            fs::copy(
                legacy.join("runtime").join(name),
                old_root.join("runtime").join(name),
            )
            .unwrap();
        }
        let old_requirement = fs::read(legacy.join("requirement.json")).unwrap();
        let old_identity: Value = serde_json::from_slice(&old_requirement).unwrap();
        assert!(
            !old_identity["identity"]["features"]
                .as_array()
                .unwrap()
                .contains(&json!("snapshot"))
        );
        assert_ne!(
            old_identity["identity"]["toolchain"],
            identity["identity"]["toolchain"]
        );
        for (label, requirement) in [
            ("old-identity", &old_requirement),
            ("current-identity", &original),
        ] {
            fs::write(old_root.join("requirement.json"), requirement).unwrap();
            for backend in ["cranelift", "llvm"] {
                let output = format!("/output/{backend}-{label}");
                let rejected = run(
                    build_sandbox(&old_root).args([
                        "/compiler/tessera",
                        "build",
                        "/inputs/main.tes",
                        "-o",
                        &output,
                        "--backend",
                        backend,
                        "--runtime-dir",
                        "/runtime-package",
                        "--runtime-requirement",
                        "/config/requirement.json",
                        "--native-snapshots",
                    ]),
                    b"",
                );
                assert!(!rejected.status.success(), "{label}: {rejected:?}");
                let error = String::from_utf8_lossy(&rejected.stderr);
                assert!(
                    if label == "old-identity" {
                        error.contains("requirement is not for this Tessera build")
                    } else {
                        error.contains("mismatch")
                    },
                    "{label}: {error}"
                );
                assert!(
                    !old_root
                        .join("output")
                        .join(format!("{backend}-{label}"))
                        .exists()
                );
            }
        }
        println!("historical snapshot package skew controls passed");
    } else {
        println!("historical package skew not supplied; synthetic capability control only");
    }
    // The builtin linker reads images instead of the objects.
    let (kind, damaged) = match linker_choice().1 {
        "builtin" => ("image", "size or SHA-256 differs"),
        _ => ("o", "corrupted"),
    };
    let provider = root.join(format!("runtime/provider-launcher-v1.{kind}"));
    let original_provider = fs::read(&provider).unwrap();
    let mut tampered = original_provider.clone();
    *tampered.last_mut().unwrap() ^= 1;
    fs::write(&provider, tampered).unwrap();
    for backend in ["cranelift", "llvm"] {
        let binary = format!("{backend}-corrupt-provider");
        let result = provider_build(root, backend, &binary);
        assert!(!result.status.success() && !root.join("output").join(binary).exists());
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert!(
            stderr.contains("native-provider-v1") && stderr.contains(damaged),
            "{stderr}"
        );
    }
    fs::write(&provider, original_provider).unwrap();
    let launcher = root.join(format!("runtime/launcher-v1.{kind}"));
    let mut corrupt = fs::read(&launcher).unwrap();
    *corrupt.last_mut().unwrap() ^= 1;
    fs::write(&launcher, corrupt).unwrap();
    for backend in ["cranelift", "llvm"] {
        let output = format!("/output/{backend}-corrupt");
        let rejected = build(root, backend, "/inputs/main.tes", &output);
        assert!(!rejected.status.success());
        assert!(String::from_utf8_lossy(&rejected.stderr).contains(damaged));
        assert!(
            !root
                .join("output")
                .join(format!("{backend}-corrupt"))
                .exists()
        );
    }
}

fn provider_build(root: &Path, backend: &str, name: &str) -> Output {
    run(
        build_sandbox(root).args([
            "/compiler/tessera",
            "build",
            "/inputs/provider.tes",
            "-o",
            &format!("/output/{name}"),
            "--backend",
            backend,
            "--runtime-dir",
            "/runtime-package",
            "--runtime-requirement",
            "/config/requirement.json",
            "--native-effects",
            "--json",
            "--linker",
            linker_choice().0,
        ]),
        b"",
    )
}

/// The packaged counterpart of `native_contracts_clean_cpu_namespace`: neither
/// the build nor the run sees Rust, and the run sees no source.
#[test]
#[ignore = "release gate: requires bubblewrap, private namespaces, tessera-llvm and native-cranelift"]
fn contract_programs_are_isolated_for_both_backends() {
    assert!(
        cfg!(feature = "native-cranelift"),
        "release gate requires --features native-cranelift; refusing a zero-coverage run"
    );
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    for name in ["inputs", "runtime", "output"] {
        fs::create_dir(root.join(name)).unwrap();
    }
    toolbin(root);
    contract_programs::write(&root.join("inputs"));
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("runtime/native_cpu/package_core_v1.c");
    let requirement = distribution::build_shared(&root.join("runtime"), &source, "cc").unwrap();
    fs::write(root.join("requirement.json"), requirement).unwrap();
    for program in contract_programs::programs() {
        let (name, ordered) = (program.name, program.ordered);
        let fixture = name.trim_end_matches(".tes");
        let (flags, launcher): (&[&str], _) = if ordered {
            (&["--native-effects"], "native-provider-v1")
        } else {
            (&[], "native-launcher-v1")
        };
        let binaries = ["cranelift", "llvm"].map(|backend| {
            let build = traced_profile(root, backend, fixture, "", flags);
            let report: Value = serde_json::from_slice(&build.stdout).unwrap();
            let binary = root.join("output").join(format!("{backend}-{fixture}"));
            let launcher = match report["large_ints"]["evaluator"] == "included" {
                true => "native-second-run-v1",
                false => launcher,
            };
            let elf =
                inventory_with_launcher(&binary, backend, &report, launcher, &["cpu-core-v1"]);
            (backend, binary, elf)
        });
        for (input, expected) in program.cases {
            let options = ["--json"].into_iter().chain(ordered.then_some("--stdout"));
            let mut reference = build_sandbox(root);
            reference.args(["/compiler/tessera", "run", &format!("/inputs/{name}")]);
            let reference = run(reference.args(options.clone()), input.as_bytes());
            let failure = expected.map(|(class, operation, line)| {
                let failure: Value = serde_json::from_slice(&reference.stderr).unwrap();
                assert_eq!(failure["class"], class, "{name}: {input}");
                assert_eq!(failure["operation"], operation, "{name}: {input}");
                assert_eq!(failure["declaration"]["line"], line, "{name}: {input}");
                failure
            });
            assert_eq!(
                reference.status.success(),
                failure.is_none(),
                "{name}: {input}"
            );
            if let Some(stdout) = contract_programs::stdout(name, &input, failure.is_some()) {
                assert_eq!(reference.stdout, stdout.as_bytes(), "{name}: {input}");
            }
            for (backend, binary, elf) in &binaries {
                let mut sandbox = execution_sandbox(binary, elf);
                let actual = run(sandbox.args(options.clone()), input.as_bytes());
                assert_eq!(
                    (actual.status.code(), &actual.stdout, &actual.stderr),
                    (
                        reference.status.code(),
                        &reference.stdout,
                        &reference.stderr
                    ),
                    "{backend}/{name}: {input}",
                );
            }
        }
    }
}
