//! Native builds that name no runtime package use the launchers inside the
//! `tessera` binary. They need no tools, and give what a package would give.
#![cfg(all(
    feature = "native-cranelift",
    target_os = "linux",
    target_env = "gnu",
    target_arch = "x86_64"
))]

#[cfg(feature = "native-images")]
#[path = "support/packaged.rs"]
mod packaged;

use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

const TESSERA: &str = env!("CARGO_BIN_EXE_tessera");
#[cfg(feature = "native-images")]
const SOCKETS: &str = "use std.net (listen)\nmain(at) : String → Bool ←\n  match listen(at)\n    Ok(_) → true\n    Err(_) → false\n";

/// Build without any variable, so without tools on a path, a home or a cache.
fn build(tessera: &Path, folder: &Path, source: &Path, flags: &[&str]) -> Output {
    Command::new(tessera)
        .current_dir(folder)
        .env_clear()
        .arg("build")
        .arg(source)
        .args(["--backend", "cranelift", "-o", "app"])
        .args(flags)
        .output()
        .unwrap()
}

fn refused(tessera: &Path, folder: &Path, flags: &[&str]) -> String {
    let output = build(tessera, folder, Path::new("main.tes"), flags);
    assert_eq!(output.status.code(), Some(1), "{flags:?}: {output:?}");
    assert!(output.stdout.is_empty(), "{flags:?}: {output:?}");
    assert!(!folder.join("app").exists(), "{flags:?}");
    String::from_utf8(output.stderr).unwrap().trim().to_owned()
}

fn folder() -> tempfile::TempDir {
    let folder = tempfile::tempdir().unwrap();
    fs::write(
        folder.path().join("main.tes"),
        "main(n) : Int → Int ← n + 1\n",
    )
    .unwrap();
    folder
}

#[cfg(not(feature = "native-images"))]
#[test]
fn a_compiler_without_images_asks_for_a_package() {
    let folder = folder();
    assert_eq!(
        refused(Path::new(TESSERA), folder.path(), &[]),
        "cranelift backend unavailable: this tessera was compiled without the native-images feature, so it contains no runtime; name a package with --runtime-dir DIR and --runtime-requirement FILE, or compile tessera with its default features"
    );
}

#[cfg(feature = "native-images")]
#[test]
fn contained_launchers_build_what_a_package_builds() {
    let packaged = packaged::Packaged::new();
    let root = packaged.dir.path();
    let repository = Path::new(env!("CARGO_MANIFEST_DIR"));
    fs::write(
        root.join("effects.tes"),
        "use std.io (print)\nmain(n) : Int → Result Int IOError ←\n  _ ← print(f\"got {n}\\n\")?\n  Ok(n + 1)\n",
    )
    .unwrap();
    fs::write(root.join("main.tes"), "main(n) : Int → Int ← n + 1\n").unwrap();
    fs::write(root.join("sockets.tes"), SOCKETS).unwrap();
    for source in [
        root.join("main.tes"),
        root.join("effects.tes"),
        root.join("sockets.tes"),
        repository.join("examples/packages/tstat/src/main.tes"),
    ] {
        let contained = build(
            Path::new(TESSERA),
            root,
            &source,
            &["--dependency-inventory"],
        );
        assert!(contained.status.success(), "{source:?}: {contained:?}");
        let app = fs::read(root.join("app")).unwrap();
        fs::remove_file(root.join("app")).unwrap();
        let from_package = Command::new(TESSERA)
            .current_dir(root)
            .arg("build")
            .arg(&source)
            .args(["--backend", "cranelift", "-o", "app"])
            .args(["--dependency-inventory", "--linker", "builtin"])
            .args(["--runtime-dir", "runtime"])
            .args(["--runtime-requirement", "requirement.json"])
            .output()
            .unwrap();
        assert!(from_package.status.success(), "{from_package:?}");
        assert!(
            app == fs::read(root.join("app")).unwrap(),
            "{source:?}: the programs differ"
        );
        assert_eq!(
            String::from_utf8(contained.stdout).unwrap(),
            String::from_utf8(from_package.stdout).unwrap()
        );
        fs::remove_file(root.join("app")).unwrap();
    }
}

#[cfg(feature = "native-images")]
#[test]
fn a_contained_runtime_refuses_what_it_does_not_have() {
    const PACKAGE: &str = "--runtime-dir DIR and --runtime-requirement FILE";
    let folder = folder();
    let refused = |flags: &[&str]| refused(Path::new(TESSERA), folder.path(), flags);
    for linker in ["mold", "system"] {
        assert_eq!(
            refused(&["--linker", linker]),
            format!(
                "cranelift backend unavailable: --linker {linker} needs the objects of a package, which this tessera does not contain; leave --linker out, or name a package with {PACKAGE}"
            )
        );
    }
    assert_eq!(
        refused(&["--runtime-dir", "runtime"]),
        "--runtime-dir needs --runtime-requirement FILE from the trusted distribution"
    );
    assert_eq!(
        refused(&["--runtime-requirement", "requirement.json"]),
        "--runtime-requirement needs --runtime-dir DIR"
    );
    let output = Command::new(TESSERA)
        .current_dir(folder.path())
        .args(["build", "main.tes", "-o", "app", "--backend", "llvm"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert_eq!(
        String::from_utf8(output.stderr).unwrap().trim(),
        format!(
            "llvm backend unavailable: this tessera does not contain tessera-llvm; name a package that has it with {PACKAGE}, or use --backend cranelift"
        )
    );
}

/// Change one byte of each image inside a copy of the compiler.
#[cfg(feature = "native-images")]
#[test]
fn a_damaged_image_is_refused_and_the_others_work() {
    let folder = folder();
    let effects = "use std.io (print)\nmain() : () → Result Unit IOError ← print(\"x\\n\")\n";
    fs::write(folder.path().join("effects.tes"), effects).unwrap();
    fs::write(folder.path().join("sockets.tes"), SOCKETS).unwrap();
    let whole = fs::read(TESSERA).unwrap();
    let copy = folder.path().join("tessera");
    let sources = ["main.tes", "effects.tes", "sockets.tes"];
    let mut refusals = Vec::new();
    // The images are complete executables, so each starts with this header.
    // The compiler's own is at 0.
    let header = [&b"\x7fELF\x02\x01\x01"[..], &[0; 9], &[3, 0, 62, 0]].concat();
    let starts = (1..whole.len() - header.len()).filter(|&at| whole[at..].starts_with(&header));
    for start in starts {
        let mut bytes = whole.clone();
        bytes[start + 5000] ^= 1;
        fs::write(&copy, bytes).unwrap();
        fs::set_permissions(&copy, fs::metadata(TESSERA).unwrap().permissions()).unwrap();
        for source in sources {
            let output = build(&copy, folder.path(), Path::new(source), &[]);
            if output.status.success() {
                fs::remove_file(folder.path().join("app")).unwrap();
                continue;
            }
            assert!(!folder.path().join("app").exists());
            refusals.push((source, String::from_utf8(output.stderr).unwrap()));
        }
    }
    refusals.sort();
    let message = |component: &str| {
        format!(
            "cranelift backend runtime: {component} in this tessera is damaged: its SHA-256 differs from the one compiled in; install tessera again\n"
        )
    };
    assert_eq!(
        refusals,
        [
            ("effects.tes", message("native-provider-v1")),
            ("main.tes", message("native-launcher-v1")),
            ("sockets.tes", message("native-network-v1")),
        ]
    );
}
