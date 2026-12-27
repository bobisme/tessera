//! The Unicode functions of `std.text` give the same in a native program as in
//! `run`: for every scalar value, and where neighbours matter (bn-72zt2).
#![cfg(all(
    feature = "native-cranelift",
    target_os = "linux",
    target_env = "gnu",
    target_arch = "x86_64"
))]

#[path = "support/packaged.rs"]
mod packaged;

use packaged::{Packaged, call, limited, text};
use serde_json::{Value, json};
use std::{os::unix::process::ExitStatusExt, path::Path, process::Command};

/// All scalar values, with `between` after each.
fn scalars(between: &str) -> String {
    let mut all = String::new();
    for scalar in '\0'..=char::MAX {
        all.push(scalar);
        all.push_str(between);
    }
    all
}

/// Run and build a program, and compare what they print for each input.
/// Returns the results as they print.
fn same(packaged: &Packaged, name: &str, source: &str, inputs: &[Value]) -> Vec<String> {
    let program = packaged.program(name, source);
    let binaries = packaged::backends().into_iter().map(|backend| {
        let (built, binary) = packaged.build(&program, backend);
        assert!(built.status.success(), "{name} {backend}: {built:?}");
        (backend, binary)
    });
    let binaries: Vec<_> = binaries.collect();
    let compare = |input: &Value| {
        let input = json!([input]).to_string();
        let mut run = Command::new(env!("CARGO_BIN_EXE_tessera"));
        run.arg("run").arg(&program.source).args(["-", "--json"]);
        let expected = call(&mut run, &input);
        assert!(expected.status.success(), "{name}: {expected:?}");
        for (backend, binary) in &binaries {
            let actual = call(limited(Path::new(binary)).arg("--json"), &input);
            assert!(actual.status.success(), "{name} {backend}");
            // The texts are too long to print.
            let first = (actual.stdout.iter().zip(&expected.stdout)).position(|(a, b)| a != b);
            assert!(
                actual.stdout == expected.stdout,
                "{name} {backend}: byte {first:?} differs"
            );
        }
        let shown = text(&expected.stdout).strip_prefix("⟨result: ").unwrap();
        shown.strip_suffix("⟩\n").unwrap().to_owned()
    };
    inputs.iter().map(compare).collect()
}

/// Texts of characters that affect each other.
fn mixed() -> Value {
    const PARTS: [&str; 40] = [
        "a", "Σ", "ς", "ß", "İ", "ı", "ŉ", "ΐ", "ǆ", "ǅ", "ﬁ", "é", "\u{301}", "\u{323}",
        "\u{345}", "\u{327}", "\u{1100}", "\u{1161}", "\u{11a8}", "각", "\u{915}", "\u{94d}",
        "\u{937}", "\u{200d}", "\u{fe0f}", "👩", "🏽", "👧", "🇩", "🇪", "\r", "\n", "\u{a0}",
        "\u{600}", "’", " ", "1", "½", "Å", "\u{1e9b}",
    ];
    let mut state = 20261226u64;
    let mut next = |below: u64| {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (state >> 33) % below
    };
    let mut texts = vec![String::new()];
    // Every pair, and longer ones.
    for a in PARTS {
        texts.extend(PARTS.map(|b| format!("{a}{b}")));
    }
    for _ in 0..2000 {
        let parts = 1 + next(12);
        texts.push((0..parts).map(|_| PARTS[next(40) as usize]).collect());
    }
    json!(texts)
}

fn each(result: &str, body: &str) -> String {
    format!("use std.text as t\nmain(texts: Seq String) → Seq {result} ← map(x ↦ {body}, texts)\n")
}

#[test]
fn upper_case_is_the_same() {
    let packaged = Packaged::new();
    let source = "use std.text as t\nmain(x: String) → String ← t.upper(x)\n";
    let inputs = [json!(""), json!("Straße ﬁ ŉ ΐ ί"), json!(scalars(""))];
    let results = same(&packaged, "upper", source, &inputs);
    assert_eq!(results[0], "\"\"");
    assert_eq!(results[1], format!("{:?}", "Straße ﬁ ŉ ΐ ί".to_uppercase()));
    // Beside `lower`, which uses the same tables.
    let source = each("(String, String)", "(t.upper(x), t.upper(t.lower(x)))");
    same(&packaged, "cases", &source, &[mixed()]);
}

#[test]
fn letter_properties_are_the_same() {
    let packaged = Packaged::new();
    let all = json!(scalars(""));
    let mut counts = Vec::new();
    for (name, has) in [
        ("isLetter", char::is_alphabetic as fn(char) -> bool),
        ("isUpper", char::is_uppercase),
        ("isLower", char::is_lowercase),
        ("isSpace", char::is_whitespace),
    ] {
        let source = format!(
            "use std.text as t\nmain(x: String) → String ← t.fromRunes(filter(t.{name}, t.toRunes(x)))\n"
        );
        let results = same(
            &packaged,
            name,
            &source,
            &[json!("aB \u{a0}é1"), all.clone()],
        );
        let kept = |text: &str| -> String { text.chars().filter(|&c| has(c)).collect() };
        assert_eq!(results[0], format!("{:?}", kept("aB \u{a0}é1")), "{name}");
        counts.push(results[1].chars().count());
    }
    // None of these is all or nothing.
    assert!(
        counts.iter().all(|n| (20..2_000_000).contains(n)),
        "{counts:?}"
    );
}

