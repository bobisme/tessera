//! Compile both implementations in a single optimized binary.
use std::{fs, process::Command};
use tessera::composite::{NativePlan, Program};

fn main() {
    let dir = tempfile::tempdir().unwrap();
    let p = Program::parse(
        "checksum : Matrix Int m k × Matrix Int k n → Int\nchecksum(a,b) ← sum (a @ b)",
    )
    .unwrap();
    for (file, plan) in [
        ("direct.rs", NativePlan::Materialized),
        ("native.rs", NativePlan::Auto),
    ] {
        fs::write(dir.path().join(file), p.rust_for(plan).unwrap()).unwrap();
    }
    fs::write(
        dir.path().join("bench.rs"),
        include_str!("../performance/arrays/bench.rs"),
    )
    .unwrap();
    assert!(
        Command::new("rustc")
            .current_dir(dir.path())
            .args(["--edition=2024", "-O", "-Ctarget-cpu=native", "bench.rs"])
            .status()
            .unwrap()
            .success()
    );
    assert!(
        Command::new(dir.path().join("bench"))
            .status()
            .unwrap()
            .success()
    );
}
