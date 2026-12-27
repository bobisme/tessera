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
    let source = "use std.array (sum as totalÉ)\n\nmain(τιμές) ← totalÉ(τιμές)\n";
    let main = package.join("src/main.tes");
    fs::write(&main, source).unwrap();
    fs::write(root.join("values"), "5 2 2").unwrap();
    cli(root, &["fmt", "--check", "sample/src/main.tes"]);
    let interpreted = cli(root, &["run", "sample", "values", "--offline", "--locked"]);
    assert_eq!(interpreted.trim(), "⟨result: 9⟩");
    cli(
        root,
        &[
            "build",
            "--backend",
            "rust",
            "sample",
            "--target",
            "cpu",
            "-o",
            "sample-cpu",
        ],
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
    assert_eq!(report["edition"], "1");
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

fn rejects(root: &Path, args: &[&str], expected: &str) {
    let out = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .current_dir(root)
        .args(args)
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        !out.status.success() && err.contains(expected),
        "{args:?}: {err}"
    );
}

#[test]
fn standalone_override_is_explicit_and_checked_before_lowering() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::write(root.join("main.tes"), "main(xs) ← sum(xs)\n").unwrap();
    fs::write(root.join("values"), "2 3").unwrap();
    let default = cli(root, &["run", "main.tes", "values"]);
    assert_eq!(
        default,
        cli(root, &["run", "--edition", "1", "main.tes", "values"])
    );
    let report = cli(root, &["modules", "main.tes", "--edition", "1", "--json"]);
    let json: serde_json::Value = serde_json::from_str(&report).unwrap();
    assert_eq!(
        json["files"].as_object().unwrap().values().next().unwrap()["module"]["edition"],
        "1"
    );
    rejects(
        root,
        &["plan", "main.tes", "--edition", "1", "--edition", "1"],
        "expected one",
    );
    fs::write(root.join("main.tes"), "bad ← (").unwrap();
    for command in [
        "run", "check", "plan", "modules", "spec", "synth", "fmt", "type",
    ] {
        rejects(
            root,
            &[command, "main.tes", "--edition", "future"],
            "unsupported edition 'future'",
        );
    }
}

#[test]
fn dependencies_keep_their_own_editions() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    for name in ["app", "dep"] {
        fs::create_dir_all(root.join(name).join("src")).unwrap();
    }
    fs::write(
        root.join("app/tessera.toml"),
        "[package]\nname='app'\nversion='2.0.0'\n[dependencies]\ndep={path='../dep'}\n",
    )
    .unwrap();
    let manifest = root.join("dep/tessera.toml");
    let dependency = "[package]\nname='dep'\nversion='9.0.0'\nedition='1'\n";
    fs::write(&manifest, dependency).unwrap();
    fs::write(
        root.join("app/src/main.tes"),
        "pub use dep (reduce)\nmain(xs) ← reduce(xs)",
    )
    .unwrap();
    fs::write(root.join("dep/src/lib.tes"), "pub reduce(xs) ← sum(xs)").unwrap();
    let exports = cli(root, &["exports", "app/src/main.tes", "--json"]);
    let json: serde_json::Value = serde_json::from_str(&exports).unwrap();
    assert_eq!(json[0]["edition"], "1");
    rejects(
        root,
        &["plan", "app/src/main.tes", "--edition", "1"],
        "standalone",
    );
    fs::write(&manifest, dependency.replace("edition='1'", "edition='2'")).unwrap();
    fs::write(root.join("dep/src/lib.tes"), "bad ← (").unwrap();
    for args in [
        &["plan", "app"][..],
        &["check", "app", "--no-lean"],
        &["spec", "dep/src/lib.tes", "--json"],
        &["fmt", "dep/src/lib.tes"],
    ] {
        rejects(root, args, "unsupported edition '2'");
    }
    assert!(!root.join("app/tessera.lock").exists());
}
