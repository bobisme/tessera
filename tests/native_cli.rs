#![cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]

#[path = "native_cli/builders.rs"]
mod builders;
#[path = "native_cli/bytes.rs"]
mod bytes;
#[path = "native_cli/channels.rs"]
mod channels;
#[path = "native_cli/contracts.rs"]
mod contracts;
#[path = "native_cli/csv.rs"]
mod csv;
#[path = "../examples/native-runtime-distribution.rs"]
#[allow(dead_code)]
mod distribution;
#[path = "native_cli/effects.rs"]
mod effects;
#[path = "support/fake_clock.rs"]
mod fake_clock;
#[path = "native_cli/files.rs"]
mod files;
#[path = "native_cli/flat.rs"]
mod flat;
#[path = "native_cli/json.rs"]
mod json;
#[path = "support/limit.rs"]
mod limit;
#[path = "native_cli/llvm_helper.rs"]
mod llvm_helper;
#[path = "native_cli/monotonic.rs"]
mod monotonic;
#[path = "native_cli/moves.rs"]
mod moves;
#[path = "native_cli/nested.rs"]
mod nested;
#[path = "native_cli/network_launcher.rs"]
mod network_launcher;
#[path = "support/older_kernel.rs"]
mod older_kernel;
#[path = "native_cli/older_kernels.rs"]
mod older_kernels;
#[path = "native_cli/programs.rs"]
mod programs;
#[path = "native_cli/provider.rs"]
mod provider;
#[path = "native_cli/replacements.rs"]
mod replacements;
#[path = "native_cli/returned_errors.rs"]
mod returned_errors;
#[path = "support/rust_backend.rs"]
mod rust_backend;
#[path = "native_cli/snapshots.rs"]
mod snapshots;
#[path = "native_cli/task_effects.rs"]
mod task_effects;
#[path = "native_cli/task_errors.rs"]
mod task_errors;
#[path = "native_cli/task_groups.rs"]
mod task_groups;
#[path = "native_cli/tasks.rs"]
mod tasks;
#[path = "native_cli/texts.rs"]
mod texts;
#[path = "native_cli/time.rs"]
mod time;
#[path = "native_cli/values.rs"]
mod values;
#[path = "native_cli/warnings.rs"]
mod warnings;
#[path = "native_cli/word_counts.rs"]
mod word_counts;

use std::{
    collections::BTreeMap,
    fs,
    io::Write,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

const TESSERA: &str = env!("CARGO_BIN_EXE_tessera");
const HEAP_CHECK: &str = "/usr/lib/libc_malloc_debug.so";

fn quoted(text: &str) -> String {
    serde_json::to_string(text).unwrap()
}

fn tool(name: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|dir| dir.join(name))
        .find(|path| path.is_file())
}

/// `TESSERA_TEST_LINKER` passes `auto`, `mold`, `system` or `builtin` to every packaged
/// build here, or with `absent` runs `auto` as on a host without mold. Without
/// it they use the default, `builtin`.
fn test_linker() -> &'static str {
    match std::env::var("TESSERA_TEST_LINKER").as_deref() {
        Err(_) => "default",
        Ok("auto") => "auto",
        Ok("mold") => "mold",
        Ok("system") => "system",
        Ok("builtin") => "builtin",
        Ok("absent") => "absent",
        Ok(name) => panic!("unknown TESSERA_TEST_LINKER {name:?}"),
    }
}

/// The driver and linkers that a native build may use, and nothing else.
fn tool_path(root: &Path, name: &str) -> PathBuf {
    let directory = root.join(name);
    fs::create_dir(&directory).unwrap();
    for tool_name in ["cc", "ld"] {
        symlink(tool(tool_name).unwrap(), directory.join(tool_name)).unwrap();
    }
    if let Some(mold) = tool("ld.mold").filter(|_| test_linker() != "absent") {
        symlink(mold, directory.join("ld.mold")).unwrap();
    }
    let found = Command::new("/bin/sh")
        .args([
            "-c",
            "! command -v clang-23 && ! command -v rustc && ! command -v cargo && ! command -v nm && ! command -v as && ! command -v readelf",
        ])
        .env("PATH", &directory)
        .status()
        .unwrap();
    assert!(found.success());
    directory
}

fn call(command: &mut Command, path: &Path, input: &str) -> Output {
    call_bytes(command, path, input.as_bytes())
}

