//! Test one program across the edition frontend, resolver and CPU backend.
use std::{fs, path::Path, process::Command};

fn cli(dir: &Path, args: &[&str]) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .current_dir(dir)
        .env("TESSERA_CACHE", dir.join("unused-cache"))
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn edition_program_from_an_unrelated_directory() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let package = root.join("sample");
    fs::create_dir_all(package.join("src")).unwrap();
    fs::write(
        package.join("tessera.toml"),
        "[package]\nname='sample'\nversion='1.0.0'\nedition='1'\n",
    )
    .unwrap();
    let source = "use std.array (sum as totalÉ)\n\nmain(τιμές) ← totalÉ τιμές\n";
    let main = package.join("src/main.tes");
    fs::write(&main, source).unwrap();
    fs::write(root.join("values"), "5 2 2").unwrap();
    cli(root, &["fmt", "--check", "sample/src/main.tes"]);
    let interpreted = cli(root, &["run", "sample", "values", "--offline", "--locked"]);
    assert_eq!(interpreted.trim(), "⟨result: 9⟩");
    cli(
        root,
        &["build", "sample", "--target", "cpu", "-o", "sample-cpu"],
    );
    let compiled = Command::new(root.join("sample-cpu"))
        .current_dir(root)
        .stdin(fs::File::open(root.join("values")).unwrap())
        .output()
        .unwrap();
    assert!(compiled.status.success());
    assert_eq!(compiled.stdout, interpreted.as_bytes());
    assert!(!root.join("unused-cache").exists());
    assert!(!package.join("tessera.lock").exists());

    let contract = "use std.array (sum as totalÉ)\n\npub trié(τιμές)\n  spec\n    ensures permutationOf(result, τιμές)\n    ensures nondecreasing result\n  ← ?\n";
    fs::write(package.join("src/selection.tes"), contract).unwrap();
    let json = cli(
        root,
        &[
            "spec",
            "sample/src/selection.tes",
            "--only",
            "trié",
            "--json",
        ],
    );
    let report: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(report["domain"]["status"], "witnessed", "{report}");
    for claim in ["existence", "determination"] {
        assert_eq!(report[claim]["status"], "proved", "{report}");
        assert_eq!(report[claim]["scope"], "admitted_domain");
    }
    assert_eq!(
        report["implementation"]["successful_returns"]["status"],
        "missing"
    );

    fs::write(&main, source.replace('É', "E\u{301}")).unwrap();
    let invalid = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .current_dir(root)
        .args(["plan", "sample", "--offline"])
        .output()
        .unwrap();
    assert!(!invalid.status.success());
    let message = String::from_utf8(invalid.stderr).unwrap();
    assert!(
        message.contains("NFC") && message.contains("totalÉ"),
        "{message}"
    );
}
