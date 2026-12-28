//! `r"\d+"`: a string in which a backslash is an ordinary character
//! (bn-177pz).
use std::{fs, path::Path, process::Command};
use tessera::language::Language;

#[cfg(all(
    feature = "native-cranelift",
    target_os = "linux",
    target_arch = "x86_64",
    target_env = "gnu"
))]
#[path = "support/packaged.rs"]
mod packaged;

fn tessera(dir: &Path, args: &[&str]) -> (bool, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    let text = String::from_utf8([output.stdout, output.stderr].concat()).unwrap();
    // Diagnostics give the whole path.
    let text = text.replace(&format!("{}/", dir.display()), "");
    (output.status.success(), text)
}

fn on(command: &str, source: &str, input: &str) -> (bool, String) {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("p.tes"), source).unwrap();
    fs::write(dir.path().join("in"), input).unwrap();
    match command {
        "run" => tessera(dir.path(), &["run", "p.tes", "in"]),
        _ => tessera(dir.path(), &[command, "p.tes"]),
    }
}

/// The result of an expression over `s = "x"`.
fn value(kind: &str, expression: &str) -> String {
    let source = format!("g(a: String) → String ← a\nmain(s: String) → {kind} ← {expression}\n");
    let (ok, text) = on("run", &source, "[\"x\"]");
    assert!(ok, "{expression}: {text}");
    let text = text.trim().strip_prefix("⟨result: ").unwrap();
    text.strip_suffix('⟩').unwrap().into()
}

