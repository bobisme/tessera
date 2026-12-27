//! The Rust backend as another opinion beside `tessera run` and native builds.

/// `rust` if `TESSERA_TEST_RUST` is set, for example to 1. A program takes
/// seconds to compile with it, so the suite leaves it out (bn-2xlfl). Tests of
/// the Rust backend itself always build with it.
pub fn asked() -> Option<&'static str> {
    std::env::var_os("TESSERA_TEST_RUST").map(|_| "rust")
}
