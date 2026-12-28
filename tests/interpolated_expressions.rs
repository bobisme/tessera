//! Any one-line expression can stand inside the braces of an f-string.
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
    (output.status.success(), text)
}

const PROGRAM: &str = r##"use std.text
use std.seq

type Item ← ⟨tags: Seq String ∥ pair: (Int, Int)⟩

double(x: Int) → Int ← x * 2

apply(f: (Int → Int), x: Int) → String ← f"<{f(x)}>"

each(xs: Seq Int) → String ←
  k ← 10
  shown ← map(x ↦ f"{x + k}:{if x > 1 then "big" else "small}"}", xs)
  f"{shown[0]}, {length(shown)}, {seq.any(x ↦ x > k, xs)}"

checked(x: Int) → Result String String ←
  Ok(f"got {(if x > 0 then Ok(x) else Err("neg"))?}!")

main(xs: Seq Int) → Seq String ←
  item ← ⟨tags: ["a", "b"] ∥ pair: (3, 4)⟩
  [f"{item.pair.0 + item.pair.1} {{x}} {double(xs[0])}", apply(y ↦ y * y, 7), each(xs), f"é {f"in {f"ner {xs[0]}"}"}|{'"'}#", f"{getOr(text.join(20, ", ", item.tags), "?")}", f"{checked(1)} {checked(-1)}", f"{ xs → map(x ↦ x + 1) }"]
"##;

#[test]
fn expressions_run_the_same_in_a_native_build() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    fs::write(dir.join("main.tes"), PROGRAM).unwrap();
    fs::write(dir.join("input"), "[[1, 2]]").unwrap();
    let expected = concat!(
        r##"⟨result: ["7 {x} 2", "<49>", "11:small}, 2, false", "é in ner 1|\"#", "a, b", "##,
        r#""Ok(\"got 1!\") Err(\"neg\")", "[2, 3]"]⟩"#
    );
    let (_, found) = tessera(dir, &["run", "main.tes", "input"]);
    assert_eq!(found.trim(), expected);
    for backend in builds::backends() {
        let (built, text) = tessera(
            dir,
            &["build", "--backend", backend, "main.tes", "-o", backend],
        );
        assert!(built, "{text}");
        let native = Command::new(dir.join(backend))
            .stdin(fs::File::open(dir.join("input")).unwrap())
            .output()
            .unwrap();
        assert_eq!(String::from_utf8(native.stdout).unwrap().trim(), expected);
    }
    // Formatting leaves the text of an f-string alone.
    tessera(dir, &["fmt", "main.tes"]);
    let formatted = fs::read_to_string(dir.join("main.tes")).unwrap();
    assert!(formatted.contains(r#"f"{ xs → map(x ↦ x + 1) }""#));
    assert!(formatted.contains(r#"f"{x + k}:{if x > 1 then "big" else "small}"}""#));
}

#[test]
fn errors_name_the_place_inside_the_braces() {
    let dir = tempfile::tempdir().unwrap();
    for (body, expected) in [
        (r#"f"{y}""#, "1:32: unknown name 'y'"),
        (r#"f"{x:.2f}""#, "1:33: an interpolation has no format"),
        (r#"f"{x, x}""#, "found ','"),
        (r#"f"{x + }""#, "found '}'"),
        (r#"f"{x + "a"}""#, "line 1"),
    ] {
        let source = format!("main(x: Int) → String ← {body}\n");
        fs::write(dir.path().join("main.tes"), source).unwrap();
        let (passed, text) = tessera(dir.path(), &["check", "main.tes", "--no-lean"]);
        assert!(!passed && text.contains(expected), "{body}: {text}");
    }
}

#[test]
fn effects_inside_the_braces_count() {
    let dir = tempfile::tempdir().unwrap();
    let source = "use std.time

shown() → String
  effects
    io.stdout
  ← f\"{time.monotonicNow()}\"
";
    fs::write(dir.path().join("main.tes"), source).unwrap();
    let (passed, text) = tessera(dir.path(), &["check", "main.tes", "--no-lean"]);
    assert!(!passed && text.contains("time.monotonic"), "{text}");
}

#[test]
fn a_function_cannot_be_named_match() {
    let dir = tempfile::tempdir().unwrap();
    let source = "match(x: Int) → Int ← x\n\nmain(x: Int) → Int ← match x\n  0 → 1\n  _ → 2\n";
    fs::write(dir.path().join("main.tes"), source).unwrap();
    let (passed, text) = tessera(dir.path(), &["check", "main.tes"]);
    assert!(!passed && text.contains("cannot name a function"), "{text}");
}
