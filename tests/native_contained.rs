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
const SOCKETS: &str = "use std.net (listen)\nmain(at: String) → Bool ←\n  match listen(at)\n    Ok(_) → true\n    Err(_) → false\n";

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
        "main(n: Int) → Int ← n + 1\n",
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

/// In a release build with a compiler cache in Cargo's configuration, this can fail
/// without a fault: then only the launchers inside `tessera` are made without the
/// cache, which can write other paths into the code (bn-wof8u).
#[cfg(feature = "native-images")]
#[test]
fn contained_launchers_build_what_a_package_builds() {
    let packaged = packaged::Packaged::new();
    let root = packaged.dir.path();
    let repository = Path::new(env!("CARGO_MANIFEST_DIR"));
    fs::write(
        root.join("effects.tes"),
        "use std.io (print)\nmain(n: Int) → Result Int IOError ←\n  _ ← print(f\"got {n}\\n\")?\n  Ok(n + 1)\n",
    )
    .unwrap();
    fs::write(root.join("main.tes"), "main(n: Int) → Int ← n + 1\n").unwrap();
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

/// Panics name source files. With the folders of the machine in them, everybody who
/// gets a program sees who built `tessera`, and where (bn-16bf3).
#[cfg(feature = "native-images")]
#[test]
fn launchers_have_no_folder_of_the_machine_that_built_them() {
    let packaged = packaged::Packaged::new();
    let home = std::env::var("HOME").unwrap();
    let cargo = std::env::var("CARGO_HOME").unwrap_or_else(|_| format!("{home}/.cargo"));
    let has = |data: &[u8], text: &str| data.windows(text.len()).any(|at| at == text.as_bytes());
    let mut images = 0;
    for file in fs::read_dir(packaged.dir.path().join("runtime")).unwrap() {
        let path = file.unwrap().path();
        let name = path.file_name().unwrap().to_str().unwrap();
        if !name.contains("launcher-v1") {
            continue;
        }
        images += 1;
        let data = fs::read(&path).unwrap();
        for folder in [&*home, &*cargo, env!("CARGO_MANIFEST_DIR"), "/.rustup/"] {
            assert!(!has(&data, folder), "{name} has {folder}");
        }
        // It still says which file of which crate it was. A compiler cache alone
        // writes `/kache/.cargo/registry/src/...`, so this needs our flags.
        assert!(has(&data, "/cargo/registry/src/"), "{name}");
        assert!(!has(&data, "/.cargo/"), "{name}");
        assert!(has(&data, "/src/de.rs"), "{name}");
        assert!(has(&data, "/library/core/src/"), "{name}");
    }
    assert_eq!(images, 8, "an object and an image of each launcher");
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
}

/// Change one byte of each image inside a copy of the compiler.
#[cfg(feature = "native-images")]
#[test]
fn a_damaged_image_is_refused_and_the_others_work() {
    let folder = folder();
    let effects = "use std.io (print)\nmain() → Result Unit IOError ← print(\"x\\n\")\n";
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

#[cfg(feature = "native-images")]
fn release(tessera: &Path, folder: &Path, flags: &[&str]) -> Output {
    Command::new(tessera)
        .current_dir(folder)
        .env_clear()
        // It must not look there.
        .env("PATH", folder)
        .args(["build", "main.tes", "-o", "app"])
        .args(flags)
        .output()
        .unwrap()
}

/// `--release` is LLVM, with the helper of this `tessera` and nothing else.
#[cfg(feature = "native-images")]
#[test]
fn a_release_build_finds_the_helper_that_belongs_to_tessera() {
    use packaged::distribution::llvm_helper;
    use sha2::{Digest, Sha256};
    let repository = Path::new(env!("CARGO_MANIFEST_DIR"));
    let pinned = fs::read_to_string(repository.join("runtime/native_llvm/helper.sha256")).unwrap();
    let (sha256, place) = pinned.trim_end().split_once("  ").unwrap();
    assert_eq!(
        place,
        format!("{}/tessera-llvm", llvm_helper::key(repository).unwrap()),
        "runtime/native_llvm changed: build the helper and write its new digest into helper.sha256"
    );

    // Outside every checkout, whose helper this `tessera` would find.
    let installed = tempfile::tempdir_in("/tmp").unwrap();
    let root = fs::canonicalize(installed.path()).unwrap();
    let (bin, folder) = (root.join("bin"), root.join("work"));
    let lib = root.join("lib/tessera").join(place);
    for path in [&bin, &folder, lib.parent().unwrap()] {
        fs::create_dir_all(path).unwrap();
    }
    fs::write(folder.join("main.tes"), "main(n: Int) → Int ← n + 1\n").unwrap();
    let tessera = bin.join("tessera");
    fs::copy(TESSERA, &tessera).unwrap();
    // A name that another program could have on PATH or beside the source.
    fs::write(folder.join("tessera-llvm"), "#!/bin/sh\ntouch started\n").unwrap();
    let refused = |flags: &[&str], why: &str| {
        let output = release(&tessera, &folder, flags);
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert_eq!(
            String::from_utf8(output.stderr).unwrap().trim(),
            format!(
                "llvm backend unavailable: {why}. To get it, run `python3 runtime/native_llvm/build.py` in a checkout of the same version, which downloads 1.2 GB, and copy the file that it names to {}. Or build with --backend cranelift, which does not need it",
                bin.display()
            )
        );
        assert!(!folder.join("app").exists() && !folder.join("started").exists());
    };
    let missing =
        "this tessera has no tessera-llvm, the program that --release and --backend llvm need";
    refused(&["--release"], missing);
    refused(&["--backend", "llvm"], missing);

    let Some(helper) = llvm_helper::for_tests(repository) else {
        return;
    };
    let mut bytes = fs::read(&helper).unwrap();
    assert_eq!(
        format!("{:x}", Sha256::digest(&bytes)),
        sha256,
        "the helper is not the pinned one: {}",
        helper.display()
    );
    let mut results = Vec::new();
    for beside in [&bin.join("tessera-llvm"), &lib] {
        fs::copy(&helper, beside).unwrap();
        for flags in [
            &["--release"][..],
            &["--backend", "llvm"],
            &["--release", "--backend", "llvm"],
        ] {
            let output = release(&tessera, &folder, flags);
            assert!(output.status.success(), "{output:?}");
            results.push(fs::read(folder.join("app")).unwrap());
            fs::remove_file(folder.join("app")).unwrap();
        }
        fs::remove_file(beside).unwrap();
    }
    assert!(results.iter().all(|app| *app == results[0]));

    // One changed byte, and a helper that cannot run.
    let middle = bytes.len() / 2;
    bytes[middle] ^= 1;
    fs::write(&lib, &bytes).unwrap();
    let not = |why| {
        format!(
            "{} is not the tessera-llvm of this tessera: {why}",
            lib.display()
        )
    };
    refused(
        &["--release"],
        &not("tool \"tessera-llvm\" is not executable"),
    );
    fs::remove_file(&lib).unwrap();
    fs::copy(&helper, &lib).unwrap();
    let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    fs::set_permissions(&lib, mode).unwrap();
    fs::write(&lib, &bytes).unwrap();
    refused(&["--release"], &not("its SHA-256 differs"));
    // A wrong one does not hide the right one, which can be a link.
    fs::rename(&lib, bin.join("tessera-llvm")).unwrap();
    std::os::unix::fs::symlink(&helper, &lib).unwrap();
    let output = release(&tessera, &folder, &["--release"]);
    assert!(output.status.success(), "{output:?}");
}

/// The same program as with a package, and the same result and failure as with
/// Cranelift.
#[cfg(feature = "native-images")]
#[test]
fn a_release_build_is_what_llvm_builds_from_a_package() {
    if !packaged::backends().contains(&"llvm") {
        return;
    }
    let packaged = packaged::Packaged::new();
    let root = packaged.dir.path();
    fs::write(
        root.join("main.tes"),
        "use std.io (print)\nmain(n: Int) → Result Int IOError ←\n  _ ← print(f\"got {n}\\n\")?\n  Ok(quotient(12, n))\n",
    )
    .unwrap();
    let build = |name: &str, flags: &[&str]| {
        let output = Command::new(TESSERA)
            .current_dir(root)
            .args(["build", "main.tes", "-o", name])
            .args(flags)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        fs::read(root.join(name)).unwrap()
    };
    let package = [
        "--runtime-dir",
        "runtime",
        "--runtime-requirement",
        "requirement.json",
    ];
    let release = build("release", &["--release", "--profile", "production"]);
    let builtin = ["--backend", "llvm", "--linker", "builtin"];
    assert!(release == build("packaged", &[&builtin[..], &package].concat()));
    assert!(
        release
            == build(
                "both",
                &[&["--release", "--linker", "builtin"][..], &package].concat()
            )
    );
    assert!(release != build("quick", &["--backend", "cranelift"]));
    for (input, status) in [("3", 0), ("0", 1)] {
        let run = |name: &str| {
            let mut command = Command::new(root.join(name));
            packaged::call(command.args(["--stdout", "-"]), input)
        };
        let (release, quick) = (run("release"), run("quick"));
        assert_eq!(release.status.code(), Some(status), "{release:?}");
        assert_eq!(release, quick);
    }
}

#[test]
fn release_is_no_profile_and_goes_with_no_other_backend() {
    let folder = folder();
    let refused = |flags: &[&str]| {
        let output = Command::new(TESSERA)
            .current_dir(folder.path())
            .args(["build", "main.tes", "-o", "app"])
            .args(flags)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1), "{flags:?}: {output:?}");
        assert!(!folder.path().join("app").exists(), "{flags:?}");
        String::from_utf8(output.stderr).unwrap().trim().to_owned()
    };
    for backend in ["rust", "cranelift"] {
        assert_eq!(
            refused(&["--release", "--backend", backend]),
            format!("--release builds with LLVM and cannot be combined with --backend {backend}")
        );
    }
    assert_eq!(refused(&["--release", "--release"]), "duplicate --release");
    let durable = [
        "--profile",
        "durable",
        "--workflow",
        "w",
        "--schema-version",
        "1",
    ];
    for other in [
        &["--profile", "simulation"][..],
        &["--profile", "replay"],
        &durable,
        &["--train", "main.tes"],
    ] {
        assert_eq!(
            refused(&[&["--release"], other].concat()),
            "--release requires a production CPU build without training",
            "{other:?}"
        );
    }
}
