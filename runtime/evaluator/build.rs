//! Names that the main package takes from its build. Nothing in the evaluator reads
//! them: they are part of the front end and of the replay of tests.
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    for name in ["BUILD_ID", "REPLAY_TARGET", "REPLAY_DEPS"] {
        println!("cargo:rustc-env=TESSERA_{name}=evaluator");
    }
}
