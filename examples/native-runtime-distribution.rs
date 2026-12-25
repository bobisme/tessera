//! Build the v1 core and native launcher once when assembling a distribution,
//! and include the LLVM helper that `runtime/native_llvm/build.py` built.
#[path = "../runtime/native_cpu/build_images.rs"]
pub(crate) mod image_build;
#[path = "../runtime/native_cpu/build_launcher.rs"]
mod launcher_build;
#[path = "../runtime/native_llvm/locate.rs"]
pub(crate) mod llvm_helper;
#[path = "../src/native_runtime_package.rs"]
mod package;
use package::{Identity, Requirement, Spec};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    path::{Path, PathBuf},
    process::{Command, ExitCode},
};
use tessera::native_build::{
    LAUNCHER_COMPONENT as LAUNCHER, LLVM_HELPER, LLVM_HELPER_FEATURE,
    PROVIDER_COMPONENT as PROVIDER,
};

const LAUNCHER_FILE: &str = "launcher-v1.o";
const PROVIDER_FILE: &str = "provider-launcher-v1.o";
const IMAGE_FILE: &str = "launcher-v1.image";
const PROVIDER_IMAGE_FILE: &str = "provider-launcher-v1.image";
/// Licenses of the code inside the helper.
const LLVM_NOTICES_FILE: &str = "tessera-llvm-NOTICES.txt";
const STRIP_FLAGS: &[&str] = &["--strip-debug"];

fn executable(name: &str) -> Result<PathBuf, String> {
    let path = Path::new(name);
    if path.components().count() > 1 {
        return fs::canonicalize(path).map_err(|e| format!("compiler {name}: {e}"));
    }
    for dir in env::split_paths(&env::var_os("PATH").unwrap_or_default()) {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return fs::canonicalize(candidate).map_err(|e| format!("compiler {name}: {e}"));
        }
    }
    Err(format!("compiler {name:?} not found on PATH"))
}

fn output(program: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    checked(Command::new(program).args(args))
}

fn checked(command: &mut Command) -> Result<Vec<u8>, String> {
    let program = command.get_program().to_owned();
    let program = Path::new(&program);
    let result = command
        .output()
        .map_err(|e| format!("{}: {e}", program.display()))?;
    if !result.status.success() {
        return Err(format!(
            "{} failed: {}",
            program.display(),
            String::from_utf8_lossy(&result.stderr)
        ));
    }
    let mut bytes = result.stdout;
    bytes.extend_from_slice(&result.stderr);
    Ok(bytes)
}

/// Build a distribution from scratch, in a private build directory.
pub(crate) fn build(root: &Path, source: &Path, compiler: &str) -> Result<String, String> {
    build_in(root, source, compiler, None)
}

/// Build a test package, reusing launcher archives that Cargo finds up to date.
/// Cargo's lock covers concurrent test processes. Only tests may share them.
#[allow(dead_code)]
pub(crate) fn build_shared(root: &Path, source: &Path, compiler: &str) -> Result<String, String> {
    build_in(root, source, compiler, Some(&launcher_build::shared()))
}

