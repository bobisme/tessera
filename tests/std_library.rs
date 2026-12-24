//! Library functions that need no effects, tested in Tessera itself.
use std::{fs, path::Path, process::Command};

fn tessera(dir: &Path, args: &[&str]) -> (bool, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    let text = String::from_utf8([output.stdout, output.stderr].concat()).unwrap();
    (output.status.success(), text.trim().into())
}

#[test]
fn library_functions() {
    let source = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/std-library.tes"
    );
    let dir = tempfile::tempdir().unwrap();
    fs::copy(source, dir.path().join("main.tes")).unwrap();
    let (ok, text) = tessera(dir.path(), &["test", "main.tes"]);
    assert!(ok && text.contains(" 0 failed"), "{text}");
}

#[test]
fn native_builds_agree() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    fs::write(dir.join("input"), "5").unwrap();
    fs::write(
        dir.join("main.tes"),
        r#"use std.bits (shiftLeft)
use std.bytes as bytes
use std.math (gcd)
use std.net as net
use std.path as path
use std.seq as seq
use std.text as text

main(n: Int) → (String, Seq (Int, Int), String, Bool, Int, String, Bool, Int) ←
  read ← isOk(text.parseReal(".5")) and isOk(text.parseReal("5.e1")) and not(isOk(text.parseReal(".")))
  (bytes.toHex(bytes.writeI32LE(n)), seq.distinctBy(((a, b)) ↦ b, [(1, n), (2, n), (3, 1)]), path.joinText(["/a/b", "../c"]), net.isIPv6("::1"), shiftLeft(n, 4), text.formatIntBase(n, 2), read, gcd(n, 15))
"#,
    )
    .unwrap();
    let expected = r#"⟨result: ("05000000", [(1, 5), (3, 1)], "/a/c", true, 80, "101", true, 5)⟩"#;
    let run = tessera(dir, &["run", "main.tes", "input"]);
    assert_eq!(run, (true, expected.into()));
    let (ok, text) = tessera(dir, &["build", "main.tes", "-o", "program"]);
    assert!(ok, "{text}");
    let input = fs::File::open(dir.join("input")).unwrap();
    let native = Command::new(dir.join("program")).stdin(input).output();
    let native = String::from_utf8(native.unwrap().stdout).unwrap();
    assert_eq!(native.trim(), expected);
}

#[test]
fn modules_print_no_warnings() {
    let library = Path::new(env!("CARGO_MANIFEST_DIR")).join("stdlib/1");
    let public = fs::read_to_string(library.join("lib.tes")).unwrap();
    let mut uses = String::new();
    for entry in fs::read_dir(&library).unwrap() {
        let file = entry.unwrap().file_name().into_string().unwrap();
        if let Some(name) = file.strip_suffix(".tes")
            && public
                .lines()
                .any(|line| line == format!("pub use self.{name}"))
        {
            uses += &format!("use std.{name} as {name}Module\n");
        }
    }
    assert!(uses.contains("std.date "), "{uses}");
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("input"), "5").unwrap();
    fs::write(
        dir.path().join("main.tes"),
        format!("{uses}\nmain(n: Int) → Int ← n\n"),
    )
    .unwrap();
    let run = tessera(dir.path(), &["run", "main.tes", "input"]);
    assert_eq!(run, (true, "⟨result: 5⟩".into()));
}
