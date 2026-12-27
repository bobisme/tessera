//! Build the v1 core and native launcher once when assembling a distribution,
//! and include the LLVM helper that `runtime/native_llvm/build.py` built.
#[path = "../runtime/native_cpu/build_package.rs"]
mod build_package;
#[path = "../runtime/native_llvm/locate.rs"]
pub(crate) mod llvm_helper;
#[path = "../src/native_runtime_package.rs"]
mod package;
#[allow(unused_imports)] // A test refuses what it does not expect.
pub(crate) use build_package::backtraces;
pub(crate) use build_package::image_build;
use build_package::{
    CORE_FILE, CORE_FLAGS, STRIP_FLAGS, executable, launcher_build, launcher_build::launchers,
    output,
};
use package::{Identity, Requirement, Spec};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    path::Path,
    process::ExitCode,
};
use tessera::native_build::{
    LAUNCHER_COMPONENT, LLVM_HELPER, LLVM_HELPER_FEATURE, RUNTIME_FEATURES, SECOND_RUN_COMPONENT, SECOND_RUN_FEATURE,
};

/// The component of a launcher that a test package has in the place of the
/// provider launcher too. Tests of tasks, clocks, files and stdio then run on it,
/// although their programs do not select it.
#[allow(dead_code)]
pub(crate) const TEST_LAUNCHER: &str = "TESSERA_TEST_LAUNCHER";

/// If this is set, the launchers of a test package are compiled with
/// [`launcher_build::INLINED`]. See `tests/native_recompiled.py`.
#[allow(dead_code)]
pub(crate) const TEST_INLINED: &str = "TESSERA_TEST_INLINED_LAUNCHERS";

/// If this is set, programs of the builtin linker from a test package keep what
/// they do not need, filled with a pattern: a use of it shows, where zeros could
/// pass for an empty text. See `tests/native_recompiled.py`.
#[allow(dead_code)]
pub(crate) const TEST_FILLED: &str = "TESSERA_TEST_FILLED_PIECES";

