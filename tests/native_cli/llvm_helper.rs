//! `--backend llvm` runs the helper of its runtime package and nothing else.
use super::{Packaged, call, success};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Output},
    time::{Duration, Instant},
};

/// Arrays, attention, text, records, bytes and CSV: small enough to verify
/// after every pass, and between them they use most of the emitter.
const REPRESENTATIVE: [&str; 7] = [
    "examples/matmul.tes",
    "examples/energy.tes",
    "performance/native-ir/fixtures/branch.tes",
    "performance/native-ir/fixtures/filter.tes",
    "tests/fixtures/backends/repeated-helper.tes",
    "tests/fixtures/native-deployment/numerical.tes",
    "examples/attention-block.tes",
];

fn repository(path: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(path)
}

/// Replace the packaged helper, which may be a link to a shared file.
fn replace(packaged: &Packaged, change: impl FnOnce(&mut Vec<u8>)) {
    let helper = packaged.root().join("runtime/tessera-llvm");
    let mut bytes = fs::read(&helper).unwrap();
    change(&mut bytes);
    fs::remove_file(&helper).unwrap();
    fs::write(&helper, bytes).unwrap();
    fs::set_permissions(&helper, fs::Permissions::from_mode(0o755)).unwrap();
}

fn refused(output: &Output, destination: &Path, message: &str) {
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    assert!(stderr.contains(message), "{message:?} not in {stderr}");
    assert!(output.stdout.is_empty() && !destination.exists());
}

#[test]
fn a_missing_or_altered_helper_refuses_only_llvm_builds() {
    let packaged = Packaged::new();
    let Some(tools) = packaged.tools("llvm") else {
        return;
    };
    let root = packaged.root();
    let source = root.join("main.tes");
    let build = |name: &str, backend: &str| {
        let destination = root.join(name);
        let mut command = packaged.build(backend, &source, &destination, tools);
        (command.output().unwrap(), destination)
    };
    let helper = root.join("runtime/tessera-llvm");
    let manifest = root.join("runtime/runtime-manifest.json");
    let original = fs::read_to_string(&manifest).unwrap();

    // One changed byte, first alone and then with a manifest that agrees.
    replace(&packaged, |bytes| *bytes.last_mut().unwrap() ^= 1);
    let (output, destination) = build("altered", "llvm");
    refused(&output, &destination, "size or SHA-256 differs");
    let digest = Command::new("sha256sum").arg(&helper).output().unwrap();
    let digest = String::from_utf8(digest.stdout).unwrap();
    let mut value: serde_json::Value = serde_json::from_str(&original).unwrap();
    value["tools"]["tessera-llvm"]["sha256"] = digest[..64].into();
    fs::write(&manifest, value.to_string()).unwrap();
    let (output, destination) = build("agreed", "llvm");
    refused(&output, &destination, "size or SHA-256 differs");
    fs::write(&manifest, &original).unwrap();

    // Another program, a file that cannot run, and no file at all.
    fs::remove_file(&helper).unwrap();
    fs::copy("/bin/true", &helper).unwrap();
    let (output, destination) = build("other", "llvm");
    refused(&output, &destination, "tessera-llvm");
    fs::set_permissions(&helper, fs::Permissions::from_mode(0o644)).unwrap();
    let (output, destination) = build("mode", "llvm");
    refused(&output, &destination, "is not executable");
    fs::remove_file(&helper).unwrap();
    let (output, destination) = build("missing", "llvm");
    refused(&output, &destination, "missing or unreadable");
    if cfg!(feature = "native-cranelift") {
        let (output, destination) = build("cranelift", "cranelift");
        success(&output);
        success(&call(&mut Command::new(destination), tools, "8 2\n"));
    }
}

#[test]
fn a_package_without_the_helper_says_so() {
    let packaged = Packaged::new();
    let root = packaged.root();
    // The same package as one assembled without a helper.
    for name in ["runtime/runtime-manifest.json", "requirement.json"] {
        let path = root.join(name);
        let mut value: serde_json::Value =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        let tools = value["tools"].as_object_mut().unwrap();
        tools.remove("tessera-llvm");
        let features = value["identity"]["features"].as_array_mut().unwrap();
        features.retain(|feature| feature != "llvm-helper-v1");
        fs::write(&path, value.to_string()).unwrap();
    }
    let destination = root.join("refused");
    let output = packaged
        .build(
            "llvm",
            &root.join("main.tes"),
            &destination,
            &packaged.tools,
        )
        .output()
        .unwrap();
    refused(
        &output,
        &destination,
        "the runtime package has no tessera-llvm",
    );
}