#[test]
fn graphemes_are_the_same() {
    let packaged = Packaged::new();
    let source = "use std.text as t\nmain(x: String) → (Seq String, Seq Int) ← (t.graphemes(x), t.graphemeOffsets(x))\n";
    let inputs = [
        json!(""),
        json!("e\u{301}👩‍👧🇩🇪🇫\r\nक्ष"),
        json!("a".repeat(100)),
    ];
    let results = same(&packaged, "graphemes", source, &inputs);
    assert_eq!(results[0], "([], [0])");
    let parts = ["e\u{301}", "👩‍👧", "🇩🇪", "🇫", "\r\n", "क्ष"];
    let offsets = [0, 3, 14, 22, 26, 28, 37];
    assert_eq!(results[1], format!("({parts:?}, {offsets:?})"));
    let source = each(
        "(Seq String, Seq Int)",
        "(t.graphemes(x), t.graphemeOffsets(x))",
    );
    same(&packaged, "mixed", &source, &[mixed()]);
}

/// The class of a scalar shows in whether it joins the letter before it and the
/// one after it.
#[test]
fn every_scalar_has_the_same_grapheme_class() {
    let packaged = Packaged::new();
    let source = "use std.text as t\nmain(x: String) → Seq Int ← t.graphemeOffsets(x)\n";
    let inputs = [
        "a",
        "\u{301}",
        "\u{1100}",
        "\u{94d}\u{915}",
        "\u{200d}👩",
        "🇩",
    ];
    let inputs = inputs.map(|between| json!(scalars(between)));
    same(&packaged, "classes", source, &inputs);
}

#[test]
fn normal_forms_are_the_same() {
    let packaged = Packaged::new();
    let source = |form: &str| {
        format!("use std.text as t\nmain(x: String) → String ← t.normalize(x, t.{form})\n")
    };
    let (alone, marked) = (json!(scalars("x")), json!(scalars("\u{301}\u{323}")));
    let inputs = [
        json!(""),
        json!("ﬁ e\u{301} \u{1100}\u{1161}"),
        alone,
        marked,
    ];
    for (form, expected) in [
        ("NFC", "ﬁ é 가"),
        ("NFD", "ﬁ e\u{301} \u{1100}\u{1161}"),
        ("NFKC", "fi é 가"),
        ("NFKD", "fi e\u{301} \u{1100}\u{1161}"),
    ] {
        let results = same(&packaged, form, &source(form), &inputs);
        assert_eq!(results[0], "\"\"");
        assert_eq!(results[1], format!("{expected:?}"), "{form}");
    }
    let forms = ["NFC", "NFD", "NFKC", "NFKD"].map(|form| format!("t.normalize(x, t.{form})"));
    let source = each(
        "(String, String, String, String)",
        &format!("({})", forms.join(", ")),
    );
    same(&packaged, "forms", &source, &[mixed()]);
}

/// Each function says so if the allocator refuses its result. The process ends if
/// that happens inside the crate for normal forms, which needs memory for more than
/// four combining marks in a row, or while the launcher prints the result.
#[test]
fn refused_memory_is_reported() {
    const SOURCE: &str = "use std.io (printOrFail)
use std.text as t
lengths(s: String) → Seq Int ← [length(t.upper(s)), length(t.lower(s)), length(t.normalize(s, t.NFC)), length(t.normalize(s, t.NFKD)), length(t.graphemes(s)), length(t.graphemeOffsets(s))]
main(s: String) → Bool ←
  before ← lengths(s)
  printOrFail(\"armed\")
  lengths(s) = before\n";
    let packaged = Packaged::new();
    let library = packaged.preload("refuse", include_str!("support/refuse.c"));
    let mut program = packaged.program("refused", SOURCE);
    program.effects = true;
    let marks = "\u{301}\u{323}".repeat(6);
    let input = json!([format!("Straße {marks}x").repeat(40)]).to_string();
    for backend in packaged::backends() {
        let (built, binary) = packaged.build(&program, backend);
        assert!(built.status.success(), "{backend}: {built:?}");
        let mut reported = std::collections::BTreeSet::new();
        let (mut finished, mut ended) = (0, 0);
        for refused in (0..80).chain([100_000]) {
            let mut command = limited(&binary);
            command.args(["--stdout", "--json"]);
            command
                .env("LD_PRELOAD", &library)
                .env("REFUSE", refused.to_string());
            let output = call(&mut command, &input);
            let at = format!("{backend} {refused}: {output:?}");
            match output.status.code() {
                Some(0) => {
                    assert!(text(&output.stdout).ends_with("⟨result: true⟩\n"), "{at}");
                    finished += 1;
                }
                Some(1) => {
                    let failure = packaged::diagnostic(&output);
                    let message = failure["message"].as_str().unwrap();
                    assert!(message.contains("allocator refused"), "{at}");
                    reported.insert(failure["operation"].as_str().unwrap().to_owned());
                }
                _ => {
                    let signal = output
                        .status
                        .signal()
                        .or(output.status.code().map(|code| code - 128));
                    assert_eq!(signal, Some(libc::SIGABRT), "{at}");
                    assert!(
                        text(&output.stderr).contains("memory allocation of"),
                        "{at}"
                    );
                    ended += 1;
                }
            }
        }
        println!("{backend}: {finished} finished, {ended} ended, {reported:?}");
        assert!(finished > 0, "{backend}");
        for operation in [
            "unicodeUpper",
            "unicodeLower",
            "unicodeNormalize",
            "graphemes",
            "unicodeGraphemeOffsets",
        ] {
            assert!(
                reported.contains(operation),
                "{backend} {operation}: {reported:?}"
            );
        }
    }
}
