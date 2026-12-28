//! Library functions that need no effects, tested in Tessera itself.
#[path = "support/builds.rs"]
mod builds;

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
use std.bytes
use std.math (gcd)
use std.net
use std.path
use std.seq
use std.text

main(n: Int) → (String, Seq (Int, Int), String, Bool, Int, String, Bool, Int) ←
  read ← isOk(text.parseF64(".5")) and isOk(text.parseF64("5.e1")) and not(isOk(text.parseF64(".")))
  (bytes.toHex(bytes.writeI32LE(n)), seq.distinctBy(((a, b)) ↦ b, [(1, n), (2, n), (3, 1)]), path.joinText(["/a/b", "../c"]), net.isIPv6("::1"), shiftLeft(n, 4), text.formatIntBase(n, 2), read, gcd(n, 15))
"#,
    )
    .unwrap();
    let expected = r#"⟨result: ("05000000", [(1, 5), (3, 1)], "/a/c", true, 80, "101", true, 5)⟩"#;
    let run = tessera(dir, &["run", "main.tes", "input"]);
    assert_eq!(run, (true, expected.into()));
    for backend in builds::backends() {
        let (ok, text) = tessera(
            dir,
            &["build", "--backend", backend, "main.tes", "-o", backend],
        );
        assert!(ok, "{text}");
        let input = fs::File::open(dir.join("input")).unwrap();
        let native = Command::new(dir.join(backend)).stdin(input).output();
        let native = String::from_utf8(native.unwrap().stdout).unwrap();
        assert_eq!(native.trim(), expected);
    }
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

/// Loops that end with their work, not after a fixed number of steps.
#[test]
fn whole_numbers_of_every_length() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("main.tes");
    std::fs::write(
        &file,
        "use std.math (gcd, powerInt)
use std.text (formatIntBase, parseIntBase)
main(a: Int, b: Int) → (Int, Int) ← (gcd(a, b), gcd(b, a))
pub power(a: Int, b: Int) → Int ← powerInt(a, b)
pub sized(a: I64, b: I64) → I64 ← powerInt(a, b)
pub base(a: Int, b: Int) → (String, Bool) ←
  written ← formatIntBase(a, b)
  (written, parseIntBase(written, b) = Ok(a))
",
    )
    .unwrap();
    let run = |entry: &str, input: &str| {
        let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_tessera"));
        let data = dir.path().join("input");
        std::fs::write(&data, input).unwrap();
        command.arg("run").arg(&file).arg(&data);
        let output = command.args(["--only", entry]).output().unwrap();
        let text = if output.status.success() {
            output.stdout
        } else {
            output.stderr
        };
        String::from_utf8(text).unwrap().trim().to_owned()
    };
    for (input, result) in [
        // Two neighbors in the Fibonacci numbers need the most steps.
        ("7540113804746346429 4660046610375530309", "(1, 1)"),
        ("0 0", "(0, 0)"),
        ("-12 18", "(6, 6)"),
        ("9223372036854775807 49", "(49, 49)"),
    ] {
        assert_eq!(run("main", input), format!("⟨result: {result}⟩"), "{input}");
    }
    for entry in ["power", "sized"] {
        for (input, result) in [
            ("3 39", Some("4052555153018976267")),
            ("-2 63", Some("-9223372036854775808")),
            ("7 0", Some("1")),
            ("0 0", Some("1")),
            ("-1 9223372036854775807", Some("-1")),
            ("1 9223372036854775807", Some("1")),
            ("2 63", None),
            ("2 64", None),
            ("-3 1000", None),
            ("2 9223372036854775807", None),
        ] {
            let found = run(entry, input);
            // An Int goes on where an I64 stops.
            let exact = match input {
                "2 63" => Some("9223372036854775808"),
                "2 64" => Some("18446744073709551616"),
                _ => None,
            };
            if let (Some(exact), "power") = (exact, entry) {
                assert_eq!(found, format!("⟨result: {exact}⟩"));
                continue;
            }
            if (input, entry) == ("-3 1000", "power") {
                assert!(
                    found.starts_with("⟨result: 1322070819480806636890455259"),
                    "{found}"
                );
                continue;
            }
            if (input, entry) == ("2 9223372036854775807", "power") {
                assert!(found.contains("more than 16777216 bits"), "{found}");
                continue;
            }
            match result {
                Some(result) => assert_eq!(found, format!("⟨result: {result}⟩"), "{input}"),
                None => assert!(found.contains("integer overflow"), "{input}: {found}"),
            }
        }
    }
    for (input, written) in [
        ("0 2", "0".into()),
        ("-9223372036854775808 2", format!("-1{}", "0".repeat(63))),
        ("9223372036854775807 2", "1".repeat(63)),
        ("-255 16", "-ff".into()),
    ] {
        assert_eq!(run("base", input), format!("⟨result: ({written:?}, true)⟩"));
    }
    assert!(run("base", "5 1").contains("out of bounds"));
}
