//! `std.bytes.fromSeq` and `toSeq`, in the interpreter and a native build.
#[path = "support/builds.rs"]
mod builds;

use std::{fs, process::Command};

const SOURCE: &str = r#"use std.bytes
use std.math (remainder)

hexDigit(value: Int) → Int ← if value < 10 then 48 + value else 87 + value

hex(input: Bytes) → Bytes ←
  digits ← map(b ↦ [hexDigit(quotient(toInt(b), 16)), hexDigit(remainder(toInt(b), 16))], bytes.toSeq(input))
  bytes.fromSeq(map(bytes.toU8, fold(append, [], digits)))

main(xs: Seq Int) → ⟨hex: String ∥ same: Bool ∥ empty: Int ∥ literal: String⟩ ←
  packed ← bytes.fromSeq(map(bytes.toU8, xs))
  text ← bytes.decodeUtf8Lossy(hex(packed))
  ⟨hex: text ∥ same: length(packed) = length(xs) ∥ empty: length(bytes.fromSeq([])) ∥ literal: bytes.decodeUtf8Lossy(bytes.fromSeq(map(bytes.toU8, [72, 105])))⟩
"#;

fn run(command: &mut Command) -> (bool, String) {
    let output = command.output().unwrap();
    let text = [output.stdout, output.stderr].concat();
    (output.status.success(), String::from_utf8(text).unwrap())
}

#[test]
fn values_become_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let path = |name: &str| dir.path().join(name);
    let source = SOURCE.replace("use std.math", "use std.seq (append)\nuse std.math");
    fs::write(path("main.tes"), source).unwrap();
    let tessera = || {
        let mut command = Command::new(env!("CARGO_BIN_EXE_tessera"));
        command.current_dir(dir.path());
        command
    };
    for backend in builds::backends() {
        let (built, message) =
            run(tessera().args(["build", "--backend", backend, "main.tes", "-o", backend]));
        assert!(built, "{message}");
        for (input, succeeds, expected) in [
            (
                "[[0, 255, 16]]",
                true,
                "⟨hex: \"00ff10\", same: true, empty: 0, literal: \"Hi\"⟩",
            ),
            (
                "[[]]",
                true,
                "⟨hex: \"\", same: true, empty: 0, literal: \"Hi\"⟩",
            ),
            ("[[1, 256]]", false, "outside U8 range"),
            ("[[-1]]", false, "outside U8 range"),
        ] {
            fs::write(path("input"), input).unwrap();
            let interpreted = run(tessera().args(["run", "main.tes", "input"]));
            let native =
                run(Command::new(path(backend)).stdin(fs::File::open(path("input")).unwrap()));
            for (ok, text) in [interpreted, native] {
                assert_eq!(ok, succeeds, "{input}: {text}");
                assert!(text.contains(expected), "{input}: {text}");
            }
        }
    }
}

#[test]
fn values_that_may_not_fit_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("main.tes");
    fs::write(
        &entry,
        "use std.bytes\nmain(xs: Seq Int) → Bytes ← bytes.fromSeq(xs)\n",
    )
    .unwrap();
    let (ok, text) = run(Command::new(env!("CARGO_BIN_EXE_tessera"))
        .arg("check")
        .arg(&entry)
        .arg("--no-lean"));
    assert!(!ok && text.contains("Seq U8"), "{text}");
}
