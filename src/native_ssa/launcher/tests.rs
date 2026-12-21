use super::*;
use crate::{
    FailureClass,
    modules::{EffectBindings, EffectGrants, Project, VirtualProvider},
    native_ssa::llvm::toolchain::{Clang, Error as ToolError, Optimization},
};
use std::{
    env, fs,
    io::Write as _,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

fn checked(command: &mut Command) {
    let output = command
        .output()
        .unwrap_or_else(|error| panic!("{command:?}: {error}"));
    assert!(
        output.status.success(),
        "{command:?}: {}\n{}",
        output.status,
        String::from_utf8_lossy(&output.stderr),
    );
}

fn distribution_launcher(root: &Path) -> PathBuf {
    let archive = root.join("liblauncher.a");
    let object = root.join("launcher-v1.o");
    let runtime = Path::new(env!("CARGO_MANIFEST_DIR")).join("runtime/native_cpu/launcher_v1.rs");
    checked(
        Command::new(env::var_os("RUSTC").unwrap_or_else(|| "rustc".into()))
            .args([
                "--edition=2024",
                "--crate-type=staticlib",
                "-C",
                "panic=abort",
                "-C",
                "relocation-model=pic",
                "-C",
                "lto=fat",
                "-O",
                "-Dwarnings",
            ])
            .arg(runtime)
            .arg("-o")
            .arg(&archive),
    );
    checked(
        Command::new("cc")
            .args(["-r", "-Wl,--gc-sections,-u,main", "-o"])
            .arg(&object)
            .arg(&archive),
    );
    object
}

fn application(
    root: &Path,
    launcher_object: &Path,
    linked: &Linked,
    clang: Option<&Clang>,
) -> Vec<PathBuf> {
    let mut destinations = Vec::new();
    linked
        .with_native_ssa_launcher(|module, _, launcher| {
            let metadata = root.join("metadata.s");
            let metadata_object = root.join("metadata.o");
            fs::write(&metadata, launcher.assembly()).unwrap();
            checked(
                Command::new("cc")
                    .arg("-c")
                    .arg(metadata)
                    .arg("-o")
                    .arg(&metadata_object),
            );

            let mut kernels = Vec::new();
            if let Some(clang) = clang {
                let source = root.join("kernel.ll");
                let object = root.join("llvm.o");
                fs::write(&source, llvm::emit(module, &[]).unwrap()).unwrap();
                clang
                    .compile_object(&source, &object, Optimization::O3)
                    .unwrap();
                kernels.push(object);
            }
            #[cfg(feature = "native-cranelift")]
            {
                let object = root.join("clif.o");
                fs::write(&object, super::super::clif::emit(module, &[]).unwrap()).unwrap();
                kernels.push(object);
            }
            for kernel in kernels {
                let executable = kernel.with_extension("exe");
                checked(
                    Command::new("cc")
                        .arg(launcher_object)
                        .arg(&metadata_object)
                        .arg(kernel)
                        .arg("-o")
                        .arg(&executable),
                );
                destinations.push(executable);
            }
        })
        .unwrap();
    destinations
}

fn invoke(command: &mut Command, input: &[u8]) -> Output {
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    child.wait_with_output().unwrap()
}

fn compare(
    linked: &Linked,
    source: &Path,
    executable: &Path,
    input: &[u8],
    flags: &[&str],
    file: Option<&Path>,
    json: bool,
) {
    let raw = match file {
        Some(path) => fs::read(path).unwrap(),
        None => input.to_vec(),
    };
    let mut command = Command::new(executable);
    command.args(flags);
    if let Some(file) = file {
        command.arg(file);
    }
    if json {
        command.arg("--json");
    }
    let native = invoke(&mut command, input);
    let expected = match str::from_utf8(&raw) {
        Ok(raw) => {
            let plan = linked.scalar_plan().unwrap();
            let grants = EffectGrants::default();
            let mut provider = VirtualProvider::default();
            let bindings = &mut EffectBindings::new(&mut provider, &grants, &grants, &grants);
            if let Some(memory) = flags.iter().find_map(|f| f.strip_prefix("--max-memory=")) {
                plan.run_entry_limited(
                    raw,
                    false,
                    bindings,
                    crate::ExecutionLimits {
                        memory: Some(memory.parse().unwrap()),
                        ..Default::default()
                    },
                )
            } else {
                plan.run_entry(raw, false, bindings)
            }
        }
        Err(_) => Err(format!(
            "input {}: stream did not contain valid UTF-8",
            file.map_or("-".into(), |path| path.display().to_string())
        )
        .into()),
    };
    match expected {
        Ok((output, warnings)) => {
            assert!(warnings.is_empty());
            assert_eq!(native.status.code(), Some(0), "{native:?}");
            assert_eq!(native.stdout, format!("{output}\n").as_bytes());
            assert!(native.stderr.is_empty(), "{native:?}");
        }
        Err(failure) => {
            assert_eq!(native.status.code(), Some(1), "{native:?}");
            assert!(native.stdout.is_empty(), "{native:?}");
            if json {
                assert_eq!(
                    serde_json::from_slice::<serde_json::Value>(&native.stderr).unwrap(),
                    serde_json::json!(failure),
                    "input {raw:?}, flags {flags:?}",
                );
            } else {
                assert_eq!(native.stderr, format!("{failure}\n").as_bytes());
            }
        }
    }
    // On request also compare end to end with the stock executable. The
    // in-process reference above keeps `cargo test --lib` useful alone.
    if let Some(stock) = env::var_os("TESSERA_STOCK_EXE") {
        let mut command = Command::new(stock);
        command.arg("run").arg(source).args(flags);
        if let Some(file) = file {
            command.arg(file);
        }
        if json {
            command.arg("--json");
        }
        let stock = invoke(&mut command, input);
        assert_eq!(
            native.status.code(),
            stock.status.code(),
            "{raw:?} {stock:?}"
        );
        assert_eq!(native.stdout, stock.stdout, "{raw:?}");
        assert_eq!(native.stderr, stock.stderr, "{raw:?}");
    }
}

#[test]
fn precompiled_launcher_matches_stock_for_linked_scalar_programs() {
    let clang = match Clang::discover() {
        Ok(clang) => Some(clang),
        Err(ToolError::Launch { source, .. }) if source.kind() == std::io::ErrorKind::NotFound => {
            eprintln!("skipping LLVM launcher comparisons: clang-23 is unavailable");
            None
        }
        Err(error) => panic!("{error}"),
    };
    if clang.is_none() && !cfg!(feature = "native-cranelift") {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let launcher = distribution_launcher(dir.path());
    for (index, (source, inputs)) in [
        (
            "use helper (over)\nmain(x, y) : Int × Int → Int ← quotient(over(x), y)\n",
            &[
                b"4 2" as &[u8],
                b"4 0",
                b"9223372036854775807 0",
                b"",
                b"1",
                b"1 2 3",
                b"1\0 2",
                b"bad 0",
                b"9223372036854775808 0",
                "4\u{2003}2".as_bytes(),
                "19\u{a0}2".as_bytes(),
                "１ 2".as_bytes(),
                b"1 \xff",
            ][..],
        ),
        (
            "main(x, y) : F32 × F32 → F32 ← -(x + y)\n",
            &[
                b"0 0" as &[u8],
                b"16777216 1",
                b"3.4e38 3.4e38",
                b"NaN 1",
                b"1 bad",
                b"1e50 0",
            ],
        ),
        (
            "main(x, y) : Real × Real → Real ← x / y\n",
            &[
                b"-0 2" as &[u8],
                b"1 0",
                b"1.79e308 0.5",
                b"inf 1",
                b"0x1p4 1",
                b"4.9406564584124654e-324 1",
            ],
        ),
        (
            "main(flag) : Bool → Int ← if flag then 8 else quotient(1, 0)\n",
            &[b"true" as &[u8], b"false", b"True", b"1", b"\0"],
        ),
        (
            "main() : () → Int ← 42\n",
            &[b"" as &[u8], " \u{2003}\r\n".as_bytes(), b"[]"],
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let root = dir.path().join(index.to_string());
        fs::create_dir(&root).unwrap();
        let entry = root.join("main.tes");
        fs::write(&entry, source).unwrap();
        fs::write(root.join("helper.tes"), "pub over(x) : Int → Int ← x + 1\n").unwrap();
        let linked = Project::load(&entry).unwrap().link().unwrap();
        let executables = application(&root, &launcher, &linked, clang.as_ref());
        for executable in executables {
            for input in inputs {
                for json in [false, true] {
                    compare(&linked, &entry, &executable, input, &[], None, json);
                }
            }
            let input = inputs[0];
            for flag in ["--max-memory=0", "--max-memory=6", "--max-memory=100"] {
                compare(&linked, &entry, &executable, input, &[flag], None, true);
            }
            let input_file = root.join("input.txt");
            fs::write(&input_file, input).unwrap();
            compare(
                &linked,
                &entry,
                &executable,
                b"",
                &[],
                Some(&input_file),
                true,
            );
            if index == 0 {
                bounds_and_unsupported_flags(&root, &executable);
                // Memory denial must not hide invalid admission or publish a result.
                compare(
                    &linked,
                    &entry,
                    &executable,
                    b"bad 0",
                    &["--max-memory=0"],
                    None,
                    true,
                );
                compare(
                    &linked,
                    &entry,
                    &executable,
                    b"9223372036854775807 0",
                    &["--max-memory=0"],
                    None,
                    true,
                );
            }
        }
    }
}

fn bounds_and_unsupported_flags(root: &Path, executable: &Path) {
    let too_much = root.join("large.txt");
    fs::write(&too_much, vec![b' '; wire::MAX_INPUT_BYTES + 1]).unwrap();
    let output = invoke(Command::new(executable).arg(&too_much).arg("--json"), b"");
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&output.stderr).unwrap(),
        serde_json::json!({
            "class": "resource_limit", "operation": "input",
            "counts": {"unit": "bytes", "observed": wire::MAX_INPUT_BYTES + 1,
                "permitted": wire::MAX_INPUT_BYTES},
            "message": format!("bytes limit exceeded: requested {}, permitted {}",
                wire::MAX_INPUT_BYTES + 1, wire::MAX_INPUT_BYTES),
        }),
    );
    for flag in ["--max-work=0", "--require-termination"] {
        let output = invoke(Command::new(executable).args([flag, "--json"]), b"garbage");
        assert_eq!(output.status.code(), Some(1));
        assert!(output.stdout.is_empty());
        let error: serde_json::Value = serde_json::from_slice(&output.stderr).unwrap();
        assert_eq!(error["class"], "unsupported_target");
        assert_eq!(error["target"], "native-ssa");
        assert!(
            error["message"]
                .as_str()
                .unwrap()
                .starts_with(flag.split('=').next().unwrap())
        );
    }
}

#[test]
fn linked_launcher_rejects_vector_array_and_unicode_value_entries_before_generation() {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("main.tes");
    for (source, reason) in [
        ("main(xs) ← xs → sum\n", "vector plans"),
        (
            "main(xs) : Matrix Int 2 0 → Matrix Int 2 0 ← xs\n",
            "array plans",
        ),
        ("main(x) : String → Int ← length(x)\n", "input type String"),
    ] {
        fs::write(&entry, source).unwrap();
        let linked = Project::load(&entry).unwrap().link().unwrap();
        let error = linked
            .with_native_ssa_launcher(|_, _, _| panic!("unsupported entry received metadata"))
            .unwrap_err();
        assert_eq!(error.class, FailureClass::UnsupportedTarget);
        assert!(error.message.contains(reason), "{error}");
        if reason == "array plans"
            && let Some(stock) = env::var_os("TESSERA_STOCK_EXE")
        {
            let output = invoke(
                Command::new(stock).arg("run").arg(&entry).arg("--json"),
                b"",
            );
            assert_eq!(output.status.code(), Some(0), "{output:?}");
            assert_eq!(output.stdout, "⟨result: []⟩\n".as_bytes());
        }
    }
}

#[test]
fn metadata_reader_checks_version_tags_counts_and_complete_records() {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("main.tes");
    fs::write(&entry, "main(x) : Int → Int ← x + 1\n").unwrap();
    let linked = Project::load(entry).unwrap().link().unwrap();
    linked
        .with_native_ssa_launcher(|_, _, launcher| {
            let bytes = launcher.bytes;
            let metadata = wire::Metadata::decode(&bytes).unwrap();
            assert!(metadata.site(0).unwrap().1.contains("integer overflow"));
            assert!(metadata.site(1).is_none());
            assert!(wire::Metadata::decode(&bytes[..bytes.len() - 1]).is_none());
            for offset in [0, wire::MAGIC.len() + 12] {
                let mut corrupt = bytes.clone();
                corrupt[offset] = 255;
                assert!(wire::Metadata::decode(&corrupt).is_none());
            }
            let mut trailing = bytes;
            trailing.push(0);
            assert!(wire::Metadata::decode(&trailing).is_none());
        })
        .unwrap();
}
