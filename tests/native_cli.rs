#![cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]

#[path = "../examples/native-runtime-distribution.rs"]
#[allow(dead_code)]
mod distribution;

use std::{
    fs,
    io::Write,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

const TESSERA: &str = env!("CARGO_BIN_EXE_tessera");

fn tool(name: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|dir| dir.join(name))
        .find(|path| path.is_file())
}

fn tool_path(root: &Path, name: &str, clang: bool) -> PathBuf {
    let directory = root.join(name);
    fs::create_dir(&directory).unwrap();
    for tool_name in ["cc", "as", "ld", "readelf"] {
        symlink(tool(tool_name).unwrap(), directory.join(tool_name)).unwrap();
    }
    if clang {
        symlink(tool("clang-23").unwrap(), directory.join("clang-23")).unwrap();
    }
    let found = Command::new("/bin/sh")
        .args([
            "-c",
            "! command -v rustc && ! command -v cargo && ! command -v nm",
        ])
        .env("PATH", &directory)
        .status()
        .unwrap();
    assert!(found.success());
    directory
}

fn call(binary: &Path, path: &Path, input: &str, json: bool) -> Output {
    let mut command = Command::new(binary);
    if json {
        command.arg("--json");
    }
    let mut child = command
        .env("PATH", path)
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

fn success(result: &Output) {
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
}

#[test]
fn scalar_cli_builds_and_runs_with_no_rust_toolchain_on_path() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let source = root.join("main.tes");
    fs::write(
        &source,
        "use helper (twice)\nmain(x, y) : Int × Int → Int ← if x < 0 then x else twice(quotient(x, y))\n",
    ).unwrap();
    fs::write(
        root.join("helper.tes"),
        "pub twice(x) : Int → Int ← x + x\n",
    )
    .unwrap();
    fs::write(root.join("vector.tes"), "f(xs) ← xs → sum\n").unwrap();
    fs::write(
        root.join("array.tes"),
        "f : Matrix Int 2 0 → Matrix Int 2 0\nf(xs) ← xs\n",
    )
    .unwrap();
    let runtime = root.join("runtime");
    fs::create_dir(&runtime).unwrap();
    let core = Path::new(env!("CARGO_MANIFEST_DIR")).join("runtime/native_cpu/package_core_v1.c");
    let requirement = root.join("requirement.json");
    fs::write(
        &requirement,
        distribution::build(&runtime, &core, "cc").unwrap(),
    )
    .unwrap();

    let stock = root.join("stock");
    success(
        &Command::new(TESSERA)
            .arg("build")
            .arg(&source)
            .arg("-o")
            .arg(&stock)
            .output()
            .unwrap(),
    );
    let no_clang = tool_path(root, "no-clang", false);
    let clang = tool("clang-23").map(|_| tool_path(root, "llvm-tools", true));
    let build = |backend: &str, input: &Path, destination: &Path, path: &Path| {
        let mut command = Command::new(TESSERA);
        command
            .arg("build")
            .arg(input)
            .arg("-o")
            .arg(destination)
            .args(["--backend", backend, "--runtime-dir"])
            .arg(&runtime)
            .arg("--runtime-requirement")
            .arg(&requirement)
            .env("PATH", path)
            .env("CUDA_VISIBLE_DEVICES", "");
        command
    };
    let mut previous_dump = None;
    for (backend, path) in [
        (
            "cranelift",
            cfg!(feature = "native-cranelift").then_some(no_clang.as_path()),
        ),
        ("llvm", clang.as_deref()),
    ] {
        let Some(path) = path else { continue };
        let destination = root.join(backend);
        let dump = root.join(format!("{backend}.ssa"));
        let result = build(backend, &source, &destination, path)
            .arg("--dump-ssa")
            .arg(&dump)
            .args(["--dependency-inventory", "--build-timings"])
            .output()
            .unwrap();
        success(&result);
        let inventory: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
        assert_eq!(inventory["backend"], backend);
        assert_eq!(inventory["target_cpu"], "x86-64-baseline");
        assert_eq!(inventory["launcher"], "scalar-launcher-v1");
        assert_eq!(
            inventory["runtime_components"],
            serde_json::json!(["cpu-core-v1"])
        );
        assert!(
            inventory["system_libraries"]
                .as_array()
                .unwrap()
                .iter()
                .all(|lib| {
                    let name = lib.as_str().unwrap().to_ascii_lowercase();
                    !name.contains("cuda") && !name.contains("nvidia")
                })
        );
        let timing: serde_json::Value = serde_json::from_slice(&result.stderr).unwrap();
        assert_eq!(timing["backend"], backend);
        for stage in [
            "source",
            "lower_verify",
            "runtime_validate",
            "toolchain_probe",
            "object_emit",
            "metadata_assemble",
            "link_publish",
        ] {
            assert!(timing["stages_ns"][stage].is_u64(), "{timing}");
        }
        let text = fs::read_to_string(&dump).unwrap();
        assert!(text.contains("checked.div"), "{text}");
        assert!(text.contains("helper.tes"), "{text}");
        if let Some(previous) = previous_dump {
            assert_eq!(previous, text);
        }
        previous_dump = Some(text);

        for input in ["6 3", "-7 0", "1 0", "9223372036854775807 1", "one two"] {
            let expected = call(&stock, path, input, true);
            let actual = call(&destination, path, input, true);
            assert_eq!(actual.status, expected.status, "{input}");
            assert_eq!(actual.stdout, expected.stdout, "{input}");
            if !actual.status.success() {
                let parse =
                    |bytes: &[u8]| serde_json::from_slice::<serde_json::Value>(bytes).unwrap();
                assert_eq!(parse(&actual.stderr), parse(&expected.stderr), "{input}");
            }
        }
        let original = fs::read(&destination).unwrap();
        let rerun = build(backend, &source, &destination, path)
            .output()
            .unwrap();
        assert!(!rerun.status.success());
        assert_eq!(fs::read(&destination).unwrap(), original);

        let rejected = root.join("rejected");
        let error = build(backend, &source, &rejected, path)
            .arg("--dump-ssa")
            .arg(&dump)
            .output()
            .unwrap();
        assert!(!error.status.success() && !rejected.exists());
        assert_eq!(
            fs::read_to_string(&dump).unwrap(),
            *previous_dump.as_ref().unwrap()
        );
        let vector = root.join("vector.tes");
        let reject = || {
            build(backend, &vector, &rejected, path)
                .arg("--json")
                .output()
                .unwrap()
        };
        let error = reject();
        assert!(!error.status.success() && !rejected.exists());
        assert_eq!(error.stderr, reject().stderr);
        assert!(String::from_utf8_lossy(&error.stderr).contains("vector plans are not supported"));
        let error = build(backend, &root.join("array.tes"), &rejected, path)
            .arg("--json")
            .output()
            .unwrap();
        assert!(!error.status.success() && !rejected.exists());
        assert!(String::from_utf8_lossy(&error.stderr).contains("array plans are not supported"));
    }
    for (backend, message) in [
        ("llvm", "clang-23"),
        ("cranelift", "without the native-cranelift feature"),
    ] {
        if backend == "cranelift" && cfg!(feature = "native-cranelift") {
            continue;
        }
        let destination = root.join("unavailable");
        let missing = || {
            build(backend, &source, &destination, &no_clang)
                .arg("--json")
                .output()
                .unwrap()
        };
        let error = missing();
        assert!(!error.status.success() && !destination.exists());
        assert_eq!(error.stderr, missing().stderr);
        assert!(String::from_utf8_lossy(&error.stderr).contains(message));
    }

    let launcher = runtime.join("launcher-v1.o");
    let mut bytes = fs::read(&launcher).unwrap();
    *bytes.last_mut().unwrap() ^= 1;
    fs::write(&launcher, bytes).unwrap();
    let rejected = root.join("corrupt-launcher");
    let error = build("llvm", &source, &rejected, &no_clang)
        .arg("--json")
        .output()
        .unwrap();
    assert!(!error.status.success() && !rejected.exists());
    assert!(String::from_utf8_lossy(&error.stderr).contains("launcher-v1.o"));
}