fn call_bytes(command: &mut Command, path: &Path, input: &[u8]) -> Output {
    let mut child = command
        .env("PATH", path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    if let Err(error) = child.stdin.take().unwrap().write_all(input) {
        // Execution-contract refusals may close stdin before reading any input.
        assert_eq!(error.kind(), std::io::ErrorKind::BrokenPipe, "{error}");
    }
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
fn stock_text_build_uses_rustc_without_cargo() {
    let dir = tempfile::tempdir().unwrap();
    let path = tool_path(dir.path(), "rustc-only");
    symlink(tool("readelf").unwrap(), path.join("readelf")).unwrap();
    let sysroot = Command::new("rustc")
        .args(["--print", "sysroot"])
        .output()
        .unwrap();
    success(&sysroot);
    let sysroot = String::from_utf8(sysroot.stdout).unwrap();
    symlink(
        Path::new(sysroot.trim()).join("bin/rustc"),
        path.join("rustc"),
    )
    .unwrap();

    let source = dir.path().join("text.tes");
    let binary = dir.path().join("stock");
    fs::write(
        &source,
        include_str!("../performance/native-ir/fixtures/text.tes"),
    )
    .unwrap();
    let built = Command::new(TESSERA)
        .arg("build")
        .arg(&source)
        .args(["--backend", "rust", "--dependency-inventory", "-o"])
        .arg(&binary)
        .env("PATH", &path)
        .output()
        .unwrap();
    success(&built);
    let inventory: serde_json::Value = serde_json::from_slice(&built.stdout).unwrap();
    assert_eq!(
        inventory["runtime_components"],
        serde_json::json!([
            "array_view",
            "checked_stdio",
            "ratio",
            "scalar_driver",
            "scalar_text_input",
            "scalar_values",
            "totals"
        ])
    );

    let actual = call(Command::new(&binary).arg("--json"), &path, r#"["\ud800"]"#);
    let expected = call(
        Command::new(TESSERA).arg("run").arg(source).arg("--json"),
        &path,
        r#"["\ud800"]"#,
    );
    assert_eq!(actual.status.code(), Some(1));
    assert_eq!(
        (actual.status, actual.stdout),
        (expected.status, expected.stdout)
    );
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&actual.stderr).unwrap(),
        serde_json::from_slice::<serde_json::Value>(&expected.stderr).unwrap()
    );
}

type TextCase<'a> = (&'a str, &'a str, &'a [&'a [u8]]);
const TEXT_CASES: &[TextCase<'_>] = &[
    (
        "text",
        include_str!("../performance/native-ir/fixtures/text.tes"),
        &[
            br#"[""]"#,
            br#"["abc"]"#,
            br#"["abcx"]"#,
            "[\"e\u{301}♥\"]".as_bytes(),
            br#"["a\u0000b\u03bb"]"#,
            br#"["\ud83d\udc08\ud83d\udc08"]"#,
            br#"["   "]"#,
            "[\"λ\\n🍐💛\"]".as_bytes(),
            br#"["\ud800"]"#,
            b"[\"\xff\"]",
            b"[\"x\0y\"]",
            b"[",
            b"{}",
            b"[42]",
            b"[]",
            br#"["x","y"]"#,
            br#"["x"] trailing"#,
        ],
    ),
    (
        "substring",
        "main(text: String) → String ← slice(1, 3, text)\n",
        &["[\"a😀\\u0000é\"]".as_bytes(), br#"["ab"]"#, br#"["abc"]"#],
    ),
    (
        "byte-boundaries",
        "use std.text (sliceBytes)\nmain(text: String, start: Int, end: Int) → Int ←\n  match sliceBytes(text, start, end)\n    Ok(part) → length(part)\n    Err(_) → -1\n",
        &[
            "[\"a😀\\u0000\",1,6]".as_bytes(),
            "[\"a😀\",2,5]".as_bytes(),
            br#"["a",-1,0]"#,
            br#"["",0,0]"#,
            br#"["x",0.0,1]"#,
        ],
    ),
    (
        "split-count",
        "use std.text (split)\nmain(text: String, sep: String) → Int ←\n  match split(text, sep)\n    Ok(fields) → length(fields)\n    Err(_) → -1\n",
        &[
            br#"["\u0000a\u0000\u0000","\u0000"]"#,
            br#"["",","]"#,
            br#"["abc",""]"#,
            "[\"😀😀é\",\"😀\"]".as_bytes(),
        ],
    ),
];

/// Results with too many values are refused before publication.
const REFUSED_PRODUCTS: &[(&str, &str, &str)] = &[
    (
        "wide-vector",
        "sixteen(n) ← ((n, n, n, n), (n, n, n, n), (n, n, n, n), (n, n, n, n))\nmain(xs) ←\n  s ← sixteen(sum(xs))\n  (s, s, s, s, length(xs))\n",
        "the result of a program over vectors needs 1 to 64 arrays or numbers",
    ),
    (
        "wide-array",
        "type Four ← (F64, F64, F64, F64)\ntype All ← (Four, Four, Four, Four)\nmain(a: Vec F64 n, b: Vec F64 m) → (All, All, All, All, F64) ←\n  t ← sum(a)\n  f ← (t, t, t, t)\n  s ← (f, f, f, f)\n  (s, s, s, s, sum(b))\n",
        "the result of a program over arrays needs 1 to 64 arrays or numbers",
    ),
];

/// Sources, a runtime package and tool directories without a Rust toolchain.
/// Every test owns one, so tests run in any order and in parallel.
struct Packaged {
    dir: tempfile::TempDir,
    tools: PathBuf,
    /// The runtime package includes the LLVM helper.
    llvm: bool,
}

impl Packaged {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let source = root.join("main.tes");
        fs::write(
        &source,
        "use helper (twice)\nmain(x: Int, y: Int) → Int ← if x < 0 then x else twice(quotient(x, y))\n",
    ).unwrap();
        fs::write(root.join("helper.tes"), "pub twice(x: Int) → Int ← x + x\n").unwrap();
        fs::write(root.join("vector.tes"), "f(xs) ← xs → positive → sum\n").unwrap();
        // The deployment fixture: `frequencies` is unreachable from `main`.
        fs::write(
            root.join("take.tes"),
            include_str!("fixtures/native-deployment/numerical.tes"),
        )
        .unwrap();
        fs::write(
            root.join("array.tes"),
            "f(xs: Matrix Int 2 0) → Matrix Int 2 0 ← xs\n",
        )
        .unwrap();
        fs::write(
            root.join("matrix.tes"),
            "main(x: Matrix Int k m,y: Matrix Int k n) → Matrix Int m n ← (x → transpose) @ y\n",
        )
        .unwrap();
        let unsupported = root.join("unsupported.tes");
        fs::write(
            &unsupported,
            "use std.io (print)\nf(s: String) → Result Unit IOError ← print(s)\n",
        )
        .unwrap();
        for (name, source, _) in TEXT_CASES {
            fs::write(root.join(format!("{name}.tes")), source).unwrap();
        }
        fs::write(
            root.join("fusion.tes"),
            "main(x: Vec Int n,k: Int) → Int ← sum((x + k) * k)\n",
        )
        .unwrap();
        fs::write(
            root.join("chain.tes"),
            "main(x: Vec Int n) → Vec Int n ← ((x + x) + x) + x\n",
        )
        .unwrap();
        // Flat named records: two helper calls, reordered vector fields, and a
        // published field that is also the boundary of a fused region.
        fs::write(
            root.join("helpers.tes"),
            include_str!("fixtures/backends/repeated-helper.tes"),
        )
        .unwrap();
        fs::write(
            root.join("products.tes"),
            include_str!("fixtures/backends/record.tes"),
        )
        .unwrap();
        fs::write(
        root.join("fields.tes"),
        "main(a: Vec Int n) → ⟨x: Vec Int n ∥ s: Int⟩ ←\n  b ← (a + a) * a\n  ⟨x: b ∥ s: sum(b + a)⟩\n",
    )
    .unwrap();
        for (name, source, _) in REFUSED_PRODUCTS {
            fs::write(root.join(format!("{name}.tes")), source).unwrap();
        }
        fs::write(
            root.join("effect.tes"),
            "use std.io (printOrFail as print)\nmain(x: String) → Unit ← print(x)\n",
        )
        .unwrap();
        let runtime = root.join("runtime");
        fs::create_dir(&runtime).unwrap();
        let core =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("runtime/native_cpu/package_core_v1.c");
        let requirement = root.join("requirement.json");
        fs::write(
            &requirement,
            distribution::build_shared(&runtime, &core, "cc").unwrap(),
        )
        .unwrap();
        let runtime_requirement: serde_json::Value =
            serde_json::from_slice(&fs::read(&requirement).unwrap()).unwrap();
        assert!(
            runtime_requirement["identity"]["features"]
                .as_array()
                .unwrap()
                .iter()
                .any(|f| f == "text")
        );
        let mut missing_text = runtime_requirement;
        missing_text["identity"]["features"]
            .as_array_mut()
            .unwrap()
            .retain(|f| f != "text");
        let missing_text_requirement = root.join("no-text-requirement.json");
        fs::write(&missing_text_requirement, missing_text.to_string()).unwrap();

        let tools = tool_path(root, "tools");
        let llvm = root.join("runtime/tessera-llvm").is_file();
        Self { dir, tools, llvm }
    }

    fn root(&self) -> &Path {
        self.dir.path()
    }

    /// Tools for a backend, or `None` if this host or build cannot run it.
    fn tools(&self, backend: &str) -> Option<&Path> {
        match backend {
            "cranelift" => cfg!(feature = "native-cranelift").then_some(self.tools.as_path()),
            "llvm" => self.llvm.then_some(self.tools.as_path()),
            _ => unreachable!("{backend}"),
        }
    }

    fn build(&self, backend: &str, input: &Path, destination: &Path, path: &Path) -> Command {
        let mut command = self.build_with_cc(backend, input, destination, path);
        command.args(linker_flags());
        command
    }

    /// A build that ignores `TESSERA_TEST_LINKER`. A test that puts its own `cc`
    /// on the path names a linker that runs it; the builtin one does not.
    fn build_with_cc(
        &self,
        backend: &str,
        input: &Path,
        destination: &Path,
        path: &Path,
    ) -> Command {
        let mut command = Command::new(TESSERA);
        command
            .arg("build")
            .arg(input)
            .arg("-o")
            .arg(destination)
            .args(["--backend", backend, "--runtime-dir"])
            .arg(self.root().join("runtime"))
            .arg("--runtime-requirement")
            .arg(self.root().join("requirement.json"))
            .env("PATH", path)
            .env("CUDA_VISIBLE_DEVICES", "");
        command
    }
}

fn linker_flags() -> Vec<&'static str> {
    match test_linker() {
        "default" => Vec::new(),
        "absent" => vec!["--linker", "auto"],
        linker => vec!["--linker", linker],
    }
}

/// Dumps must not depend on the backend.
#[derive(Default)]
struct Dumps(BTreeMap<String, String>);

impl Dumps {
    fn compare(&mut self, name: &str, text: &str) {
        if let Some(previous) = self.0.insert(name.to_owned(), text.to_owned()) {
            assert_eq!(previous, text, "{name}");
        }
    }
}

/// One table for `tessera run` and every backend, so it is not split by backend.
#[test]
fn returned_errors_fail_every_run() {
    returned_errors::verify(&Packaged::new());
}

macro_rules! on_each_backend {
    ($($name:ident),* $(,)?) => {
        mod cranelift {
            $(#[test] fn $name() { super::on_backend("cranelift", super::$name) })*
        }
        mod llvm {
            $(#[test] fn $name() { super::on_backend("llvm", super::$name) })*
        }
    };
}

on_each_backend! {
    flat_collections,
    general_values,
    linkers,
    value_equality,
    value_flow,
    nested_values,
    nested_aliases,
    nested_moves,
    moved_values,
    nested_later_reads,
    nested_tables,
    contract_programs,
    task_programs,
    task_channels,
    task_lists,
    task_cancels,
    task_failures,
    task_stacks,
    task_refusals,
    task_effect_kinds,
    task_effect_order,
    task_effect_refusals,
    task_rights,
    task_error_shapes,
    task_error_lifetimes,
    task_error_reports,
    task_error_rows,
    task_byte_rows,
    byte_chunks,
    text_reads,
    text_devices,
    text_names,
    text_tasks,
    text_refused,
    replacement_names,
    replacement_unsupported,
    replacement_devices,
    replacement_tasks,
    replacement_readers,
    replacement_store,
    compiler_warnings,
    word_count_limits,
    word_count_grants,
    word_count_example,
    word_count_characters,
    word_count_devices,
    task_pipes,
    task_reserve,
    task_file_reserve,
    task_release_reserve,
    task_exhausted_output,
    task_group_turns,
    task_group_results,
    task_group_cancels,
    task_group_values,
    task_group_rights,
    task_group_nesting,
    task_group_stops,
    task_group_failures,
    task_group_programs,
    task_group_stacks,
    ordered_provider,
    file_effects,
    older_kernels,
    effect_kinds,
    effect_mains,
    effect_values,
    arguments,
    bytes_and_views,
    bytes_and_offsets,
    bytes_programs,
    timestamps,
    wall_clock,
    clock_refusals,
    monotonic_clock,
    monotonic_reports,
    clock_grants,
    durations,
    timestamp_tasks,
    byte_builders,
    json_documents,
    json_numbers,
    token_packages,
    joined_text,
    error_sets,
    failure_lanes,
    text_programs,
    vector_inputs,
    refusals,
    array_maps,
}

fn on_backend(backend: &str, check: fn(&Packaged, &str, &Path)) {
    let packaged = Packaged::new();
    if let Some(path) = packaged.tools(backend) {
        check(&packaged, backend, path);
    }
}

/// One program for each kind of launcher and each kind of metadata object, with
/// each linker: the same output and dependencies, and an accurate report.
fn linkers(packaged: &Packaged, backend: &str, path: &Path) {
    let root = packaged.root();
    let build = |source: &Path, linker: &str, tools: &Path, flags: &[&str]| {
        let output = root.join("linked");
        fs::remove_file(&output).ok();
        let mut command = Command::new(TESSERA);
        command.arg("build").arg(source).arg("-o").arg(&output);
        command.args(["--backend", backend, "--runtime-dir"]);
        command
            .arg(root.join("runtime"))
            .arg("--runtime-requirement");
        command
            .arg(root.join("requirement.json"))
            .env("PATH", tools);
        command.args(["--linker", linker]).args(flags);
        (command.output().unwrap(), output)
    };
    let without = root.join(format!("{backend}-without-mold"));
    fs::create_dir(&without).unwrap();
    let nothing = root.join(format!("{backend}-no-tools"));
    fs::create_dir(&nothing).unwrap();
    for name in ["cc", "ld"] {
        if path.join(name).exists() {
            symlink(path.join(name), without.join(name)).unwrap();
        }
    }
    fs::write(
        root.join("exponent.tes"),
        "main(xs: Vec F64 n) → Vec F64 n ← exp(xs)\n",
    )
    .unwrap();
    let task = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tasks");
    for (source, flags, input) in [
        (root.join("main.tes"), &[][..], "6 3"),
        (root.join("main.tes"), &["--native-snapshots"], "1 0"),
        (root.join("matrix.tes"), &[], "[[[1,2]],[[3,4]]]"),
        (root.join("text.tes"), &[], r#"["abcx"]"#),
        (root.join("exponent.tes"), &[], "[1.5,-2.0]"),
        (root.join("effect.tes"), &["--native-effects"], r#"["a"]"#),
        (
            task.join("concurrent-pair.tes"),
            &["--native-tasks"],
            "[[4,-3,2]]",
        ),
    ] {
        let flags = [flags, &["--dependency-inventory"]].concat();
        let run = |linker: &str, used: &str, tools: &Path| {
            let (result, output) = build(&source, linker, tools, &flags);
            success(&result);
            let report: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
            assert_eq!(report["linker"], used, "{source:?} {linker}");
            let output = call(Command::new(&output).arg("--json"), tools, input);
            // The direct dependencies may differ only in the loader itself,
            // which GNU ld lists and mold leaves to the interpreter.
            let mut libraries = report["system_libraries"].as_array().unwrap().clone();
            libraries.retain(|name| name != "ld-linux-x86-64.so.2");
            let interpreter = report["elf_interpreter"].clone();
            (output, interpreter, libraries)
        };
        let expected = run("system", "system", path);
        assert!(!expected.0.stdout.is_empty() || !expected.0.stderr.is_empty());
        assert_eq!(run("auto", "system", &without), expected, "{source:?}");
        // No driver, linker or other program is within reach.
        assert_eq!(run("builtin", "builtin", &nothing), expected, "{source:?}");
        if tool("ld.mold").is_some() && test_linker() != "absent" {
            assert_eq!(run("mold", "mold", path), expected, "{source:?}");
            assert_eq!(run("auto", "mold", path), expected, "{source:?}");
        }
    }
    let source = root.join("main.tes");
    let output = root.join("linked");
    fs::remove_file(&output).ok();
    let mut default = Command::new(TESSERA);
    default.arg("build").arg(&source).arg("-o").arg(&output);
    default.args(["--backend", backend, "--runtime-dir"]);
    default
        .arg(root.join("runtime"))
        .arg("--runtime-requirement");
    default
        .arg(root.join("requirement.json"))
        .env("PATH", &nothing);
    let result = default.output().unwrap();
    success(&result);
    let text = format!("Built {} with the builtin linker\n", output.display());
    assert_eq!(String::from_utf8_lossy(&result.stdout), text);
    for (linker, flags, message) in [
        ("mold", &[][..], "the mold linker is unavailable: "),
        (
            "lld",
            &[],
            "unknown linker \"lld\"; expected auto, mold, system or builtin",
        ),
        ("auto", &["--linker", "mold"], "--linker"),
    ] {
        let (result, output) = build(&source, linker, &without, flags);
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert!(!result.status.success() && !output.exists(), "{linker}");
        assert!(stderr.contains(message), "{linker}: {stderr}");
        assert!(result.stdout.is_empty());
    }
}

fn flat_collections(packaged: &Packaged, backend: &str, path: &Path) {
    let build = |backend: &str, input: &Path, destination: &Path, path: &Path| {
        packaged.build(backend, input, destination, path)
    };
    flat::verify(packaged.root(), backend, path, &build);
}

fn general_values(packaged: &Packaged, backend: &str, path: &Path) {
    let build = |backend: &str, input: &Path, destination: &Path, path: &Path| {
        packaged.build(backend, input, destination, path)
    };
    values::verify(packaged.root(), backend, path, &build);
}

/// Diagnostics whose two numbers were read from collections and strings that
/// cleanup then releases, under a checking allocator. A lane is always an Int
/// that was copied out, never a view of an owner, and the failure is recorded
/// before the first release.
fn failure_lanes(packaged: &Packaged, backend: &str, path: &Path) {
    let build = |backend: &str, input: &Path, destination: &Path, path: &Path| {
        packaged.build(backend, input, destination, path)
    };
    let cases: &[(&str, &str, &[&str])] = &[
        (
            "range-from-owner",
            "main(ks: Seq Int, xs: Seq Int) → Int ←
  ends ← map(k ↦ k × 3, ks)
  held ← map(x ↦ f\"held {x}\", xs)
  length(slice(ends[0], ends[1], xs)) + length(held)
",
            &[
                "[[0,1],[1,2,3,4]]",
                "[[2,1],[1,2,3]]",
                "[[1,100],[1,2]]",
                "[[-1,1],[1]]",
                "[[],[1]]",
            ],
        ),
        (
            "range-of-text",
            "main(s: String, t: String) → String ←
  held ← f\"{s}{t}{s}\"
  other ← f\"[{held}]\"
  part ← slice(length(held), length(t), other)
  f\"{part}{held}\"
",
            &[r#"["","é"]"#, r#"["ab","é"]"#, r#"["😀","zzzz"]"#],
        ),
        (
            "lengths-of-owners",
            "main(a: Seq Int, b: Seq Int) → Seq Int ←
  p ← map(x ↦ x + 1, a)
  q ← filter(map(x ↦ x > 0, b), b)
  names ← map(x ↦ f\"n{x}\", a)
  r ← p + q
  if length(names[0]) > 9 then p else r
",
            &["[[1,2],[3,4]]", "[[1,2,3],[3,-4]]", "[[],[1]]"],
        ),
        (
            "keys-of-owners",
            "main(a: Seq Int, b: Seq Int) → Seq String ←
  names ← map(x ↦ f\"n{x}\", a)
  keys ← filter(map(x ↦ x > 0, b), b)
  sortBy(keys, names)
",
            &["[[1,2],[4,3]]", "[[1,2,3],[4,-3]]"],
        ),
        (
            "mask-of-owners",
            "main(a: Seq Int, b: Seq Int) → Seq String ←
  names ← map(x ↦ f\"n{x}\", a)
  filter(map(x ↦ x > 0, b), names)
",
            &["[[1,2],[4,3]]", "[[1,2,3],[4,-3]]"],
        ),
    ];
    let cases: Vec<_> = cases.iter().map(|&case| (case, false)).collect();
    flat::compare(packaged.root(), backend, path, &build, &cases);
}

fn value_equality(packaged: &Packaged, backend: &str, path: &Path) {
    value_matrix(packaged, backend, path, "equal-");
}

fn value_flow(packaged: &Packaged, backend: &str, path: &Path) {
    value_matrix(packaged, backend, path, "flow-");
}

fn value_matrix(packaged: &Packaged, backend: &str, path: &Path, part: &str) {
    let build = |backend: &str, input: &Path, destination: &Path, path: &Path| {
        packaged.build(backend, input, destination, path)
    };
    values::verify_matrix(packaged.root(), backend, path, &build, part);
}

fn nested_values(packaged: &Packaged, backend: &str, path: &Path) {
    let build = |backend: &str, input: &Path, destination: &Path, path: &Path| {
        packaged.build(backend, input, destination, path)
    };
    nested::verify(packaged.root(), backend, path, &build);
}

fn nested_moves(packaged: &Packaged, backend: &str, path: &Path) {
    nested_matrix(packaged, backend, path, "move");
}

fn array_maps(packaged: &Packaged, backend: &str, path: &Path) {
    let map = "f(x: Matrix Int m n) → Vec Int m ← mapRows(r ↦ sum(r), x)\n";
    let nested = "f(x: Matrix Int m n) → Matrix Int m n ← mapRows(r ↦ map(a ↦ a + 1, r), x)\n";
    let plain = "f(x: Matrix Int m n) → Vec Int m ← x → sumAxis(1)\n";
    let refused = "does not advertise maps over arrays";
    let programs = [
        ("map", map, "", refused),
        ("nested", nested, "", refused),
        ("plain", plain, "", ""),
    ];
    bytes::older_package(packaged.root(), backend, path, "array-maps", &programs);
    let rows = "f(x: Matrix F32 m n) → Matrix F32 m n ← x → softmax(1)\n";
    let causal = "f(x: Matrix F32 n n) → Matrix F32 n n ← causalSoftmax(x)\n";
    let wide = "f(x: Matrix F64 m n) → Matrix F64 m n ← x → softmax(1)\n";
    let refused = "does not advertise F32 softmax";
    let programs = [
        ("rows", rows, "", refused),
        ("causal", causal, "", refused),
        ("wide", wide, "", ""),
    ];
    bytes::older_package(packaged.root(), backend, path, "f32-math", &programs);
    let factor = "f(x: Vec Int a*b) → Matrix Int a b ← x → reshape([a,b])\n";
    let direct = "f(x: Matrix Int a b) → Matrix Int b a ← x → reshape([b,a])\n";
    let refused = "does not advertise reshapes to a factor of an input axis";
    let programs = [("factor", factor, "", refused), ("direct", direct, "", "")];
    bytes::older_package(packaged.root(), backend, path, "entry-axes", &programs);
    let nested = "main(xs: Vec Int n) → (Int, Int) ← (sum(xs), length(xs))\n";
    let flat = "main(xs: Vec Int n) → ⟨a: Int ∥ b: Int⟩ ← ⟨a: sum(xs) ∥ b: length(xs)⟩\n";
    let refused = "does not advertise nested results of array programs";
    let programs = [("nested", nested, "", refused), ("flat", flat, "", "")];
    bytes::older_package(packaged.root(), backend, path, "nested-results", &programs);
    let ranked = "f(x: Matrix Int[0..255] m n) → Vec Int m ← x → sumAxis(1)\n";
    let vector = "main(a: Vec U8 _, s: String) → Int ← length(a)\n";
    let nested = "main(r: ⟨m: Matrix Int[0..9] _ _⟩, s: String) → Int ← length(r.m)\n";
    // These had their bounds checked before the feature.
    let sum = "f(x: Vec Int[0..255] n) → Int ← sum(x)\n";
    let seq = "main(a: Seq U8, s: String) → (Vec U8 _, U8) ← (stack(a), a[0])\n";
    let refused = "does not advertise array arguments whose items have bounds";
    let programs = [
        ("ranked", ranked, "", refused),
        ("vector", vector, "", refused),
        ("nested", nested, "", refused),
        ("sum", sum, "", ""),
        ("seq", seq, "", ""),
        ("plain", plain, "", ""),
    ];
    bytes::older_package(packaged.root(), backend, path, "array-bounds", &programs);
}

fn moved_values(packaged: &Packaged, backend: &str, path: &Path) {
    let build = |backend: &str, input: &Path, destination: &Path, path: &Path| {
        packaged.build(backend, input, destination, path)
    };
    moves::verify(packaged.root(), backend, path, &build);
}

fn nested_aliases(packaged: &Packaged, backend: &str, path: &Path) {
    nested_matrix(packaged, backend, path, "alias");
}

fn nested_later_reads(packaged: &Packaged, backend: &str, path: &Path) {
    nested_matrix(packaged, backend, path, "later");
}

fn nested_tables(packaged: &Packaged, backend: &str, path: &Path) {
    nested_matrix(packaged, backend, path, "table");
}

fn nested_matrix(packaged: &Packaged, backend: &str, path: &Path, part: &str) {
    let build = |backend: &str, input: &Path, destination: &Path, path: &Path| {
        packaged.build(backend, input, destination, path)
    };
    nested::verify_matrix(packaged.root(), backend, path, &build, part);
}

fn contract_programs(packaged: &Packaged, backend: &str, path: &Path) {
    let build = |backend: &str, input: &Path, destination: &Path, path: &Path| {
        packaged.build(backend, input, destination, path)
    };
    contracts::verify(packaged.root(), backend, path, &build);
}

fn task_programs(packaged: &Packaged, backend: &str, path: &Path) {
    let build = |backend: &str, input: &Path, destination: &Path, path: &Path| {
        packaged.build(backend, input, destination, path)
    };
    tasks::verify(packaged.root(), backend, path, &build);
}

fn task_channels(packaged: &Packaged, backend: &str, path: &Path) {
    let build = |source: &Path, dest: &Path| packaged.build(backend, source, dest, path);
    channels::verify(packaged.root(), path, build, &["ordered", "nested", "many"]);
}

/// Tasks that go on from one version of a growing list.
fn task_lists(packaged: &Packaged, backend: &str, path: &Path) {
    let build = |source: &Path, dest: &Path| packaged.build(backend, source, dest, path);
    let entries = ["captured", "sent", "cancelled"];
    channels::verify(packaged.root(), path, build, &entries);
}

/// Where the body of a cancelled task stops.
fn task_cancels(packaged: &Packaged, backend: &str, path: &Path) {
    let build = |source: &Path, dest: &Path| packaged.build(backend, source, dest, path);
    channels::verify(packaged.root(), path, build, &["inner", "outer"]);
}

fn task_failures(packaged: &Packaged, backend: &str, path: &Path) {
    let build = |source: &Path, dest: &Path| packaged.build(backend, source, dest, path);
    let entries = ["competing", "scopes", "checks", "foreign"];
    channels::verify(packaged.root(), path, build, &entries);
}

fn task_stacks(packaged: &Packaged, backend: &str, path: &Path) {
    let build = |source: &Path, dest: &Path| packaged.build(backend, source, dest, path);
    channels::exhausted(packaged.root(), build);
}

fn task_refusals(packaged: &Packaged, backend: &str, path: &Path) {
    let build = |source: &Path, dest: &Path| packaged.build(backend, source, dest, path);
    channels::refused(packaged.root(), build);
}

fn task_effect_kinds(packaged: &Packaged, backend: &str, path: &Path) {
    let build = |source: &Path, dest: &Path| packaged.build(backend, source, dest, path);
    task_effects::kinds(packaged.root(), build);
}

fn task_effect_order(packaged: &Packaged, backend: &str, path: &Path) {
    let build = |source: &Path, dest: &Path| packaged.build(backend, source, dest, path);
    task_effects::order(packaged.root(), build);
}

fn task_effect_refusals(packaged: &Packaged, backend: &str, path: &Path) {
    let build = |source: &Path, dest: &Path| packaged.build(backend, source, dest, path);
    task_effects::refused(packaged.root(), build);
}

fn task_rights(packaged: &Packaged, backend: &str, path: &Path) {
    let build = |source: &Path, dest: &Path| packaged.build(backend, source, dest, path);
    task_effects::rights(packaged.root(), build);
}

fn task_error_shapes(packaged: &Packaged, backend: &str, path: &Path) {
    let build = |source: &Path, dest: &Path| packaged.build(backend, source, dest, path);
    task_errors::shapes(packaged.root(), build);
}

fn task_error_lifetimes(packaged: &Packaged, backend: &str, path: &Path) {
    let build = |source: &Path, dest: &Path| packaged.build(backend, source, dest, path);
    task_errors::lifetimes(packaged.root(), build);
}

fn task_error_reports(packaged: &Packaged, backend: &str, path: &Path) {
    let build = |source: &Path, dest: &Path| packaged.build(backend, source, dest, path);
    task_errors::reports(packaged.root(), build);
}

fn task_error_rows(packaged: &Packaged, backend: &str, path: &Path) {
    let build = |source: &Path, dest: &Path| packaged.build(backend, source, dest, path);
    task_errors::rows(packaged.root(), build);
}

fn task_byte_rows(packaged: &Packaged, backend: &str, path: &Path) {
    let build = |source: &Path, dest: &Path| packaged.build(backend, source, dest, path);
    task_errors::bytes(packaged.root(), build);
}

fn byte_chunks(packaged: &Packaged, backend: &str, path: &Path) {
    let build = |source: &Path, dest: &Path| packaged.build(backend, source, dest, path);
    task_errors::chunks(packaged.root(), build);
}

fn text_reads(packaged: &Packaged, backend: &str, path: &Path) {
    let build = |source: &Path, dest: &Path| packaged.build(backend, source, dest, path);
    texts::reads(packaged.root(), build);
}

fn text_devices(packaged: &Packaged, backend: &str, path: &Path) {
    let build = |source: &Path, dest: &Path| packaged.build(backend, source, dest, path);
    texts::devices(packaged.root(), build);
}

fn text_names(packaged: &Packaged, backend: &str, path: &Path) {
    let build = |source: &Path, dest: &Path| packaged.build(backend, source, dest, path);
    texts::names(packaged.root(), build);
}

fn text_tasks(packaged: &Packaged, backend: &str, path: &Path) {
    let build = |source: &Path, dest: &Path| packaged.build(backend, source, dest, path);
    texts::tasks(packaged.root(), build);
}

fn text_refused(packaged: &Packaged, backend: &str, path: &Path) {
    let build = |source: &Path, dest: &Path| packaged.build(backend, source, dest, path);
    texts::refused(packaged.root(), build);
}

fn replacement_names(packaged: &Packaged, backend: &str, path: &Path) {
    let build = |source: &Path, dest: &Path| packaged.build(backend, source, dest, path);
    replacements::names(build);
}

fn replacement_unsupported(packaged: &Packaged, backend: &str, path: &Path) {
    let build = |source: &Path, dest: &Path| packaged.build(backend, source, dest, path);
    replacements::unsupported(build);
}

fn replacement_devices(packaged: &Packaged, backend: &str, path: &Path) {
    let build = |source: &Path, dest: &Path| packaged.build(backend, source, dest, path);
    replacements::devices(backend == "cranelift", build);
}

fn replacement_tasks(packaged: &Packaged, backend: &str, path: &Path) {
    let build = |source: &Path, dest: &Path| packaged.build(backend, source, dest, path);
    replacements::tasks(build);
}

fn replacement_readers(packaged: &Packaged, backend: &str, path: &Path) {
    let build = |source: &Path, dest: &Path| packaged.build(backend, source, dest, path);
    replacements::readers(build);
}

fn replacement_store(packaged: &Packaged, backend: &str, path: &Path) {
    let build = |source: &Path, dest: &Path| packaged.build(backend, source, dest, path);
    replacements::store(build);
}

fn word_count_limits(packaged: &Packaged, backend: &str, path: &Path) {
    let build = |source: &Path, dest: &Path| packaged.build(backend, source, dest, path);
    word_counts::limits(packaged.root(), backend == "cranelift", build);
}

fn word_count_grants(packaged: &Packaged, backend: &str, path: &Path) {
    let build = |source: &Path, dest: &Path| packaged.build(backend, source, dest, path);
    word_counts::grants(packaged.root(), backend == "cranelift", build);
}

fn word_count_example(packaged: &Packaged, backend: &str, path: &Path) {
    let build = |source: &Path, dest: &Path| packaged.build(backend, source, dest, path);
    word_counts::example(packaged.root(), backend == "cranelift", build);
}

fn word_count_characters(packaged: &Packaged, backend: &str, path: &Path) {
    let build = |source: &Path, dest: &Path| packaged.build(backend, source, dest, path);
    word_counts::characters(packaged.root(), build);
}

fn word_count_devices(packaged: &Packaged, backend: &str, path: &Path) {
    let build = |source: &Path, dest: &Path| packaged.build(backend, source, dest, path);
    word_counts::devices(packaged.root(), backend == "cranelift", build);
}

fn task_pipes(packaged: &Packaged, backend: &str, path: &Path) {
    let build = |source: &Path, dest: &Path| packaged.build(backend, source, dest, path);
    task_effects::pipes(packaged.root(), build);
}

fn task_release_reserve(packaged: &Packaged, backend: &str, path: &Path) {
    let build = |source: &Path, dest: &Path| {
        let mut command = packaged.build_with_cc(backend, source, dest, path);
        command.args(["--linker", "auto"]);
        command
    };
    task_effects::release_reserve(packaged.root(), path, build);
}

fn task_reserve(packaged: &Packaged, backend: &str, path: &Path) {
    let build = |source: &Path, dest: &Path| {
        let mut command = packaged.build_with_cc(backend, source, dest, path);
        command.args(["--linker", "auto"]);
        command
    };
    task_effects::reserve(packaged.root(), path, build);
}

fn task_file_reserve(packaged: &Packaged, backend: &str, path: &Path) {
    let build = |source: &Path, dest: &Path| {
        let mut command = packaged.build_with_cc(backend, source, dest, path);
        command.args(["--linker", "auto"]);
        command
    };
    task_effects::file_reserve(packaged.root(), path, build);
}

fn task_exhausted_output(packaged: &Packaged, backend: &str, path: &Path) {
    let build = |source: &Path, dest: &Path| packaged.build(backend, source, dest, path);
    task_effects::exhausted(packaged.root(), build);
}

fn task_group_turns(packaged: &Packaged, backend: &str, path: &Path) {
    let build = |source: &Path, dest: &Path| packaged.build(backend, source, dest, path);
    task_groups::turns(packaged.root(), build);
}

fn task_group_results(packaged: &Packaged, backend: &str, path: &Path) {
    let build = |source: &Path, dest: &Path| packaged.build(backend, source, dest, path);
    task_groups::owned(packaged.root(), build);
}

fn task_group_cancels(packaged: &Packaged, backend: &str, path: &Path) {
    let build = |source: &Path, dest: &Path| packaged.build(backend, source, dest, path);
    task_groups::cancelled(packaged.root(), build);
}

fn task_group_values(packaged: &Packaged, backend: &str, path: &Path) {
    let build = |source: &Path, dest: &Path| packaged.build(backend, source, dest, path);
    task_groups::values(packaged.root(), build);
}

fn task_group_rights(packaged: &Packaged, backend: &str, path: &Path) {
    let build = |source: &Path, dest: &Path| packaged.build(backend, source, dest, path);
    task_groups::rights(packaged.root(), build);
}

fn task_group_nesting(packaged: &Packaged, backend: &str, path: &Path) {
    let build = |source: &Path, dest: &Path| packaged.build(backend, source, dest, path);
    task_groups::nested(packaged.root(), build);
}

fn task_group_stops(packaged: &Packaged, backend: &str, path: &Path) {
    let build = |source: &Path, dest: &Path| packaged.build(backend, source, dest, path);
    task_groups::stopped(packaged.root(), build);
}

fn task_group_failures(packaged: &Packaged, backend: &str, path: &Path) {
    let build = |source: &Path, dest: &Path| packaged.build(backend, source, dest, path);
    task_groups::failures(packaged.root(), build);
}

fn task_group_programs(packaged: &Packaged, backend: &str, path: &Path) {
    let build = |source: &Path, dest: &Path| packaged.build(backend, source, dest, path);
    task_groups::programs(packaged.root(), build);
}

fn task_group_stacks(packaged: &Packaged, backend: &str, path: &Path) {
    let build = |source: &Path, dest: &Path| packaged.build(backend, source, dest, path);
    task_groups::crowded(packaged.root(), build);
    task_groups::crowded_releases(packaged.root(), build);
    task_groups::deadline_left(packaged.root(), build);
}

fn ordered_provider(packaged: &Packaged, backend: &str, path: &Path) {
    provider::verify(packaged.root(), backend, path, |source, dest| {
        packaged.build(backend, source, dest, path)
    });
}

fn file_effects(packaged: &Packaged, backend: &str, path: &Path) {
    files::verify(packaged.root(), backend, path, |source, dest| {
        packaged.build(backend, source, dest, path)
    });
}

fn older_kernels(packaged: &Packaged, backend: &str, path: &Path) {
    let build = |source: &Path, dest: &Path| packaged.build(backend, source, dest, path);
    older_kernels::verify(build);
}

fn effect_kinds(packaged: &Packaged, backend: &str, path: &Path) {
    let build = |source: &Path, dest: &Path| packaged.build(backend, source, dest, path);
    effects::kinds(packaged.root(), backend, path, build, false);
}

fn effect_mains(packaged: &Packaged, backend: &str, path: &Path) {
    let build = |source: &Path, dest: &Path| packaged.build(backend, source, dest, path);
    effects::kinds(packaged.root(), backend, path, build, true);
}

fn effect_values(packaged: &Packaged, backend: &str, path: &Path) {
    effects::values(packaged.root(), backend, path, |source, dest| {
        packaged.build(backend, source, dest, path)
    });
}

fn arguments(packaged: &Packaged, backend: &str, path: &Path) {
    effects::arguments(packaged.root(), backend, path, |source, dest| {
        packaged.build(backend, source, dest, path)
    });
}

fn bytes_and_views(packaged: &Packaged, backend: &str, path: &Path) {
    bytes_part(packaged, backend, path, |at| at < 6);
}

fn bytes_and_offsets(packaged: &Packaged, backend: &str, path: &Path) {
    bytes_part(packaged, backend, path, |at| at >= 6);
}

fn bytes_part(packaged: &Packaged, backend: &str, path: &Path, part: fn(usize) -> bool) {
    let build = |backend: &str, input: &Path, destination: &Path, path: &Path| {
        packaged.build(backend, input, destination, path)
    };
    bytes::verify(packaged.root(), backend, path, &build, part);
}

fn bytes_programs(packaged: &Packaged, backend: &str, path: &Path) {
    let build = |backend: &str, input: &Path, destination: &Path, path: &Path| {
        packaged.build(backend, input, destination, path)
    };
    bytes::verify_programs(packaged.root(), backend, path, &build);
}

fn timestamps(packaged: &Packaged, backend: &str, path: &Path) {
    let build = |backend: &str, input: &Path, destination: &Path, path: &Path| {
        packaged.build(backend, input, destination, path)
    };
    time::verify(packaged.root(), backend, path, &build);
}

fn compiler_warnings(packaged: &Packaged, backend: &str, path: &Path) {
    let build = |backend: &str, input: &Path, destination: &Path, path: &Path| {
        packaged.build(backend, input, destination, path)
    };
    warnings::verify(packaged.root(), backend, path, &build);
}

fn wall_clock(packaged: &Packaged, backend: &str, path: &Path) {
    let build = |source: &Path, dest: &Path| packaged.build(backend, source, dest, path);
    time::verify_clock(packaged.root(), backend, path, &build);
}

fn monotonic_clock(packaged: &Packaged, backend: &str, path: &Path) {
    let build = |source: &Path, dest: &Path| packaged.build(backend, source, dest, path);
    monotonic::verify_packaged(packaged.root(), backend, path, &build);
}

fn monotonic_reports(packaged: &Packaged, backend: &str, path: &Path) {
    let build = |source: &Path, dest: &Path| packaged.build(backend, source, dest, path);
    monotonic::verify_reports(packaged.root(), backend, path, &build);
}

fn clock_grants(packaged: &Packaged, backend: &str, path: &Path) {
    let build = |source: &Path, dest: &Path| packaged.build(backend, source, dest, path);
    monotonic::verify_grants(packaged.root(), backend, path, &build);
}

fn durations(packaged: &Packaged, backend: &str, path: &Path) {
    let build = |backend: &str, input: &Path, destination: &Path, path: &Path| {
        packaged.build(backend, input, destination, path)
    };
    monotonic::verify_values(packaged.root(), backend, path, &build);
}

/// Stock builds against the same expectations as the packaged ones, which
/// `monotonic_clock` tests.
#[test]
fn stock_clocks() {
    if rust_backend::asked().is_none() {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let path = std::env::var_os("PATH").unwrap();
    monotonic::verify_stock(root.path(), Path::new(&path));
}

fn clock_refusals(packaged: &Packaged, backend: &str, path: &Path) {
    let build = |source: &Path, dest: &Path| packaged.build(backend, source, dest, path);
    time::verify_clock_refusals(packaged.root(), backend, &build);
}

fn timestamp_tasks(packaged: &Packaged, backend: &str, path: &Path) {
    let build = |source: &Path, dest: &Path| packaged.build(backend, source, dest, path);
    time::verify_tasks(packaged.root(), backend, path, &build);
}

// LLVM takes minutes on whole programs, because every helper is inlined into
// one function (bn-2f6o).
#[test]
fn tstat() {
    on_backend("cranelift", |packaged, backend, path| {
        programs::tstat(packaged.root(), backend, |source, dest| {
            packaged.build(backend, source, dest, path)
        });
    });
}

#[test]
fn csv_totals() {
    on_backend("cranelift", |packaged, backend, path| {
        programs::csv_totals(packaged.root(), backend, |source, dest| {
            packaged.build(backend, source, dest, path)
        });
    });
}

fn byte_builders(packaged: &Packaged, backend: &str, path: &Path) {
    let build = |backend: &str, input: &Path, destination: &Path, path: &Path| {
        packaged.build(backend, input, destination, path)
    };
    builders::verify(packaged.root(), backend, path, &build);
    builders::verify_growth(packaged.root(), backend, path, &build);
}

fn json_documents(packaged: &Packaged, backend: &str, path: &Path) {
    let build = |backend: &str, source: &Path, dest: &Path, path: &Path| {
        packaged.build(backend, source, dest, path)
    };
    json::verify(packaged.root(), backend, path, &build);
    json::verify_long(packaged.root(), backend, path);
}

fn json_numbers(packaged: &Packaged, backend: &str, path: &Path) {
    let build = |backend: &str, source: &Path, dest: &Path, path: &Path| {
        packaged.build(backend, source, dest, path)
    };
    json::verify_numbers(packaged.root(), backend, path, &build);
}

fn token_packages(packaged: &Packaged, backend: &str, path: &Path) {
    json::verify_packages(packaged.root(), backend, path);
}

fn joined_text(packaged: &Packaged, backend: &str, path: &Path) {
    let build = |backend: &str, source: &Path, dest: &Path, path: &Path| {
        packaged.build(backend, source, dest, path)
    };
    json::verify_text(packaged.root(), backend, path, &build);
}

/// One vector reads plain numbers or a list, in either launcher.
fn vector_inputs(packaged: &Packaged, backend: &str, path: &Path) {
    let root = packaged.root();
    for (name, body) in [
        ("array", "sum(xs)"),
        ("fold", "fold((a, b) ↦ a + b, 0, xs)"),
    ] {
        let source = root.join(format!("vector-{name}.tes"));
        let program = root.join(format!("vector-{name}-{backend}"));
        fs::write(&source, format!("main(xs: Vec Int n) → Int ← {body}\n")).unwrap();
        success(
            &packaged
                .build(backend, &source, &program, path)
                .output()
                .unwrap(),
        );
        for input in ["1 2 3", "1\n2\n3\n", "[[1, 2, 3]]"] {
            let file = root.join("vector-input");
            fs::write(&file, input).unwrap();
            let output = Command::new(&program).arg(&file).output().unwrap();
            success(&output);
            assert_eq!(
                String::from_utf8_lossy(&output.stdout).trim(),
                "⟨result: 6⟩",
                "{name} {input:?}"
            );
        }
    }
}

fn error_sets(packaged: &Packaged, backend: &str, path: &Path) {
    let build = |source: &Path, dest: &Path| packaged.build(backend, source, dest, path);
    csv::verify_errors(packaged.root(), backend, path, &build);
}

fn csv_files(packaged: &Packaged, backend: &str, path: &Path) {
    let build = |source: &Path, dest: &Path| packaged.build(backend, source, dest, path);
    csv::verify(packaged.root(), backend, path, &build);
}

#[test]
fn csv_files_on_cranelift() {
    on_backend("cranelift", csv_files);
}

#[test]
#[ignore = "LLVM needs over a minute for one large function (bn-2f6o)"]
fn csv_files_on_llvm() {
    on_backend("llvm", csv_files);
}

#[test]
fn scalar_programs_and_snapshots() {
    let packaged = Packaged::new();
    let root = packaged.root();
    let source = root.join("main.tes");
    let build = |backend: &str, input: &Path, destination: &Path, path: &Path| {
        packaged.build(backend, input, destination, path)
    };
    let stock = rust_backend::asked().map(|rust| {
        let stock = root.join("stock");
        let mut command = Command::new(TESSERA);
        command.args(["build", "--backend", rust]).arg(&source);
        success(&command.arg("-o").arg(&stock).output().unwrap());
        stock
    });
    let reference = |input: &str, path: &Path| {
        let mut run = Command::new(TESSERA);
        call(run.arg("run").arg(&source).arg("--json"), path, input)
    };
    let mut dumps = Dumps::default();
    for backend in ["cranelift", "llvm"] {
        let Some(path) = packaged.tools(backend) else {
            continue;
        };
        let destination = root.join(backend);
        let dump = root.join(format!("{backend}.ssa"));
        let result = build(backend, &source, &destination, path)
            .arg("--dump-ssa")
            .arg(&dump)
            .args([
                "--dependency-inventory",
                "--build-timings",
                "--native-fusion",
            ])
            .output()
            .unwrap();
        success(&result);
        let inventory: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
        assert_eq!(inventory["backend"], backend);
        let expected = match test_linker() {
            "mold" => "mold",
            "default" | "builtin" => "builtin",
            "auto" if path.join("ld.mold").exists() => "mold",
            _ => "system",
        };
        assert_eq!(inventory["linker"], expected);
        assert_eq!(inventory["target_cpu"], "x86-64-baseline");
        assert_eq!(inventory["launcher"], "native-launcher-v1");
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
            "metadata_write",
            "link_publish",
        ] {
            assert!(timing["stages_ns"][stage].is_u64(), "{timing}");
        }
        let text = fs::read_to_string(&dump).unwrap();
        assert!(text.contains("checked.div"), "{text}");
        assert!(text.contains("helper.tes"), "{text}");
        assert!(text.contains("fusion=not-applicable"), "{text}");
        dumps.compare("scalar", &text);

        let snapshot_dump = snapshots::verify(
            root,
            &source,
            &destination,
            stock.as_deref(),
            backend,
            path,
            |input, output| build(backend, input, output, path),
        );
        dumps.compare("snapshots", &snapshot_dump);

        for input in ["6 3", "-7 0", "1 0", "9223372036854775807 1", "one two"] {
            let expected = reference(input, path);
            for program in std::iter::once(&destination).chain(&stock) {
                let actual = call(Command::new(program).arg("--json"), path, input);
                if snapshots::too_large(input, &actual) {
                    continue;
                }
                assert_eq!(actual.status, expected.status, "{input}");
                assert_eq!(actual.stdout, expected.stdout, "{input}");
                if !actual.status.success() {
                    let parse =
                        |bytes: &[u8]| serde_json::from_slice::<serde_json::Value>(bytes).unwrap();
                    assert_eq!(parse(&actual.stderr), parse(&expected.stderr), "{input}");
                }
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
        assert_eq!(fs::read_to_string(&dump).unwrap(), text);
    }
}

#[test]
fn array_programs() {
    let packaged = Packaged::new();
    let root = packaged.root();
    let build = |backend: &str, input: &Path, destination: &Path, path: &Path| {
        packaged.build(backend, input, destination, path)
    };
    let mut dumps = Dumps::default();
    for backend in ["cranelift", "llvm"] {
        let Some(path) = packaged.tools(backend) else {
            continue;
        };
        // The stock kernel multiplies 4 rows by 16 columns at a time, narrow
        // cells only.
        let cells = |scale: i64| {
            let cell = |i: i64| (i * 7 % 23 - 11) * if i < 12 { 1 } else { scale };
            (0..60).map(|i| format!("{} ", cell(i))).collect::<String>()
        };
        let (narrow, wide) = (cells(1), cells(1 << 40));
        let matrix_rows: &[(&str, &[&str])] = &[
            (&narrow, &["--dims", "m=4,k=3,n=16"]),
            (&wide, &["--dims", "m=4,k=3,n=16"]),
            // At the bound that proves a product safe, then just past it.
            ("9223372036854775807 1", &["--dims", "m=1,k=1,n=1"]),
            ("-9223372036854775808 1", &["--dims", "m=1,k=1,n=1"]),
            (
                "4611686018427387904 4611686018427387904 1 -1",
                &["--dims", "m=1,k=2,n=1"],
            ),
            // The first failing cell decides between sum and product.
            ("9223372036854775807 1 1 2 1 0", &["--dims", "m=1,k=2,n=2"]),
            ("9223372036854775807 1 2 1 0 1", &["--dims", "m=1,k=2,n=2"]),
            ("1 2 3 4 5 6 7 8", &["--dims", "m=2,k=2,n=2"]),
            ("", &["--dims", "m=2,k=0,n=3"]),
            ("9223372036854775807 2", &["--dims", "m=1,k=1,n=1"]),
            ("9223372036854775807 1 1 1", &["--dims", "m=1,k=2,n=1"]),
            ("bad", &["--dims", "m=1,k=1,n=1"]),
            ("1", &["--max-work=0"]),
        ];
        for (name, rows) in [
            ("matrix", matrix_rows),
            ("array", &[("", &[][..]), ("bad", &["--max-work=0"])][..]),
            (
                "vector",
                &[("-1 2 3", &[][..]), ("9223372036854775807 1", &[])][..],
            ),
            (
                "fusion",
                &[
                    ("1 2 3 2", &[][..]),
                    ("4611686018427387904 9223372036854775807 2", &[]),
                ][..],
            ),
            ("chain", &[("1 2 3", &[][..])][..]),
            (
                "helpers",
                &[
                    ("1 2 3", &["--dims", "n=1,m=2"][..]),
                    ("", &["--dims", "n=0,m=0"]),
                    ("3e38 1 2", &["--dims", "n=1,m=2"]),
                    ("1 2 3e38", &["--dims", "n=1,m=2"]),
                    ("1 2", &["--dims", "n=1,m=2"]),
                    ("1 2 3", &["--max-work=0"]),
                ][..],
            ),
            (
                "products",
                &[
                    ("1 2", &[][..]),
                    ("", &[]),
                    ("9223372036854775807 1", &[]),
                    ("bad", &[]),
                ][..],
            ),
            (
                "fields",
                &[
                    ("1 2 3", &[][..]),
                    ("", &[]),
                    ("4611686018427387904 1", &[]),
                    ("3037000500 1", &[]),
                    ("1 4611686018427387904", &[]),
                ][..],
            ),
            (
                "take",
                &[
                    ("1 2 3 400", &[][..]),
                    ("1 2", &[]),
                    ("", &[]),
                    ("9223372036854775807 1 7", &[]),
                    ("1 2 3 9223372036854775807 9223372036854775807", &[]),
                ][..],
            ),
        ] {
            let input_source = root.join(format!("{name}.tes"));
            let executable = root.join(format!("{backend}-{name}"));
            let mut command = build(backend, &input_source, &executable, path);
            let dump = root.join(format!("{backend}-{name}.ssa"));
            if matches!(name, "fusion" | "vector" | "array" | "take" | "fields") {
                command.arg("--native-fusion");
            }
            let explain = matches!(
                name,
                "fusion" | "vector" | "chain" | "array" | "take" | "products" | "fields"
            );
            if explain {
                command.arg("--dump-ssa").arg(&dump);
            }
            let result = command.arg("--dependency-inventory").output().unwrap();
            success(&result);
            if explain {
                let text = fs::read_to_string(dump).unwrap();
                dumps.compare(name, &text);
                assert!(text.contains("comparison-path=ordered"), "{text}");
                let explanations: &[&str] = match name {
                    "fusion" => &[
                        "fn3 \"fused_slot2\"",
                        "fusion=selected regions=1",
                        "fusion-region stages=1..4 kernel=fn3 operand-slots=[0, 1] result=sum result-slot=4",
                        "fusion-barrier start=0 before=0 reason=input-admission",
                        "fusion-fallback=ordered reason=dense-input-shapes-differ",
                        "fusion-failure-replay=source-stage-order then logical-lane-order",
                        "ordered: stage=3 result-slot=4 sum kernel=fn2 operand-slots=[3]",
                        "ordered: cells needed until: slot0=stage1 slot1=stage2 slot2=stage2 slot3=stage3 slot4=end",
                    ],
                    "vector" => &[
                        "fusion=no-eligible-region regions=0",
                        "fusion-barrier start=0 before=0 reason=filter",
                    ],
                    "array" => &[
                        "fusion=no-eligible-region regions=0",
                        "ordered: publish slot=0",
                        "ordered: cells needed until: slot0=end",
                    ],
                    "take" => &[
                        "fn0 \"slot2_sum\"",
                        "fusion=no-eligible-region regions=0",
                        "fusion-barrier start=0 before=0 reason=take-view",
                        "ordered: stage=0 result-slot=1 take-view source-slot=0 prefix=3 checked-length",
                        "ordered: stage=1 result-slot=2 sum kernel=fn0 operand-slots=[1]",
                    ],
                    "products" => &[
                        "ordered: publish fields after success in source order: size=slot2, total=slot1",
                    ],
                    "fields" => &[
                        "fusion=selected regions=2",
                        "fusion-region stages=0..2 kernel=fn3 operand-slots=[0] result=dense result-slot=2",
                        "fusion-region stages=2..4 kernel=fn4 operand-slots=[2, 0] result=sum result-slot=4",
                        // Both additions use one kernel.
                        "ordered: stage=0 result-slot=1 pointwise kernel=fn0 operand-slots=[0, 0]",
                        "ordered: stage=2 result-slot=3 pointwise kernel=fn0 operand-slots=[2, 0]",
                        "ordered: publish fields after success in source order: x=slot2, s=slot4",
                    ],
                    "chain" => &[
                        "fusion=disabled regions=0",
                        "ordered: cells needed until: slot0=stage2 slot1=stage1 slot2=stage2 slot3=end",
                    ],
                    _ => unreachable!(),
                };
                for explanation in explanations {
                    assert!(text.contains(explanation), "{explanation}\n{text}");
                }
                if name == "take" {
                    // Only `main`'s sum kernel is emitted; the unreachable
                    // `frequencies` helper never enters the module or the
                    // artifact.
                    assert_eq!(text.matches("\nfn").count(), 1, "{text}");
                    assert!(!text.contains("frequencies") && !text.contains("unselected"));
                    let artifact = fs::read(&executable).unwrap();
                    let mut absent = vec![&b"\0frequencies"[..], b"unselected", b"tessera_fn_1"];
                    // A launcher image has the whole runtime.
                    if test_linker() != "builtin" {
                        absent.extend([&b"frequencies"[..], b"nc_rows_f"]);
                    }
                    for absent in absent {
                        assert!(
                            !artifact.windows(absent.len()).any(|w| w == absent),
                            "{}",
                            String::from_utf8_lossy(absent)
                        );
                    }
                    assert!(artifact.windows(12).any(|w| w == b"tessera_fn_0"));
                }
            }
            let inventory: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
            assert_eq!(inventory["launcher"], "native-launcher-v1");
            assert_eq!(inventory["backend"], backend);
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
            for (input, args) in rows {
                let expected = call(
                    Command::new(TESSERA)
                        .arg("run")
                        .arg(&input_source)
                        .args(*args)
                        .arg("--json"),
                    path,
                    input,
                );
                let actual = call(
                    Command::new(&executable).args(*args).arg("--json"),
                    path,
                    input,
                );
                if limit::stopped_at_limit(&actual, &expected, true) {
                    continue;
                }
                assert_eq!(actual.status, expected.status, "{name}: {input:?} {args:?}");
                assert_eq!(actual.stdout, expected.stdout, "{name}: {input:?} {args:?}");
                assert_eq!(actual.stderr, expected.stderr, "{name}: {input:?} {args:?}");
                if !actual.status.success() {
                    assert!(actual.stdout.is_empty());
                }
            }
        }
    }
}

fn text_programs(packaged: &Packaged, backend: &str, path: &Path) {
    let root = packaged.root();
    let build = |backend: &str, input: &Path, destination: &Path, path: &Path| {
        packaged.build(backend, input, destination, path)
    };
    let frozen: Vec<serde_json::Value> = serde_json::from_str(include_str!(
        "../src/composite/arrays/native_ssa/tests/trial_inputs.json"
    ))
    .unwrap();
    let frozen_text = frozen
        .iter()
        .filter(|row| row["name"] == "text")
        .map(|row| serde_json::to_vec(&serde_json::json!([row["input"]])).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(frozen_text.len(), 8);
    for (name, _, rows) in TEXT_CASES {
        let input_source = root.join(format!("{name}.tes"));
        let executable = root.join(format!("{backend}-{name}"));
        success(
            &build(backend, &input_source, &executable, path)
                .output()
                .unwrap(),
        );
        let frozen = if *name == "text" {
            frozen_text.as_slice()
        } else {
            &[]
        };
        for input in rows.iter().copied().chain(frozen.iter().map(Vec::as_slice)) {
            for flags in [&[][..], &["--json"][..]] {
                let expected = call_bytes(
                    Command::new(TESSERA)
                        .arg("run")
                        .arg(&input_source)
                        .args(flags),
                    path,
                    input,
                );
                let actual = call_bytes(Command::new(&executable).args(flags), path, input);
                assert_eq!(
                    (actual.status, actual.stdout, actual.stderr),
                    (expected.status, expected.stdout, expected.stderr),
                    "{backend} {name} {} {flags:?}",
                    String::from_utf8_lossy(input)
                );
            }
        }
        if *name == "text" {
            let input_file = root.join("text.json");
            fs::write(&input_file, br#"["a\u0000b\u03bb"]"#).unwrap();
            let expected = call(
                Command::new(TESSERA)
                    .arg("run")
                    .arg(&input_source)
                    .arg(&input_file),
                path,
                "",
            );
            let actual = call(Command::new(&executable).arg(&input_file), path, "");
            success(&expected);
            success(&actual);
            assert_eq!(actual.stdout, expected.stdout);
        }
        if matches!(*name, "text" | "split-count") {
            for memory in ["--max-memory=0", "--max-memory=7", "--max-memory=100"] {
                let input = if *name == "text" {
                    r#"["a\u0000b"]"#
                } else {
                    r#"["a",","]"#
                };
                let expected = call(
                    Command::new(TESSERA)
                        .arg("run")
                        .arg(&input_source)
                        .args([memory, "--json"]),
                    path,
                    input,
                );
                let actual = call(
                    Command::new(&executable).args([memory, "--json"]),
                    path,
                    input,
                );
                assert_eq!(
                    (actual.status, actual.stdout, actual.stderr),
                    (expected.status, expected.stdout, expected.stderr),
                    "{backend} {name} {memory}"
                );
            }
        }
    }
}

fn refusals(packaged: &Packaged, backend: &str, path: &Path) {
    let root = packaged.root();
    let runtime = root.join("runtime");
    let unsupported = root.join("unsupported.tes");
    let missing_text_requirement = root.join("no-text-requirement.json");
    let rejected = root.join("rejected");
    let build = |backend: &str, input: &Path, destination: &Path, path: &Path| {
        packaged.build(backend, input, destination, path)
    };
    let reject = || {
        build(backend, &unsupported, &rejected, path)
            .args(["--native-snapshots", "--json"])
            .output()
            .unwrap()
    };
    let error = reject();
    assert!(!error.status.success() && !rejected.exists());
    assert_eq!(error.stderr, reject().stderr);
    assert!(
        String::from_utf8_lossy(&error.stderr).contains(
            "unsupported.tes:2: --native-snapshots does not support effects or tasks ('print'); leave it out"
        )
    );
    for fixture in ["concurrent-pair.tes", "native-task-owners.tes"] {
        let source = Path::new("tests/fixtures/tasks").join(fixture);
        let task = build(backend, &source, &rejected, path)
            .args(["--native-fusion", "--json"])
            .output()
            .unwrap();
        assert_eq!(task.status.code(), Some(1), "{backend}: {fixture}");
        assert!(task.stdout.is_empty() && !rejected.exists());
        let failure: serde_json::Value = serde_json::from_slice(&task.stderr).unwrap();
        assert_eq!(failure["class"], "unsupported_target");
        assert_eq!(failure["target"], "native-ssa");
        let message = failure["message"].as_str().unwrap();
        assert!(
            message.contains("--native-fusion does not support effects or tasks ('"),
            "{message}"
        );
    }
    let no_text = Command::new(TESSERA)
        .arg("build")
        .arg(root.join("text.tes"))
        .arg("-o")
        .arg(&rejected)
        .args(["--backend", backend, "--runtime-dir"])
        .arg(&runtime)
        .arg("--runtime-requirement")
        .arg(&missing_text_requirement)
        .arg("--json")
        .env("PATH", path)
        .output()
        .unwrap();
    assert!(!no_text.status.success() && !rejected.exists());
    assert!(
        String::from_utf8_lossy(&no_text.stderr)
            .contains("packaged runtime does not advertise text")
    );
    let effect = build(backend, &root.join("effect.tes"), &rejected, path)
        .arg("--native-fusion")
        .arg("--json")
        .output()
        .unwrap();
    assert!(!effect.status.success() && !rejected.exists());
    assert!(String::from_utf8_lossy(&effect.stderr).contains("does not support effects"));
    for (name, _, message) in REFUSED_PRODUCTS {
        let refusal = build(backend, &root.join(format!("{name}.tes")), &rejected, path)
            .arg("--json")
            .output()
            .unwrap();
        assert_eq!(refusal.status.code(), Some(1), "{backend}: {name}");
        assert!(refusal.stdout.is_empty() && !rejected.exists(), "{name}");
        let failure: serde_json::Value = serde_json::from_slice(&refusal.stderr).unwrap();
        assert_eq!(failure["class"], "unsupported_target", "{name}");
        assert!(
            failure["message"].as_str().unwrap().contains(message),
            "{name}: {failure}"
        );
    }
}

#[test]
fn unavailable_backends_and_altered_packages() {
    let packaged = Packaged::new();
    let root = packaged.root();
    let source = root.join("main.tes");
    let runtime = root.join("runtime");
    let requirement = root.join("requirement.json");
    let tools = packaged.tools.clone();
    let build = |backend: &str, input: &Path, destination: &Path, path: &Path| {
        packaged.build(backend, input, destination, path)
    };
    if !cfg!(feature = "native-cranelift") {
        let (backend, message) = ("cranelift", "without the native-cranelift feature");
        let destination = root.join("unavailable");
        let missing = || {
            build(backend, &source, &destination, &tools)
                .arg("--json")
                .output()
                .unwrap()
        };
        let error = missing();
        assert!(!error.status.success() && !destination.exists());
        assert_eq!(error.stderr, missing().stderr);
        assert!(String::from_utf8_lossy(&error.stderr).contains(message));
    }

    let mut old_requirement: serde_json::Value =
        serde_json::from_slice(&fs::read(&requirement).unwrap()).unwrap();
    old_requirement["components"] = serde_json::json!(["cpu-core-v1", "scalar-launcher-v1"]);
    let scalar_requirement = root.join("scalar-requirement.json");
    fs::write(&scalar_requirement, old_requirement.to_string()).unwrap();
    let rejected = root.join("wrong-package");
    let error = Command::new(TESSERA)
        .arg("build")
        .arg(root.join("matrix.tes"))
        .arg("-o")
        .arg(&rejected)
        .args(["--backend", "llvm", "--runtime-dir"])
        .arg(&runtime)
        .arg("--runtime-requirement")
        .arg(&scalar_requirement)
        .env("PATH", &tools)
        .output()
        .unwrap();
    assert!(!error.status.success() && !rejected.exists());
    assert!(
        String::from_utf8_lossy(&error.stderr)
            .contains("must select cpu-core-v1 and native-launcher-v1")
    );

    let file = match test_linker() {
        "default" | "builtin" => "launcher-v1.image",
        _ => "launcher-v1.o",
    };
    let launcher = runtime.join(file);
    let mut bytes = fs::read(&launcher).unwrap();
    *bytes.last_mut().unwrap() ^= 1;
    fs::write(&launcher, bytes).unwrap();
    let rejected = root.join("corrupt-launcher");
    let error = build("llvm", &source, &rejected, &tools)
        .arg("--json")
        .output()
        .unwrap();
    assert!(!error.status.success() && !rejected.exists());
    assert!(String::from_utf8_lossy(&error.stderr).contains(file));
}