/// Licenses of the code inside the launchers, and so inside programs.
const NOTICES_FILE: &str = "tessera-native-NOTICES.txt";
/// Licenses of the code inside the helper.
const LLVM_NOTICES_FILE: &str = "tessera-llvm-NOTICES.txt";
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
    let quick = shared.is_some();
    let target = env!("TESSERA_REPLAY_TARGET");
    if target != "x86_64-unknown-linux-gnu" {
        return Err(format!("unsupported distribution target {target}"));
    }
    let (cc, triple) = build_package::compiler(compiler)?;
    let helper = match llvm_helper::find(&source.with_file_name("../..")) {
        Ok(path) => Some(path),
        Err(error) if llvm_helper::required() => return Err(error),
        Err(error) => {
            eprintln!("this package cannot build with --backend llvm: {error}");
            None
        }
    };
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
        source.with_file_name("build_package.rs"),
        source.with_file_name("build_launcher.rs"),
        source.with_file_name("build_images.rs"),
        source.with_file_name("build_pieces.rs"),
        source.with_file_name("build_constants.rs"),
        source.with_file_name("typical_programs.txt"),
        source.with_file_name("build_backtraces.rs"),
        source.with_file_name("Cargo.toml"),
        source.with_file_name("Cargo.lock"),
        source.with_file_name("utf8_v1.rs"),
        source.with_file_name("warnings_v1.rs"),
        source.with_file_name("unicode_v1.rs"),
        source.with_file_name("launcher_wire.rs"),
        source.with_file_name("launcher_second_run.rs"),
        runtime_dir.join("../evaluator/Cargo.toml"),
        runtime_dir.join("../evaluator/Cargo.lock"),
        source.with_file_name("launcher_flat_wire.rs"),
        source.with_file_name("launcher_flat.rs"),
        source.with_file_name("task_stacks_v1.rs"),
        runtime_dir.join("../../src/task/path.rs"),
        runtime_dir.join("../../src/task/scope.rs"),
        runtime_dir.join("../../src/task/fifo.rs"),
        source.with_file_name("sequence_i64_v1.rs"),
        source.with_file_name("rows_v1.rs"),
        source.with_file_name("schema_v1.rs"),
        source.with_file_name("sorted_v1.rs"),
        runtime_dir.join("../../src/composite/scalars/schema/codec.rs"),
        runtime_dir.join("../../src/composite/scalars/json/native_input.rs"),
        source.with_file_name("launcher_snapshot.rs"),
        source.with_file_name("launcher_array_wire.rs"),
        source.with_file_name("launcher_arrays.rs"),
        source.with_file_name("launcher_views.rs"),
        source.with_file_name("launcher_lifetimes.rs"),
        source.with_file_name("launcher_network.rs"),
        source.with_file_name("launcher_no_network.rs"),
        runtime_dir.join("../../src/modules/network.rs"),
        runtime_dir.join("../../src/modules/network_state.rs"),
        runtime_dir.join("../../src/modules/network_client.rs"),
        runtime_dir.join("../../src/modules/network_grants.rs"),
        runtime_dir.join("../../src/modules/http.rs"),
        runtime_dir.join("../../src/modules/poll.rs"),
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
        source.with_file_name("f64_math_v1.rs"),
        source.with_file_name("graphemes_v1.rs"),
        runtime_dir.join("../../src/composite/scalars/f64_math.rs"),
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
    for flag in CORE_FLAGS
        .iter()
        .chain(launcher_build::CARGO_ARGS)
        .chain(launcher_build::FLAGS)
        .chain(launcher_build::ROOTS)
        .chain(
            launchers(quick)
                .flat_map(|it| it.roots.iter().copied().flatten()),
        )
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
    let evaluator = launchers(quick).any(|it| it.component == SECOND_RUN_COMPONENT);
    let mut identity = Identity {
        target: target.into(),
        features: (RUNTIME_FEATURES.iter())
            .chain(evaluator.then_some(&SECOND_RUN_FEATURE))
            .map(|&name| name.into())
            .collect(),
        abi: tessera::native_build::ABI.into(),
        toolchain: format!(
            "tessera-build:{};runtime-sha256:{:x}",
            env!("TESSERA_BUILD_ID"),
            digest.finalize()
        ),
    };
    let mut files = vec![CORE_FILE, "runtime-manifest.json", NOTICES_FILE];
    files.extend(launchers(quick).flat_map(|it| [it.object, it.image]));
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
    let mut launcher_target =
        shared.map_or_else(|| stage.join("launcher-target"), Path::to_path_buf);
    let mut tested = build_package::Tested {
        quick,
        swapped: shared.and_then(|_| env::var(TEST_LAUNCHER).ok()),
        filled: shared.is_some() && env::var_os(TEST_FILLED).is_some(),
        ..Default::default()
    };
    if shared.is_some() && env::var_os(TEST_INLINED).is_some() {
        launcher_target.push("inlined");
        tested.flags = launcher_build::INLINED;
    }
    build_package::build(
        runtime_dir,
        source,
        &cc,
        &launcher_target,
        stage,
        &tested,
        &|why| Err(format!("cannot leave out backtraces: {why}")),
    )?;
    let notices = runtime_dir.join("NOTICES.txt");
    fs::copy(&notices, stage.join(NOTICES_FILE))
        .map_err(|e| format!("stage {}: {e}", notices.display()))?;
    let mut tools = BTreeMap::new();
    for launcher in launchers(quick) {
        let file = launcher.image;
        let data = fs::read(stage.join(file)).map_err(|e| format!("read {file}: {e}"))?;
        tessera::native_link::check_image(&data).map_err(|e| format!("{file}: {e}"))?;
        tools.insert(
            tessera::native_build::launcher_image(launcher.component),
            file.into(),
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
    let objects = launchers(quick).map(|it| (it.component, it.object));
    let components: Vec<_> = objects.chain([("cpu-core-v1", CORE_FILE)]).collect();
    package::create(
        stage,
        Spec {
            identity,
            components: components
                .iter()
                .map(|&(name, file)| (name.into(), file.into()))
                .collect(),
            component_requirements: components
                .iter()
                .map(|&(name, _)| (name.into(), system.clone()))
                .collect(),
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
        components: BTreeSet::from(["cpu-core-v1".into(), LAUNCHER_COMPONENT.into()]),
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
