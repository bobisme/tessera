#![cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]

#[path = "support/clean_cpu.rs"]
#[allow(dead_code)]
mod clean_cpu;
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

fn ok(result: &Output) {
    assert!(
        result.status.success(),
        "status={} stdout={} stderr={}",
        result.status,
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
}

fn toolbin(root: &Path) -> PathBuf {
    let tools = root.join("tools");
    fs::create_dir(&tools).unwrap();
    for name in ["cc", "as", "ld", "readelf", "clang-23"] {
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
        "usr/lib",
        "/lib64",
        "--dev",
        "/dev",
        "--tmpfs",
        "/tmp",
        "--tmpfs",
        "/usr/local",
    ]);
    // Some hosts install these as symlinks to rustup, others as binaries.
    for name in ["rustup", "rustc", "cargo", "nm"] {
        let path = Path::new("/usr/bin").join(name);
        if fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_file()) {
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
        ]),
        b"",
    )
}

fn traced_build(root: &Path, backend: &str, fixture: &str) -> Output {
    let mut sandbox = build_sandbox(root);
    sandbox.args([
        "/compiler/tessera",
        "build",
        &format!("/inputs/{fixture}.tes"),
        "-o",
        &format!("/output/{backend}-{fixture}"),
        "--backend",
        backend,
        "--runtime-dir",
        "/runtime-package",
        "--runtime-requirement",
        "/config/requirement.json",
        "--dependency-inventory",
    ]);
    let trace_path = root
        .join("output")
        .join(format!("{backend}-{fixture}.execve"));
    let mut trace = Command::new("/usr/bin/strace");
    trace
        .args(["-f", "-qq", "-e", "trace=execve", "-o"])
        .arg(&trace_path)
        .arg(sandbox.get_program())
        .args(sandbox.get_args());
    let result = run(&mut trace, b"");
    ok(&result);
    let log = fs::read_to_string(&trace_path).expect("strace must record subprocesses");
    for tool in ["cc", "readelf"] {
        assert!(
            log.contains(&format!("execve(\"/tools/{tool}\"")),
            "{backend}: missing {tool}: {log}"
        );
    }
    assert_eq!(
        log.contains("execve(\"/tools/clang-23\""),
        backend == "llvm",
        "{backend}: {log}"
    );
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
    println!("{backend}/{fixture} build execve paths: {programs:?}");
    result
}

fn inventory(binary: &Path, backend: &str, report: &Value) -> clean_cpu::Elf {
    assert_eq!(report["version"], 1);
    assert_eq!(report["target"], "cpu");
    assert_eq!(report["os"], "linux");
    assert_eq!(report["arch"], "x86_64");
    assert_eq!(report["target_cpu"], "x86-64-baseline");
    assert_eq!(report["backend"], backend);
    assert_eq!(report["launcher"], "native-launcher-v1");
    assert_eq!(report["runtime_components"], json!(["cpu-core-v1"]));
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
    execution_sandbox_without(binary, elf, None)
}

fn execution_sandbox_without(
    binary: &Path,
    elf: &clean_cpu::Elf,
    omitted: Option<&str>,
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
#[ignore = "release gate: requires bubblewrap, private namespaces, clang-23 and native-cranelift"]
fn real_cli_build_and_execution_are_isolated_for_both_backends() {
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
    fs::write(root.join("inputs/main.tes"),
        "use helper (twice)\nmain(x, y) : Int × Int → Int ← if x < 0 then x else twice(quotient(x, y))\n").unwrap();
    fs::write(
        root.join("inputs/helper.tes"),
        "pub twice(x) : Int → Int ← x + x\n",
    )
    .unwrap();
    fs::write(
        root.join("inputs/vector.tes"),
        "f(xs) ← xs → positive → sum\n",
    )
    .unwrap();
    fs::write(
        root.join("inputs/vector-output.tes"),
        "f(xs) ← xs → positive\n",
    )
    .unwrap();
    fs::write(
        root.join("inputs/matrix.tes"),
        "main(x,y) : Matrix Int k m × Matrix Int k n → Matrix Int m n ← (x → transpose) @ y\n",
    )
    .unwrap();
    fs::write(
        root.join("inputs/text.tes"),
        include_str!("../performance/native-ir/fixtures/text.tes"),
    )
    .unwrap();
    fs::write(
        root.join("inputs/unsupported.tes"),
        "f(n) : Int → Int ← toByte(n)\n",
    )
    .unwrap();
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("runtime/native_cpu/package_core_v1.c");
    let requirement = distribution::build(&root.join("runtime"), &source, "cc").unwrap();
    let identity: Value = serde_json::from_str(&requirement).unwrap();
    assert!(
        identity["identity"]["features"]
            .as_array()
            .unwrap()
            .contains(&json!("text"))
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
        let result = traced_build(root, backend, "main");
        ok(&result);
        let report: Value = serde_json::from_slice(&result.stdout).unwrap();
        let executable = root.join("output").join(format!("{backend}-main"));
        let elf = inventory(&executable, backend, &report);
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
            ("9223372036854775807 1", None),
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
            let result = traced_build(root, backend, fixture);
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

        let result = traced_build(root, backend, "text");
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
            String::from_utf8_lossy(&rejected.stderr).contains("outside the native scalar subset")
        );
    }
    let requirement_path = root.join("requirement.json");
    let original = fs::read(&requirement_path).unwrap();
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
    fs::write(&requirement_path, original).unwrap();
    let launcher = root.join("runtime/launcher-v1.o");
    let mut corrupt = fs::read(&launcher).unwrap();
    *corrupt.last_mut().unwrap() ^= 1;
    fs::write(&launcher, corrupt).unwrap();
    for backend in ["cranelift", "llvm"] {
        let output = format!("/output/{backend}-corrupt");
        let rejected = build(root, backend, "/inputs/main.tes", &output);
        assert!(!rejected.status.success());
        assert!(String::from_utf8_lossy(&rejected.stderr).contains("corrupted"));
        assert!(
            !root
                .join("output")
                .join(format!("{backend}-corrupt"))
                .exists()
        );
    }
}
