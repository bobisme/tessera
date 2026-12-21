//! Build the v1 core object once when assembling a compiler distribution.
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
    let result = Command::new(program)
        .args(args)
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

pub(crate) fn build(root: &Path, source: &Path, compiler: &str) -> Result<String, String> {
    let target = env!("TESSERA_REPLAY_TARGET");
    if target != "x86_64-unknown-linux-gnu" {
        return Err(format!("unsupported distribution target {target}"));
    }
    let cc = executable(compiler)?;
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
        "-fPIC",
        "-ffreestanding",
        "-fno-stack-protector",
        "-Wall",
        "-Wextra",
        "-Werror",
    ];
    let mut digest = Sha256::new();
    digest.update(env!("TESSERA_BUILD_ID").as_bytes());
    digest.update(fs::read(&cc).map_err(|e| format!("read C compiler {}: {e}", cc.display()))?);
    digest.update(output(&cc, &["--version"])?);
    digest.update(triple.as_bytes());
    digest.update(
        fs::read(source).map_err(|e| format!("read runtime source {}: {e}", source.display()))?,
    );
    let assembler = output(&cc, &["-print-prog-name=as"])?;
    let assembler = String::from_utf8(assembler).map_err(|e| e.to_string())?;
    let assembler = executable(assembler.trim())?;
    digest.update(
        fs::read(&assembler).map_err(|e| format!("read assembler {}: {e}", assembler.display()))?,
    );
    digest.update(output(&assembler, &["--version"])?);
    for flag in flags {
        digest.update(flag.as_bytes());
        digest.update([0]);
    }
    let identity = Identity {
        target: target.into(),
        features: BTreeSet::from(["base".into(), "array".into()]),
        abi: "tessera-native-cpu-v1.0".into(),
        toolchain: format!(
            "tessera-build:{};cc-sha256:{:x}",
            env!("TESSERA_BUILD_ID"),
            digest.finalize()
        ),
    };
    let object = root.join("cpu-core-v1.o");
    if object.exists() || root.join("runtime-manifest.json").exists() {
        return Err(
            "runtime object or manifest already exists; use a fresh staging directory".into(),
        );
    }
    let result = Command::new(&cc)
        .args(flags)
        .arg("-c")
        .arg(source)
        .arg("-o")
        .arg(&object)
        .output()
        .map_err(|e| format!("compile runtime: {e}"))?;
    if !result.status.success() {
        return Err(format!(
            "compile runtime failed: {}",
            String::from_utf8_lossy(&result.stderr)
        ));
    }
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
    let system = BTreeSet::from(["x86_64-linux-gnu-sysv".to_string()]);
    package::create(
        root,
        Spec {
            identity,
            components: BTreeMap::from([("cpu-core-v1".into(), "cpu-core-v1.o".into())]),
            component_requirements: BTreeMap::from([("cpu-core-v1".into(), system.clone())]),
            component_dependencies: BTreeMap::from([("cpu-core-v1".into(), BTreeSet::new())]),
        },
    )?;
    let manifest = fs::read(root.join("runtime-manifest.json")).map_err(|e| e.to_string())?;
    let value: serde_json::Value = serde_json::from_slice(&manifest).map_err(|e| e.to_string())?;
    let requirement = Requirement {
        identity: serde_json::from_value(value["identity"].clone()).map_err(|e| e.to_string())?,
        components: BTreeSet::from(["cpu-core-v1".into()]),
        available_system_requirements: system,
    };
    package::verify(root, &requirement)?;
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