#[test]
fn a_backslash_is_an_ordinary_character() {
    for (raw, plain) in [
        (r#"r"\d+""#, r#""\\d+""#),
        (r#"r"\""#, r#""\\""#),
        (r#"r"C:\temp\""#, r#""C:\\temp\\""#),
        (r#"r"\\""#, r#""\\\\""#),
        (r#"r"\u{41}\n""#, r#""\\u{41}\\n""#),
        (r##"r"a # {b} ← 'c'""##, r##""a # {b} ← 'c'""##),
        (r#"r"""#, r#""""#),
        // Without parentheses, and inside an f-string.
        (r#"g r"\""#, r#""\\""#),
        (r#"f"{g(r"\")}-{r"}\"}""#, r#""\\-}\\""#),
    ] {
        assert_eq!(
            value("Bool", &format!("({raw}) = {plain}")),
            "true",
            "{raw}"
        );
        assert_eq!(value("String", raw), value("String", plain), "{raw}");
    }
    assert_eq!(
        value("Seq String", r#"[r"\",s,r"b"]"#),
        r#"["\\", "x", "b"]"#
    );
}

#[test]
fn a_name_before_a_string_is_still_a_call() {
    let source = "r(s: String) → Int ← length(s)\n\nfor2(r: Int) → Int ← r\n\nmain(n: Int) → (Int, Int) ← (r(\"a\\n\"), for2(n))\n";
    let (ok, text) = on("run", source, "4");
    assert!(ok, "{text}");
    assert_eq!(text.trim(), "⟨result: (2, 4)⟩");
    assert_eq!(
        tessera::format::format(source, Language::Today).unwrap(),
        source
    );
}

#[test]
fn a_quote_inside_is_explained() {
    let why = "a raw string ends at its first '\"' and cannot contain one; write text with a \
               quote as \"…\", with \\\" for the quote and \\\\ for a backslash";
    let open = format!("unterminated string; {why}");
    for (literal, at, message) in [
        (r#"r"say \"hi\"""#, 8, why),
        (r#"r"a"b"c""#, 4, why),
        (r#"r"a""b""#, 4, why),
        (r#"r"(\w+)="(\w+)"""#, 9, why),
        (r#"r"\"""#, 4, why),
        (r#"r"[^"]+""#, 8, &*open),
        (r#"r"abc"#, 1, "unterminated string"),
        (
            "r\"a\u{202e}\"",
            4,
            "invisible bidirectional control U+202E",
        ),
    ] {
        let source = format!("main(s: String) → String ← {literal}\n");
        let start = source.find(literal).unwrap();
        for command in ["run", "check"] {
            let (ok, text) = on(command, &source, "[\"x\"]");
            assert!(!ok, "{literal}: {text}");
            let expected = format!("p.tes:1:{}: {message}", start + at);
            assert!(text.contains(&expected), "{command} {literal}: {text}");
        }
        let tree = tessera::syntax_tree::parse(&source, Language::Today);
        let mut problems = tree.problems.iter();
        assert!(
            problems.any(|p| p.message.starts_with(message)),
            "{literal}"
        );
        assert!(
            tessera::format::format(&source, Language::Today).is_err(),
            "{literal}"
        );
    }
}

const PROGRAM: &str = r#"type Place ← Root | Named(String)

## A documented constant.
drive() → String ← r"C:\"

kind(s: String) → Int ← match s
  r"\d" → 1
  "\\w" | r"\s" → 2
  r"" → 3
  _ → 4

of(p: Place) → String ← match p
  Named(r"\") → r"\\"
  Named(s) → s
  Root → r"/"

main(s: String) → (Int, String, Seq String) ←
  (kind(s), f"{of(Named(s))}{drive()}{r"\"}", [r"\",of(Root)])
"#;

const INPUTS: [&str; 5] = [
    r#"["\\d"]"#,
    r#"["\\s"]"#,
    r#"[""]"#,
    r#"["\\"]"#,
    r#"["d"]"#,
];

#[test]
fn patterns_take_them() {
    for (input, expected) in INPUTS.iter().zip([
        r#"(1, "\\dC:\\\\", ["\\", "/"])"#,
        r#"(2, "\\sC:\\\\", ["\\", "/"])"#,
        r#"(3, "C:\\\\", ["\\", "/"])"#,
        r#"(4, "\\\\C:\\\\", ["\\", "/"])"#,
        r#"(4, "dC:\\\\", ["\\", "/"])"#,
    ]) {
        let (ok, text) = on("run", PROGRAM, input);
        assert!(ok, "{text}");
        assert_eq!(text.trim(), format!("⟨result: {expected}⟩"), "{input}");
    }
}

#[test]
fn they_name_tests_and_stand_in_them() {
    let source = r#"use std.regex (matches)

number(s: String) → Bool
  spec
    requires s ≠ r"\"
  ← matches(s, r"^\d+$")

## Digits.
test r"only \d"
  assert number("12") and not number(r"\d")

test number
  r"back \": r"1" ⇒ true
  r"\d" ⇒ false

property r"\w"
  for n : Int[0..9]
    assert number(f"{n}")
"#;
    let (ok, text) = on("test", source, "");
    assert!(ok, "{text}");
    assert!(text.contains("4 passed; 0 failed"), "{text}");
    let docs = tessera::source::split(source).unwrap().docs;
    assert_eq!(docs[0].name, r"only \d");
}

#[test]
fn fmt_keeps_them_byte_for_byte() {
    let source = "f(s)←match s\n  r\"\\  #\\\"→r\"a  \\\"  # note\n  _→g(r\"\\\",r\"b\")\n";
    let formatted = tessera::format::format(source, Language::Today).unwrap();
    assert_eq!(
        formatted,
        "f(s) ← match s\n  r\"\\  #\\\" → r\"a  \\\"  # note\n  _ → g(r\"\\\", r\"b\")\n"
    );
    assert_eq!(
        tessera::format::format(&formatted, Language::Today).unwrap(),
        formatted
    );
    let before = tessera::syntax_tree::parse(source, Language::Today);
    assert!(before.problems.is_empty(), "{:?}", before.problems);
    assert!(before.equivalent(&tessera::syntax_tree::parse(&formatted, Language::Today)));
    assert_eq!(
        tessera::format::format(PROGRAM, Language::Today).unwrap(),
        PROGRAM
    );
}

#[test]
fn stock_builds_agree() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("p.tes"), PROGRAM).unwrap();
    let (ok, text) = tessera(
        dir.path(),
        &["build", "--backend", "rust", "p.tes", "-o", "p"],
    );
    assert!(ok, "{text}");
    for input in INPUTS {
        fs::write(dir.path().join("in"), input).unwrap();
        let output = Command::new(dir.path().join("p"))
            .stdin(fs::File::open(dir.path().join("in")).unwrap())
            .output()
            .unwrap();
        let (_, expected) = tessera(dir.path(), &["run", "p.tes", "in"]);
        assert_eq!(String::from_utf8(output.stdout).unwrap(), expected);
    }
}

#[cfg(all(
    feature = "native-cranelift",
    target_os = "linux",
    target_arch = "x86_64",
    target_env = "gnu"
))]
#[test]
fn native_builds_agree() {
    let packaged = packaged::Packaged::new();
    let mut program = packaged.program("raw", PROGRAM);
    program.stock = false;
    let inputs = INPUTS.map(|input| ("", input));
    for output in packaged.compare(&program, &inputs) {
        assert!(output.status.success());
    }
}
