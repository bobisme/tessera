//! Distribution-side manifest writer and consumer-side validator.
#[path = "../src/native_runtime_package.rs"]
mod package;
use std::{env, fs, path::Path, process::ExitCode};

fn run() -> Result<(), String> {
    let args: Vec<_> = env::args_os().collect();
    if args.len() != 4 {
        return Err(
            "usage: native-runtime-package (create|verify) PACKAGE_DIR SPEC_OR_REQUIREMENT.json"
                .into(),
        );
    }
    let json = fs::read(&args[3]).map_err(|e| format!("cannot read request: {e}"))?;
    let root = Path::new(&args[2]);
    match args[1].to_str() {
        Some("create") => package::create(
            root,
            serde_json::from_slice(&json).map_err(|e| format!("invalid package spec: {e}"))?,
        ),
        Some("verify") => package::verify(
            root,
            &serde_json::from_slice(&json).map_err(|e| format!("invalid requirement: {e}"))?,
        ),
        _ => Err("expected create or verify".into()),
    }
}
fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("native-runtime-package: {error}");
            ExitCode::FAILURE
        }
    }
}