fn build_in(
    root: &Path,
    source: &Path,
    compiler: &str,
    shared: Option<&Path>,
) -> Result<String, String> {
    let target = env!("TESSERA_REPLAY_TARGET");
    if target != "x86_64-unknown-linux-gnu" {
        return Err(format!("unsupported distribution target {target}"));
    }
    let cc = executable(compiler)?;
    let helper = match llvm_helper::find(&source.with_file_name("../..")) {
        Ok(path) => Some(path),
        Err(error) if llvm_helper::required() => return Err(error),
        Err(error) => {
            eprintln!("this package cannot build with --backend llvm: {error}");
            None
        }
    };
    let triple = output(&cc, &["-dumpmachine"])?;
    let triple = String::from_utf8(triple).map_err(|e| e.to_string())?;
    if !matches!(
        triple.trim(),
        "x86_64-linux-gnu" | "x86_64-unknown-linux-gnu" | "x86_64-pc-linux-gnu"
    ) {
        return Err(format!(
            "C compiler target {:?} is not x86-64 GNU/Linux",
            triple.trim()
        ));
    }
    let flags = [
        "-std=c11",
        "-O2",
        "-march=x86-64",
        "-fPIC",
        "-ffreestanding",
        "-fno-stack-protector",
        "-Wall",
        "-Wextra",
        "-Werror",
    ];
    let launcher = source.with_file_name("launcher_v1.rs");
    let runtime_dir = source.parent().ok_or("runtime source has no parent")?;
    let rustc = env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
    let rustc = Path::new(&rustc);
    let strip = executable("strip")?;
    let linker =
        String::from_utf8(output(&cc, &["-print-prog-name=ld"])?).map_err(|e| e.to_string())?;
    let linker = executable(linker.trim())?;
    let mut digest = Sha256::new();
    digest.update(env!("TESSERA_BUILD_ID").as_bytes());
    digest.update(fs::read(&cc).map_err(|e| format!("read C compiler {}: {e}", cc.display()))?);
    digest.update(output(&cc, &["--version"])?);
    digest.update(triple.as_bytes());
    for file in [
        source.to_path_buf(),
        launcher.clone(),
        source.with_file_name("build_launcher.rs"),
        source.with_file_name("build_images.rs"),
        source.with_file_name("build_pieces.rs"),
        source.with_file_name("Cargo.toml"),
        source.with_file_name("Cargo.lock"),
        source.with_file_name("utf8_v1.rs"),
        source.with_file_name("warnings_v1.rs"),
        source.with_file_name("unicode_v1.rs"),
        source.with_file_name("launcher_wire.rs"),
        source.with_file_name("launcher_flat_wire.rs"),
        source.with_file_name("launcher_flat.rs"),
        source.with_file_name("task_stacks_v1.rs"),
        runtime_dir.join("../../src/task/path.rs"),
        runtime_dir.join("../../src/task/scope.rs"),
        runtime_dir.join("../../src/task/fifo.rs"),
        source.with_file_name("sequence_i64_v1.rs"),
        source.with_file_name("rows_v1.rs"),
        source.with_file_name("schema_v1.rs"),
        runtime_dir.join("../../src/composite/scalars/schema/codec.rs"),
        runtime_dir.join("../../src/composite/scalars/json/native_input.rs"),
        source.with_file_name("launcher_snapshot.rs"),
        source.with_file_name("launcher_array_wire.rs"),
        source.with_file_name("launcher_arrays.rs"),
        source.with_file_name("launcher_views.rs"),
        source.with_file_name("launcher_reuse.rs"),
        source.with_file_name("launcher_provider.rs"),
        source.with_file_name("launcher_files.rs"),
        source.with_file_name("launcher_words.rs"),
        runtime_dir.join("../../src/composite/scalars/streams/words.rs"),
        runtime_dir.join("../../src/modules/bounded_read.rs"),
        runtime_dir.join("../../src/modules/directory_provider.rs"),
        runtime_dir.join("../../src/modules/directory_provider/atomic.rs"),
        runtime_dir.join("../../src/modules/directory_provider/linux.rs"),
        runtime_dir.join("../../src/modules/file_write.rs"),
        runtime_dir.join("../../src/modules/monotonic_clock.rs"),
        runtime_dir.join("../../src/modules/wall_clock.rs"),
        runtime_dir.join("../../src/modules/timestamp_text.rs"),
        source.with_file_name("provider_wire.rs"),
        source.with_file_name("bytes_layout.rs"),
        source.with_file_name("byte_search.rs"),
        source.with_file_name("bytes_v1.rs"),
        source.with_file_name("tokens_v1.rs"),
        source.with_file_name("digest_v1.rs"),
        source.with_file_name("timestamps_v1.rs"),
        source.with_file_name("random_v1.rs"),
        source.with_file_name("random_keys.rs"),
        runtime_dir.join("../../src/random.rs"),
        runtime_dir.join("../../src/composite/scalars/sha256.rs"),
        runtime_dir.join("../../src/composite/scalars/json/lexical.rs"),
        runtime_dir.join("../../src/composite/scalars/json/decode.rs"),
        runtime_dir.join("../../src/composite/scalars/json/quote.rs"),
        source.with_file_name("effects_v1.rs"),
        source.with_file_name("effects_wire.rs"),
        source.with_file_name("io_errors.rs"),
        source.with_file_name("stdio_v1.rs"),
        runtime_dir.join("../../src/array_view.rs"),
        runtime_dir.join("../../src/vector_input.rs"),
        runtime_dir.join("../../src/observe/array_paths.rs"),
        runtime_dir.join("../../src/composite/arrays/runtime.rs"),
        runtime_dir.join("../../src/composite/arrays/failure.rs"),
        runtime_dir.join("../../src/failure_class.rs"),
        runtime_dir.join("../../src/contract_rules.rs"),
    ] {
        let bytes =
            fs::read(&file).map_err(|e| format!("read runtime source {}: {e}", file.display()))?;
        digest.update((bytes.len() as u64).to_le_bytes());
        digest.update(bytes);
    }
    let assembler = output(&cc, &["-print-prog-name=as"])?;
    let assembler = String::from_utf8(assembler).map_err(|e| e.to_string())?;
    let assembler = executable(assembler.trim())?;
    digest.update(
        fs::read(&assembler).map_err(|e| format!("read assembler {}: {e}", assembler.display()))?,
    );
    digest.update(output(&assembler, &["--version"])?);
    digest.update(output(rustc, &["-vV"])?);
    digest.update(output(Path::new(&launcher_build::cargo()), &["--version"])?);
    for tool in [&linker, &strip] {
        digest.update(fs::read(tool).map_err(|e| format!("read tool {}: {e}", tool.display()))?);
        digest.update(output(tool, &["--version"])?);
    }
    for flag in flags
        .iter()
        .chain(launcher_build::CARGO_ARGS)
        .chain(launcher_build::FLAGS)
        .chain(launcher_build::ROOTS)
        .chain(launcher_build::PROVIDER_ROOTS)
        .chain(STRIP_FLAGS)
        .chain(image_build::FLAGS)
    {
        digest.update(flag.as_bytes());
        digest.update([0]);
    }
    if let Some(helper) = &helper {
        let version = String::from_utf8_lossy(&output(helper, &["--version"])?).into_owned();
        if !version.starts_with(llvm_helper::VERSION) {
            return Err(format!(
                "{} is {:?}, expected {:?}",
                helper.display(),
                version.trim(),
                llvm_helper::VERSION
            ));
        }
        digest.update(fs::read(helper).map_err(|e| format!("read {}: {e}", helper.display()))?);
    }
    let mut identity = Identity {
        target: target.into(),
        features: BTreeSet::from([
            "base".into(),
            "array".into(),
            "scalar".into(),
            "text".into(),
            "snapshot".into(),
            tessera::native_build::ARRAY_MAPS_FEATURE.into(),
            tessera::native_build::FLOAT_MATH_FEATURE.into(),
            tessera::native_build::ENTRY_AXES_FEATURE.into(),
            tessera::native_build::ARRAY_BOUNDS_FEATURE.into(),
            tessera::native_build::FLAT_COLLECTION_FEATURE.into(),
            tessera::native_build::FLAT_STRUCTURED_FEATURE.into(),
            tessera::native_build::FLAT_TEXT_FEATURE.into(),
            tessera::native_build::FLAT_VALUES_FEATURE.into(),
            tessera::native_build::FLAT_NESTED_FEATURE.into(),
            tessera::native_build::FLAT_MOVES_FEATURE.into(),
            tessera::native_build::FLAT_BYTES_FEATURE.into(),
            tessera::native_build::BYTES_EXTEND_FEATURE.into(),
            tessera::native_build::TOKENS_FEATURE.into(),
            tessera::native_build::FROM_RUNES_FEATURE.into(),
            tessera::native_build::COMPOSITE_KEY_FEATURE.into(),
            tessera::native_build::JOIN_BYTES_FEATURE.into(),
            tessera::native_build::PACK_FEATURE.into(),
            tessera::native_build::LOSSY_FEATURE.into(),
            tessera::native_build::FIND_FEATURE.into(),
            tessera::native_build::SHA256_FEATURE.into(),
            tessera::native_build::TIMESTAMP_TEXT_FEATURE.into(),
            tessera::native_build::RANDOM_FEATURE.into(),
            tessera::native_build::SHOW_FEATURE.into(),
            tessera::native_build::MATCH_FEATURE.into(),
            tessera::native_build::SCHEMA_FEATURE.into(),
            tessera::native_build::TEXT_EXTEND_FEATURE.into(),
            tessera::native_build::ROWS_GROW_FEATURE.into(),
            tessera::native_build::BYTE_ROWS_FEATURE.into(),
            tessera::native_build::TIMESTAMP_FEATURE.into(),
            tessera::native_build::DURATION_FEATURE.into(),
            tessera::native_build::EXTENT_FEATURE.into(),
            tessera::native_build::ARRAY_FEATURE.into(),
            tessera::native_build::SHAPE_FEATURE.into(),
            tessera::native_build::EFFECTS_FEATURE.into(),
            tessera::native_build::ERROR_SET_FEATURE.into(),
            tessera::native_build::LAUNCHER_IMAGE_FEATURE.into(),
            tessera::native_build::LAUNCHER_PARTS_FEATURE.into(),
            tessera::native_build::LAUNCHER_WARNINGS_FEATURE.into(),
            tessera::native_build::TASK_STACK_FEATURE.into(),
            tessera::native_build::TASK_EFFECT_FEATURE.into(),
        ]),
        abi: "tessera-native-cpu-v1.0".into(),
        toolchain: format!(
            "tessera-build:{};runtime-sha256:{:x}",
            env!("TESSERA_BUILD_ID"),
            digest.finalize()
        ),
    };
    let mut files = vec![
        "cpu-core-v1.o",
        LAUNCHER_FILE,
        PROVIDER_FILE,
        IMAGE_FILE,
        PROVIDER_IMAGE_FILE,
        "runtime-manifest.json",
    ];
    if helper.is_some() {
        identity.features.insert(LLVM_HELPER_FEATURE.into());
        files.extend([LLVM_HELPER, LLVM_NOTICES_FILE]);
    }
    for name in &files {
        match fs::symlink_metadata(root.join(name)) {
            Ok(_) => {
                return Err(format!(
                    "{name} already exists; use a fresh staging directory"
                ));
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("inspect staging directory: {e}")),
        }
    }
    let scratch = tempfile::tempdir_in(root).map_err(|e| format!("stage runtime: {e}"))?;
    let stage = scratch.path();
    let object = stage.join("cpu-core-v1.o");
    checked(
        Command::new(&cc)
            .args(flags)
            .arg("-c")
            .arg(source)
            .arg("-o")
            .arg(&object),
    )?;
    let undefined = Command::new("nm")
        .arg("-u")
        .arg(&object)
        .output()
        .map_err(|e| format!("runtime dependency inspection requires nm: {e}"))?;
    if !undefined.status.success() || !undefined.stdout.is_empty() {
        return Err(format!(
            "runtime object has unresolved dependencies or nm failed: {}{}",
            String::from_utf8_lossy(&undefined.stdout),
            String::from_utf8_lossy(&undefined.stderr)
        ));
    }
    // Each variant writes the same archive name, so each has its own directory.
    let launcher_target = shared.map_or_else(|| stage.join("launcher-target"), Path::to_path_buf);
    let (mut command, archive) =
        launcher_build::archive(runtime_dir, &launcher_target.join("plain"));
    checked(&mut command)?;
    let launcher_object = stage.join(LAUNCHER_FILE);
    checked(
        Command::new(&cc)
            .arg("-r")
            .args(launcher_build::ROOTS)
            .arg("-o")
            .arg(&launcher_object)
            .arg(&archive),
    )?;
    checked(Command::new(&strip).args(STRIP_FLAGS).arg(&launcher_object))?;
    let provider_object = stage.join(PROVIDER_FILE);
    let (mut command, archive) =
        launcher_build::archive_with_provider(runtime_dir, &launcher_target.join("provider"), true);
    checked(&mut command)?;
    checked(
        Command::new(&cc)
            .arg("-r")
            .args(launcher_build::ROOTS)
            .args(launcher_build::PROVIDER_ROOTS)
            .arg("-o")
            .arg(&provider_object)
            .arg(&archive),
    )?;
    checked(Command::new(strip).args(STRIP_FLAGS).arg(&provider_object))?;
    let mut tools = BTreeMap::new();
    let entry = "tessera_launcher_entry_v1";
    for (component, file, output, openings) in [
        (LAUNCHER, LAUNCHER_FILE, IMAGE_FILE, &[entry][..]),
        (
            PROVIDER,
            PROVIDER_FILE,
            PROVIDER_IMAGE_FILE,
            &[entry, "tessera_task_entry_v1"],
        ),
    ] {
        let image = image_build::Image {
            launcher: &stage.join(file),
            core: &object,
            openings,
            output: &stage.join(output),
        };
        image_build::link(&image, &cc, stage, &checked)?;
        let data = fs::read(image.output).map_err(|e| format!("read {output}: {e}"))?;
        tessera::native_link::check_image(&data).map_err(|e| format!("{output}: {e}"))?;
        tools.insert(
            tessera::native_build::launcher_image(component),
            output.into(),
        );
    }
    if let Some(helper) = &helper {
        let staged = stage.join(LLVM_HELPER);
        // Tests share one read-only file instead of copying 38 MB each.
        if shared.is_none() || fs::hard_link(helper, &staged).is_err() {
            fs::copy(helper, &staged).map_err(|e| format!("stage {LLVM_HELPER}: {e}"))?;
        }
        let notices = runtime_dir.join("../native_llvm/NOTICES.txt");
        fs::copy(&notices, stage.join(LLVM_NOTICES_FILE))
            .map_err(|e| format!("stage {}: {e}", notices.display()))?;
        tools.insert(LLVM_HELPER.into(), LLVM_HELPER.into());
    }
    let system = BTreeSet::from(["x86_64-linux-gnu-sysv".to_string()]);
    package::create(
        stage,
        Spec {
            identity,
            components: BTreeMap::from([
                ("cpu-core-v1".into(), "cpu-core-v1.o".into()),
                (LAUNCHER.into(), LAUNCHER_FILE.into()),
                (PROVIDER.into(), PROVIDER_FILE.into()),
            ]),
            component_requirements: BTreeMap::from([
                ("cpu-core-v1".into(), system.clone()),
                (LAUNCHER.into(), system.clone()),
                (PROVIDER.into(), system.clone()),
            ]),
            component_dependencies: BTreeMap::new(),
            tools,
        },
    )?;
    let manifest = fs::read(stage.join("runtime-manifest.json")).map_err(|e| e.to_string())?;
    let value: serde_json::Value = serde_json::from_slice(&manifest).map_err(|e| e.to_string())?;
    let recorded = value["tools"]
        .as_object()
        .ok_or("the manifest has no tools")?;
    let tools = recorded.iter().map(|(name, tool)| {
        let sha256 = tool["sha256"].as_str().ok_or("a tool has no digest")?;
        Ok((name.clone(), sha256.to_owned()))
    });
    let tools = tools.collect::<Result<_, String>>()?;
    let requirement = Requirement {
        identity: serde_json::from_value(value["identity"].clone()).map_err(|e| e.to_string())?,
        components: BTreeSet::from(["cpu-core-v1".into(), LAUNCHER.into()]),
        available_system_requirements: system,
        tools,
    };
    package::verify(stage, &requirement)?;
    for file in files {
        fs::hard_link(stage.join(file), root.join(file))
            .map_err(|e| format!("publish {file}: {e}"))?;
    }
    serde_json::to_string_pretty(&requirement).map_err(|e| e.to_string())
}

fn main() -> ExitCode {
    let args: Vec<_> = env::args_os().collect();
    if args.len() != 3 && args.len() != 4 {
        eprintln!(
            "usage: native-runtime-distribution PACKAGE_DIR runtime/native_cpu/package_core_v1.c [CC]"
        );
        return ExitCode::FAILURE;
    }
    let compiler = args.get(3).and_then(|s| s.to_str()).unwrap_or("cc");
    match build(Path::new(&args[1]), Path::new(&args[2]), compiler) {
        Ok(requirement) => {
            println!("{requirement}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("native-runtime-distribution: {error}");
            ExitCode::FAILURE
        }
    }
}
