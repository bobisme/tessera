//! The builds that a test compares with `tessera run`.
#![allow(dead_code)] // Each test file uses a part of this.

#[path = "../../runtime/native_llvm/locate.rs"]
mod llvm_helper;
#[path = "rust_backend.rs"]
mod rust_backend;

/// Cranelift, LLVM when its helper is there, and Rust if `TESSERA_TEST_RUST` is
/// set. A `tessera` that has no launchers builds with Rust alone.
pub fn backends() -> Vec<&'static str> {
    if cfg!(all(
        feature = "native-images",
        target_os = "linux",
        target_env = "gnu",
        target_arch = "x86_64"
    )) {
        let native = llvm_helper::backends().into_iter();
        native.chain(rust_backend::asked()).collect()
    } else {
        vec!["rust"]
    }
}
