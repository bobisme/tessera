//! Find a built `tessera-llvm`. Only package writers and tests use this. A build
//! runs the helper of its runtime package, or one with the digest that is
//! compiled in (`helper.sha256`, `src/native_build/contained.rs`).
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    path::{Path, PathBuf},
};

/// The first words of `tessera-llvm --version`: the command-line protocol and
/// the LLVM release.
#[allow(dead_code)]
pub const VERSION: &str = "tessera-llvm 1 (LLVM 23.1.8,";

/// What the helper is made from. `build.py` computes the same key.
const SOURCES: [&str; 3] = ["build.py", "tessera_llvm.cpp", "no_compression.c"];

/// Whether a missing helper is an error. CI sets `CI`; set
/// `TESSERA_REQUIRE_LLVM=1` for the same rule elsewhere.
pub fn required() -> bool {
    ["TESSERA_REQUIRE_LLVM", "CI"]
        .iter()
        .any(|name| env::var_os(name).is_some_and(|v| !v.is_empty() && v != "0" && v != "false"))
}

/// The directory of the helper for the sources in `repository`, a digest of
/// what it is made from.
pub fn key(repository: &Path) -> Result<String, String> {
    let mut digest = Sha256::new();
    for name in SOURCES {
        let path = repository.join("runtime/native_llvm").join(name);
        let data = fs::read(&path).map_err(|e| format!("read {}: {e}", path.display()))?;
        digest.update((data.len() as u64).to_le_bytes());
        digest.update(data);
    }
    let mut key = format!("{:x}", digest.finalize());
    key.truncate(16);
    Ok(key)
}

/// The helper for the sources in `repository`: `TESSERA_LLVM_HELPER` if set,
/// else the one that `build.py` left in `target/` of this checkout or of one
/// that contains it, as a workspace is contained in its repository.
pub fn find(repository: &Path) -> Result<PathBuf, String> {
    if let Some(path) = env::var_os("TESSERA_LLVM_HELPER") {
        let path = PathBuf::from(path);
        return if path.is_file() {
            Ok(path)
        } else {
            Err(format!("TESSERA_LLVM_HELPER: no file {}", path.display()))
        };
    }
    // The ancestors of a relative path stop at the working directory.
    let repository =
        &fs::canonicalize(repository).map_err(|e| format!("find {}: {e}", repository.display()))?;
    let key = key(repository)?;
    let built = Path::new("target/tessera-llvm")
        .join(&key)
        .join("tessera-llvm");
    repository
        .ancestors()
        .map(|directory| directory.join(&built))
        .find(|path| path.is_file())
        .ok_or_else(|| {
            format!(
                "no LLVM helper {key}: run `python3 runtime/native_llvm/build.py` once, which downloads 1.2 GB, or set TESSERA_LLVM_HELPER"
            )
        })
}

/// [`find`], or `None` with a message when the helper is absent and optional.
///
/// # Panics
///
/// If the helper is absent and [`required`].
#[allow(dead_code)]
pub fn for_tests(repository: &Path) -> Option<PathBuf> {
    match find(repository) {
        Ok(path) => Some(path),
        Err(error) if required() => panic!("{error}"),
        Err(error) => {
            eprintln!("skipping LLVM: {error}");
            None
        }
    }
}

/// The packaged backends that a test can use: LLVM only with a helper.
///
/// # Panics
///
/// As [`for_tests`].
#[allow(dead_code)]
pub fn backends() -> Vec<&'static str> {
    let helper = for_tests(Path::new(env!("CARGO_MANIFEST_DIR")));
    let llvm = helper.is_some().then_some("llvm");
    std::iter::once("cranelift").chain(llvm).collect()
}