/// The process that a build started, by its parent.
fn helper_of(parent: u32) -> Option<u32> {
    let threads = fs::read_dir(format!("/proc/{parent}/task")).ok()?;
    let children = threads.filter_map(|thread| {
        let children = thread.ok()?.path().join("children");
        fs::read_to_string(children).ok()
    });
    let children = children.collect::<String>();
    children.split_whitespace().find_map(|child| {
        let name = fs::read_to_string(format!("/proc/{child}/comm")).ok()?;
        (name.trim() == "tessera-llvm").then(|| child.parse().unwrap())
    })
}

#[test]
fn a_helper_that_is_killed_fails_the_build() {
    let packaged = Packaged::new();
    let Some(tools) = packaged.tools("llvm") else {
        return;
    };
    let root = packaged.root();
    let source = repository("examples/attention-block.tes");
    // On a fast machine the helper can be done before the signal. Then the build
    // succeeds, and says nothing about a helper that is killed.
    let killed = |signal: &str, destination: &Path| {
        let mut build = packaged
            .build("llvm", &source, destination, tools)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let start = Instant::now();
        let helper = loop {
            if let Some(helper) = helper_of(build.id()) {
                break Some(helper);
            }
            if build.try_wait().unwrap().is_some() {
                break None;
            }
            assert!(start.elapsed() < Duration::from_secs(120));
            std::thread::sleep(Duration::from_millis(1));
        };
        if let Some(helper) = helper {
            let mut kill = Command::new("kill");
            let kill = kill.args(["-s", signal, &helper.to_string()]);
            kill.stderr(std::process::Stdio::null()).status().unwrap();
        }
        build.wait_with_output().unwrap()
    };
    for (signal, number) in [("SEGV", "signal 11"), ("KILL", "signal 9")] {
        let found = (0..100).find_map(|attempt| {
            let destination = root.join(format!("{signal}-{attempt}"));
            let output = killed(signal, &destination);
            (!output.status.success()).then_some((output, destination))
        });
        let (output, destination) = found.expect("a signal reaches the helper in time");
        refused(
            &output,
            &destination,
            &format!("tessera-llvm was ended by {number}"),
        );
    }
}

#[test]
fn builds_can_share_a_package_and_paths_can_be_any_text() {
    let packaged = Packaged::new();
    let Some(tools) = packaged.tools("llvm") else {
        return;
    };
    let base = packaged.root().join("a b 'q' é 日本 🙂");
    let temporary = base.join("tmp dir ü");
    fs::create_dir_all(&temporary).unwrap();
    fs::rename(packaged.root().join("runtime"), base.join("run time")).unwrap();
    let source = base.join("progr am ß.tes");
    fs::write(&source, "main(x, y) : Int × Int → Int ← quotient(x, y)\n").unwrap();
    let start = |name: &str| {
        let destination = base.join(name);
        let child = Command::new(super::TESSERA)
            .arg("build")
            .arg(&source)
            .arg("-o")
            .arg(&destination)
            .args(["--backend", "llvm", "--runtime-dir"])
            .arg(base.join("run time"))
            .arg("--runtime-requirement")
            .arg(packaged.root().join("requirement.json"))
            .env("PATH", tools)
            .env("TMPDIR", &temporary)
            .stderr(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        (child, destination)
    };
    let builds = ["első", "zweite app"].map(start);
    let programs = builds.map(|(child, destination)| {
        success(&child.wait_with_output().unwrap());
        fs::read(destination).unwrap()
    });
    assert!(programs[0] == programs[1]);
    let output = call(&mut Command::new(base.join("zweite app")), tools, "8 2\n");
    success(&output);
    assert_eq!(output.stdout, "⟨result: 4⟩\n".as_bytes());
    assert_eq!(fs::read_dir(&temporary).unwrap().count(), 0);
}

#[test]
fn llvm_stays_valid_after_every_pass() {
    let packaged = Packaged::new();
    let Some(tools) = packaged.tools("llvm") else {
        return;
    };
    for source in REPRESENTATIVE {
        let programs = ["0", "1"].map(|each| {
            let destination = packaged.root().join(format!("each-{each}"));
            fs::remove_file(&destination).ok();
            let output = packaged
                .build("llvm", &repository(source), &destination, tools)
                .env("TESSERA_LLVM_VERIFY_EACH", each)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{source}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            fs::read(destination).unwrap()
        });
        assert!(programs[0] == programs[1], "{source}");
    }
}
