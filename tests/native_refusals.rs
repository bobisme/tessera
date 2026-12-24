//! What a user reads when native builds cannot compile a program: the place,
//! the reason, and the command that builds it with Rust if there is one.
#![cfg(all(
    feature = "native-cranelift",
    target_os = "linux",
    target_env = "gnu",
    target_arch = "x86_64"
))]

#[path = "support/packaged.rs"]
mod packaged;

use packaged::{Packaged, distribution::llvm_helper::backends};
use std::{fs, path::Path, process::Command};

const TESSERA: &str = env!("CARGO_BIN_EXE_tessera");

/// Build in a directory whose name needs quotes, and return the message.
fn refuse(packaged: &Packaged, backend: &str, source: &str, flags: &[&str]) -> String {
    let runtime = packaged.dir.path().canonicalize().unwrap();
    let output = Command::new(TESSERA)
        .current_dir(runtime.join("my apps"))
        .args(["build", source, "-o", "app", "--backend", backend])
        .args(flags)
        .arg("--runtime-dir")
        .arg(runtime.join("runtime"))
        .arg("--runtime-requirement")
        .arg(runtime.join("requirement.json"))
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1), "{source}: {output:?}");
    assert!(output.stdout.is_empty(), "{source}: {output:?}");
    assert!(!runtime.join("my apps/app").exists(), "{source}");
    String::from_utf8(output.stderr).unwrap().trim().to_owned()
}

/// Programs that Rust builds too, each with its line and reason.
const RUST: &[(&str, &str, &str)] = &[
    (
        include_str!("fixtures/network/get.tes"),
        "7",
        "network operations ('get')",
    ),
    (
        "use std.time (formatTimestamp, wallNow)\nmain() : () → String ← formatTimestamp(wallNow(), \"UTC\", \"fixed-offset-v1\")\n",
        "2",
        "the operation 'formatTimestamp'",
    ),
];

/// One test, because every test makes a runtime package of its own.
#[test]
fn a_refusal_names_the_place_the_reason_and_the_command_for_rust() {
    let packaged = Packaged::new();
    let folder = packaged.dir.path().join("my apps");
    fs::create_dir(&folder).unwrap();
    for backend in backends() {
        for (source, line, reason) in RUST {
            fs::write(folder.join("app.tes"), source).unwrap();
            assert_eq!(
                refuse(&packaged, backend, "app.tes", &["--native-effects"]),
                format!(
                    "app.tes:{line}: native builds do not support {reason}. To build with Rust instead, which needs rustc: tessera build app.tes -o app --backend rust"
                )
            );
        }
        // Rust cannot translate this one either, so there is no command.
        fs::write(
            folder.join("app.tes"),
            "use std.text (upper)\n\nmain(s) : String → String ← upper(s)\n",
        )
        .unwrap();
        let message = refuse(&packaged, backend, "app.tes", &[]);
        assert!(message.starts_with("app.tes:3: native builds do not support the operation '"));
        assert!(!message.contains("Rust"), "{message}");
    }
    the_command_for_rust_builds_the_same_entry(&packaged);
}

/// The place is in the file that holds the operation, as a path like the one
/// that the user typed. The command keeps the flags that select the program,
/// and works.
fn the_command_for_rust_builds_the_same_entry(packaged: &Packaged) {
    let folder = packaged.dir.path().join("my apps");
    fs::create_dir_all(folder.join("it's")).unwrap();
    fs::write(
        folder.join("it's/shown.tes"),
        "use std.time (formatTimestamp, fromUnixNanoseconds)\n\npub shown(n) : Int → String ←\n  formatTimestamp(fromUnixNanoseconds(n), \"UTC\", \"fixed-offset-v1\")\n",
    )
    .unwrap();
    fs::write(
        folder.join("it's/app.tes"),
        "use shown (shown)\nother(n) : Int → Int ← n\nfirst(n) : Int → String ← shown(n)\n",
    )
    .unwrap();
    let flags = ["--native-effects", "--only", "first"];
    let message = refuse(packaged, "cranelift", "it's/app.tes", &flags);
    let (place, command) = message
        .split_once(". To build with Rust instead, which needs rustc: ")
        .unwrap();
    assert_eq!(
        place,
        "it's/shown.tes:4: native builds do not support the operation 'formatTimestamp'"
    );
    assert_eq!(
        command,
        r"tessera build 'it'\''s/app.tes' -o app --backend rust --only first"
    );
    let path = format!(
        "{}:{}",
        Path::new(TESSERA).parent().unwrap().display(),
        std::env::var("PATH").unwrap()
    );
    let built = Command::new("sh")
        .current_dir(&folder)
        .env("PATH", path)
        .args(["-c", command])
        .output()
        .unwrap();
    assert!(built.status.success(), "{built:?}");
    assert!(folder.join("app").exists());
}
