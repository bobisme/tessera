use tessera::abi::*;
use tessera::{ExecutionFailure, FailureClass, SourceSpan};

#[test]
fn checked_status_preserves_class_and_both_origins_with_bounded_utf8() {
    let mut failure = ExecutionFailure::new(
        FailureClass::Arithmetic,
        "divide",
        format!("{}💡 tail", "x".repeat(DIAGNOSTIC_BYTES - 2)),
    );
    failure.declaration = Some(Box::new(SourceSpan {
        file: Some("δ.tes".into()),
        line: 7,
        start: 4,
        end: 9,
    }));
    failure.call = Some(Box::new(SourceSpan {
        file: None,
        line: 22,
        start: 3,
        end: 11,
    }));
    let status = Status::checked_failure(&failure);
    assert_eq!(status.validate(), ABI_OK);
    assert_eq!(status.tag, STATUS_CHECKED_FAILURE);
    assert_eq!(status.code, FAILURE_ARITHMETIC);
    assert_eq!(&status.operation.bytes[..6], b"divide");
    assert_eq!(status.message.len as usize, DIAGNOSTIC_BYTES - 2);
    assert_eq!(status.message.truncated, 1);
    assert_eq!(&status.declaration.file.bytes[..6], "δ.tes".as_bytes());
    assert_eq!(
        (
            status.declaration.line,
            status.declaration.start,
            status.declaration.end
        ),
        (7, 4, 9)
    );
    assert_eq!(
        (status.call.line, status.call.start, status.call.end),
        (22, 3, 11)
    );

    let language = Status::language_err(FAILURE_ARITHMETIC, "divide");
    assert_eq!(language.validate(), ABI_OK);
    assert_eq!(language.code, status.code);
    assert_eq!(language.tag, STATUS_ERR);
}

#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_env = "gnu",
    target_endian = "little",
    target_pointer_width = "64"
))]
#[test]
fn compiled_c_consumer_agrees_with_rust_library() {
    use std::path::Path;
    use std::process::{Command, Output};

    fn run(command: &mut Command) -> Output {
        let output = command
            .output()
            .unwrap_or_else(|e| panic!("{command:?}: {e}"));
        assert!(
            output.status.success(),
            "{command:?}: {}\nstdout: {}\nstderr: {}",
            output.status,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        output
    }

    let dir = tempfile::tempdir().unwrap();
    let cli = env!("CARGO_BIN_EXE_tessera");
    let header = run(Command::new(cli).args(["abi", "header"]));
    std::fs::write(dir.path().join("tessera_abi.h"), header.stdout).unwrap();

    // Cargo test compiles the cdylib as an internal artifact. Obtain its
    // actual path from Cargo instead of assuming a build directory layout.
    let artifacts = run(Command::new(env!("CARGO"))
        .args(["build", "--offline", "--lib", "--message-format=json"])
        .current_dir(env!("CARGO_MANIFEST_DIR")));
    let shared_library = std::str::from_utf8(&artifacts.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .filter(|value| {
            value["reason"] == "compiler-artifact" && value["target"]["name"] == "tessera"
        })
        .filter_map(|value| value["filenames"].as_array().cloned())
        .flatten()
        .find_map(|filename| {
            let filename = filename.as_str()?;
            (Path::new(filename).file_name()?.to_str()? == "libtessera.so")
                .then(|| Path::new(filename).to_owned())
        })
        .expect("Cargo did not report libtessera.so");
    let library_dir = shared_library.parent().unwrap();
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/abi/consumer.c");
    let consumer = dir.path().join("abi-consumer");
    run(
        Command::new(std::env::var_os("CC").unwrap_or_else(|| "cc".into()))
            .args(["-std=c11", "-Wall", "-Wextra", "-Werror", "-pedantic", "-I"])
            .arg(dir.path())
            .arg(fixture)
            .arg(&shared_library)
            .arg("-Xlinker")
            .arg("-rpath")
            .arg("-Xlinker")
            .arg(library_dir)
            .arg("-o")
            .arg(&consumer),
    );
    run(&mut Command::new(consumer));
}
