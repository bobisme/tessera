//! Compile both implementations in a single optimized binary.
use std::{fs, process::Command};
use tessera::composite::{NativePlan, Program};

fn main() {
    let dir = tempfile::tempdir().unwrap();
    let mode = std::env::args().nth(1);
    let real = mode.as_deref() == Some("--real");
    let attention = mode.as_deref() == Some("--attention");
    let p = Program::parse(if attention{
        "checksum : Matrix F64 t d × Matrix F64 t d × Matrix F64 t d → F64\nchecksum(q,k,v) ← sum (attention(q,k,v))"
    }else if real{
        "checksum : Matrix F64 m k × Matrix F64 k n → F64\nchecksum(a,b) ← sum (einsum[ik,kj→ij](a,b))"
    }else{
        "checksum : Matrix Int m k × Matrix Int k n → Int\nchecksum(a,b) ← sum (a @ b)"
    })
    .unwrap();
    for (file, plan) in [
        ("direct.rs", NativePlan::Materialized),
        ("native.rs", NativePlan::Auto),
    ] {
        fs::write(dir.path().join(file), p.rust_for(plan).unwrap()).unwrap();
    }
    fs::write(
        dir.path().join("bench.rs"),
        if attention {
            include_str!("../performance/arrays/attention.rs")
        } else {
            include_str!("../performance/arrays/bench.rs")
        },
    )
    .unwrap();
    let mut rustc = Command::new("rustc");
    if real {
        rustc.args(["--cfg", "real"]);
    }
    assert!(
        rustc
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
