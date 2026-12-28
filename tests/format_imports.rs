//! `tessera fmt` adds missing imports from the standard library (bn-3omyy),
//! and lays out ranges and lists with `..xs`.
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
};
use tessera::language::Language;

fn fmt(dir: &Path, args: &[&str], input: &str) -> (Option<i32>, String, String) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .current_dir(dir)
        .arg("fmt")
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(input.as_bytes()).unwrap();
    drop(stdin);
    let output = child.wait_with_output().unwrap();
    let text = |bytes| String::from_utf8(bytes).unwrap();
    (
        output.status.code(),
        text(output.stdout),
        text(output.stderr),
    )
}

/// The same result from standard input, a file and the editor's function, and
/// `--check` fails exactly when something changes.
fn formats(source: &str, expected: &str) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("p.tes");
    fs::write(&file, source).unwrap();
    let changed = i32::from(source != expected);
    assert_eq!(
        fmt(dir.path(), &["--check", "p.tes"], "").0,
        Some(changed),
        "{source}"
    );
    assert_eq!(fs::read_to_string(&file).unwrap(), source);
    let (code, out, error) = fmt(dir.path(), &["-"], source);
    assert_eq!((code, out.as_str()), (Some(0), expected), "{error}");
    assert_eq!(fmt(dir.path(), &["p.tes"], "").0, Some(0));
    assert_eq!(fs::read_to_string(&file).unwrap(), expected);
    assert_eq!(fmt(dir.path(), &["--check", "p.tes"], "").0, Some(0));
    assert_eq!(
        tessera::format::format_file(source, Language::Today).unwrap(),
        expected
    );
}

#[test]
fn a_new_line_goes_before_the_first_declaration() {
    formats(
        "main(n: Int) → Seq Int ← flatMap(i ↦ range(0, i), range(0, n))  # keep\n",
        "use std.seq (flatMap, range)\n\n\
         main(n: Int) → Seq Int ← flatMap(i ↦ range(0, i), range(0, n))  # keep\n",
    );
    formats(
        "#!/usr/bin/env tessera\n# Title.\n\n# About main.\nmain(n: Int) → Int ← remainder(n, 2)\n",
        "#!/usr/bin/env tessera\n# Title.\n\nuse std.math (remainder)\n\n\
         # About main.\nmain(n: Int) → Int ← remainder(n, 2)\n",
    );
}

#[test]
fn a_name_joins_the_import_of_its_module() {
    formats(
        "use std.math (gcd as g, modulo)  # why\nuse std.text as t\n\n\
         main(n: Int) → Int ← remainder(n, length(range(0, n)))\n",
        "use std.math (gcd as g, modulo, remainder)  # why\nuse std.text as t\n\
         use std.seq (range)\n\n\
         main(n: Int) → Int ← remainder(n, length(range(0, n)))\n",
    );
    // A `pub use` would export the name too.
    formats(
        "pub use std.math (gcd)\n\nmain(n: Int) → Int ← remainder(n, 2)\n",
        "pub use std.math (gcd)\nuse std.math (remainder)\n\n\
         main(n: Int) → Int ← remainder(n, 2)\n",
    );
}

#[test]
fn tests_count_as_uses() {
    formats(
        "main(n: Int) → Int ← n\n\ntest \"a\"\n  assert range(0, 2) = [0,1]\n",
        "use std.seq (range)\n\n\
         main(n: Int) → Int ← n\n\ntest \"a\"\n  assert range(0, 2) = [0,1]\n",
    );
}

#[test]
fn other_names_are_left_alone() {
    for source in [
        // Several modules export `append`, and none exports `nothing`.
        "main(xs: Seq Int) → Seq Int ← append(xs, [1])\n",
        "main(xs: Seq Int) → Seq Int ← nothing(xs)\n",
        // The file defines, binds or imports these.
        "remainder(a, b) ← a\nmain(n: Int) → Int ← remainder(n, 2)\n",
        "main(remainder: Int) → Int ← remainder + 1\n",
        "main(n: Int) → Int ←\n  range ← n\n  range + 1\n",
        "use std.math (*)\nmain(n: Int) → Int ← remainder(n, 2)\n",
        "use other (remainder)\nmain(n: Int) → Int ← remainder(n, 2)\n",
        // The other module may export it.
        "use other (*)\nmain(n: Int) → Int ← remainder(n, 2)\n",
        // The new forms need no import.
        "main(n: Int) → Seq Int ← [..0..<n,..1..=n,3]\n",
    ] {
        formats(source, source);
    }
}

// rewrite:keep, this is about the text itself.
#[test]
fn a_module_before_a_dot_is_imported() {
    formats(
        "main(n: Int) → Option Int ← option.mapSome(x ↦ math.min(x, remainder(n, 2)), Some(n))\n",
        "use std.math as math\nuse std.option as option\nuse std.math (remainder)\n\n\
         main(n: Int) → Option Int ← option.mapSome(x ↦ math.min(x, remainder(n, 2)), Some(n))\n",
    );
    // Only a type, a test or a property uses it.
    formats(
        "show(value: json.Json) → Int ← 1\n\ntest \"a\"\n  assert seq.first([1]) = Some(1)\n\n\
         property \"b\"\n  for s: String\n    assert text.trim(s) = text.trim(text.trim(s))\n",
        "use std.json as json\nuse std.seq as seq\nuse std.text as text\n\n\
         show(value: json.Json) → Int ← 1\n\ntest \"a\"\n  assert seq.first([1]) = Some(1)\n\n\
         property \"b\"\n  for s: String\n    assert text.trim(s) = text.trim(text.trim(s))\n",
    );
    // The file binds the name somewhere, or no module has it.
    let used = "f(s: String) → String ← text.trim(s)\n";
    for bound in [
        "g(text: String) → Int ← length(text)\n",
        "g(s: String) → String ←\n  text ← s\n  text\n",
        "g(xs: Seq (Int, Int)) → Seq Int ← map(((text, x)) ↦ x, xs)\n",
        "type T ← ⟨text: Int⟩\n",
        "use other (text)\n",
        "use other as text\n",
        "use std (*)\n",
    ] {
        let source = format!("{bound}{used}");
        formats(&source, &source);
    }
    let source = "f(s: String) → String ← nothing.trim(s)\n";
    formats(source, source);
}

#[test]
fn an_import_makes_the_program_run() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("p.tes");
    fs::write(&file, "main(n: Int) → Seq Int ← range(0, n)\n").unwrap();
    let run = || {
        let run = ["run", file.to_str().unwrap(), "-"];
        let mut child = Command::new(env!("CARGO_BIN_EXE_tessera"))
            .args(run)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let _ = child.stdin.take().unwrap().write_all(b"3");
        child.wait_with_output().unwrap()
    };
    assert!(!run().status.success());
    assert_eq!(fmt(dir.path(), &["p.tes"], "").0, Some(0));
    assert_eq!(run().stdout, "⟨result: [0, 1, 2]⟩\n".as_bytes());
}

#[test]
fn ranges_and_spreads_have_no_inner_spaces() {
    formats(
        "main(n: Int) → Seq Int ← [ .. 0 ..<  n+1, ..  [ 1 ] , -1 ..=  - 1 → sum ]\n",
        "main(n: Int) → Seq Int ← [..0..<n+1,..[1],-1..=-1→sum]\n",
    );
    formats(
        "main(n: Int) → Seq Int ← - 1 ..<  n+1 → map(i ↦ i×2)\n",
        "main(n: Int) → Seq Int ← -1..<n + 1 → map(i ↦ i × 2)\n",
    );
}
