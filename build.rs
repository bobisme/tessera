use std::{env, fs, path::Path, process::Command};

include!("build_digest.rs");

/// The launcher images share sources with this crate, such as the format of the
/// metadata. Refuse to put images into a compiler that was made from others.
fn check_images() {
    println!("cargo:rerun-if-env-changed=DEP_TESSERA_NATIVE_IMAGES_SOURCES");
    let Some(list) = env::var_os("DEP_TESSERA_NATIVE_IMAGES_SOURCES") else {
        return;
    };
    println!("cargo:rerun-if-changed={}", Path::new(&list).display());
    for line in fs::read_to_string(list).unwrap().lines() {
        let (digest, name) = line.split_once(' ').unwrap();
        let current = fs::read(name).map(|data| blake3::hash(&data).to_hex().to_string());
        assert!(
            current.is_ok_and(|current| current == digest),
            "{name} changed after the native launchers were made; build again"
        );
    }
}

/// Whether native programs of this `tessera` can start over with large Ints, for its
/// tests. `launchers` in `runtime/native_cpu/build_launcher.rs` decides in the same way.
fn second_run() {
    println!("cargo::rustc-check-cfg=cfg(tessera_second_run)");
    println!("cargo:rerun-if-env-changed=TESSERA_SECOND_RUN");
    let asked = env::var_os("TESSERA_SECOND_RUN").is_some_and(|value| value == "1");
    if asked || env::var("PROFILE").is_ok_and(|profile| profile != "debug") {
        println!("cargo:rustc-cfg=tessera_second_run");
    }
}

fn main() {
    check_images();
    second_run();
    let mut hash = blake3::Hasher::new();
    for path in [
        "build.rs",
        "build_digest.rs",
        "Cargo.toml",
        "Cargo.lock",
        "src",
        "runtime/native_cpu/launcher_wire.rs",
        "runtime/native_cpu/launcher_flat_wire.rs",
        "runtime/native_cpu/launcher_flat.rs",
        "runtime/native_cpu/sequence_i64_v1.rs",
        "runtime/native_cpu/rows_v1.rs",
        "runtime/native_cpu/launcher_array_wire.rs",
        "runtime/native_cpu/launcher_v1.rs",
        "runtime/native_cpu/launcher_snapshot.rs",
        "runtime/native_cpu/launcher_arrays.rs",
        "runtime/native_cpu/launcher_views.rs",
        "runtime/native_cpu/launcher_lifetimes.rs",
        "runtime/native_cpu/launcher_network.rs",
        "runtime/native_cpu/launcher_no_network.rs",
        "runtime/native_cpu/launcher_provider.rs",
        "runtime/native_cpu/launcher_stop.rs",
        "runtime/native_cpu/launcher_files.rs",
        "runtime/native_cpu/launcher_bench.rs",
        "runtime/native_cpu/launcher_words.rs",
        "runtime/native_cpu/provider_wire.rs",
        "runtime/native_cpu/bytes_layout.rs",
        "runtime/native_cpu/byte_search.rs",
        "runtime/native_cpu/bytes_v1.rs",
        "runtime/native_cpu/tokens_v1.rs",
        "runtime/native_cpu/effects_v1.rs",
        "runtime/native_cpu/effects_wire.rs",
        "runtime/native_cpu/io_errors.rs",
        "runtime/native_cpu/stdio_v1.rs",
        "runtime/native_cpu/utf8_v1.rs",
        "runtime/native_cpu/unicode_v1.rs",
        "runtime/native_cpu/Cargo.toml",
        "runtime/native_cpu/Cargo.lock",
        "runtime/native_cpu/build_launcher.rs",
        "runtime/native_llvm/helper.sha256",
        "stdlib",
        "verification/StableTop.lean",
        "verification/Worker.lean",
    ] {
        println!("cargo:rerun-if-changed={path}");
        include(&mut hash, Path::new(path));
    }
    let rustc = Command::new(env::var_os("RUSTC").unwrap())
        .arg("-vV")
        .output()
        .unwrap();
    assert!(rustc.status.success(), "could not identify rustc");
    hash.update(&rustc.stdout);
    for key in ["TARGET", "PROFILE", "CARGO_ENCODED_RUSTFLAGS"] {
        println!("cargo:rerun-if-env-changed={key}");
        hash.update(key.as_bytes());
        hash.update(env::var(key).unwrap_or_default().as_bytes());
    }
    println!(
        "cargo:rustc-env=TESSERA_BUILD_ID={}",
        hash.finalize().to_hex()
    );
    state_source();
    let mut dependencies = blake3::Hasher::new();
    for path in ["Cargo.lock", "stdlib"] {
        include(&mut dependencies, Path::new(path));
    }
    println!(
        "cargo:rustc-env=TESSERA_REPLAY_DEPS={}",
        dependencies.finalize().to_hex()
    );
    println!(
        "cargo:rustc-env=TESSERA_REPLAY_TARGET={}",
        env::var("TARGET").unwrap()
    );
}
