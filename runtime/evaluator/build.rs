include!("../../build_digest.rs");

/// The digest of the source, and names that the main package takes from its build.
/// Nothing in the evaluator reads those: they are part of the front end and of the
/// replay of tests.
fn main() {
    // As the main package sees the source.
    std::env::set_current_dir("../..").unwrap();
    let root = std::env::current_dir().unwrap();
    for path in ["src", "build_digest.rs", "runtime/evaluator/build.rs"] {
        println!("cargo:rerun-if-changed={}", root.join(path).display());
    }
    state_source();
    for name in ["BUILD_ID", "REPLAY_TARGET", "REPLAY_DEPS"] {
        println!("cargo:rustc-env=TESSERA_{name}=evaluator");
    }
}
