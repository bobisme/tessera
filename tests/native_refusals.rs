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
const RUST: &[(&str, &[&str], &str, &str)] = &[
    (
        include_str!("fixtures/network/get.tes"),
        &["--native-effects"],
        "7",
        "HTTP requests to a server ('get')",
    ),
    (
        "use std.net (resolve)\nmain(host) : String → Result (Seq String) IOError ← resolve(host, 80)\n",
        &["--native-effects"],
        "2",
        "looking up host names ('resolve')",
    ),
    (
        "use std.net (listen)\nuse std.task (both)\n\nopen(at, unit) : String × Unit → Bool ←\n  match listen(at)\n    Ok(_) → true\n    Err(_) → false\n\nmain(at) : String → (Bool, Int) ← both(open(at), unit ↦ 1, [\"net.listen\"])\n",
        &["--native-effects"],
        "5",
        "sockets in a program that opens a task scope or group yet (bn-3sz2x)",
    ),
    (
        "\nmain(n) : Int → Transition Int Int ← if n > 0 then Continue(n) else Stop(n)\n",
        &[],
        "2",
        "the type Transition Int as input or result of main",
    ),
];

/// One test, because every test makes a runtime package of its own.
#[test]
fn a_refusal_names_the_place_the_reason_and_the_command_for_rust() {
    let packaged = Packaged::new();
    let folder = packaged.dir.path().join("my apps");
    fs::create_dir(&folder).unwrap();
    for backend in backends() {
        for (source, flags, line, reason) in RUST {
            fs::write(folder.join("app.tes"), source).unwrap();
            assert_eq!(
                refuse(&packaged, backend, "app.tes", flags),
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
        "double(xs) : Vec Int n → Vec Int n ← xs + xs\n\npub shown(xs) : Vec Int n → String ←\n  f\"{sum(double(xs))}\"\n",
    )
    .unwrap();
    fs::write(
        folder.join("it's/app.tes"),
        "use shown (shown)\nother(n) : Int → Int ← n\nfirst(xs) : Vec Int n → String ← shown(xs)\n",
    )
    .unwrap();
    let flags = ["--only", "first"];
    let message = refuse(packaged, "cranelift", "it's/app.tes", &flags);
    let (place, command) = message
        .split_once(". To build with Rust instead, which needs rustc: ")
        .unwrap();
    let expected = "it's/shown.tes:4: native builds cannot call a helper that takes and returns only numeric arrays";
    assert!(place.starts_with(expected), "{message}");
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
