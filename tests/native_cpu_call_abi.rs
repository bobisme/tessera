#![cfg(all(
    target_arch = "x86_64",
    target_os = "linux",
    target_env = "gnu",
    target_endian = "little",
    target_pointer_width = "64"
))]

use std::{
    env,
    path::Path,
    process::{Command, Output},
};
use tessera::composite::Program;

fn checked(command: &mut Command) -> Output {
    let output = command
        .output()
        .unwrap_or_else(|error| panic!("{command:?}: {error}"));
    assert!(
        output.status.success(),
        "{command:?}: {}\nstdout: {}\nstderr: {}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

#[test]
fn independently_compiled_c_consumer_and_rust_producer_agree() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/native_cpu_abi");
    let build = tempfile::tempdir().unwrap();
    let executable = build.path().join("consumer");
    checked(
        Command::new(env::var_os("RUSTC").unwrap_or_else(|| "rustc".into()))
            .current_dir(build.path())
            .args(["--crate-type=cdylib", "--edition=2024", "-Dwarnings"])
            .arg(fixtures.join("producer.rs"))
            .args(["-o", "libnative_call_fixture.so"]),
    );
    checked(
        Command::new(env::var_os("CC").unwrap_or_else(|| "cc".into()))
            .current_dir(build.path())
            .args(["-std=c11", "-Wall", "-Wextra", "-Werror", "-pedantic"])
            .arg(fixtures.join("consumer.c"))
            .args(["-L.", "-lnative_call_fixture", "-Wl,-rpath,$ORIGIN", "-o"])
            .arg(&executable),
    );
    let output = checked(&mut Command::new(executable));
    let native: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();

    let reference = Program::parse(include_str!("fixtures/native_cpu_abi/abs.tes")).unwrap();
    let input = [-1, i64::MIN, -3, 4, -5, 6];
    let failure = reference
        .run_dims_with_failure(&input, "", true)
        .unwrap_err();
    assert_eq!(native, serde_json::to_value(failure).unwrap());
    assert_eq!(
        reference
            .reference_dims(&[-1, 2, -3, 4, -5, 6], "")
            .unwrap(),
        "⟨result: [[1, 2, 3], [4, 5, 6]]⟩"
    );
}
