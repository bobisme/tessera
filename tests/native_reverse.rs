//! `reverse` on values of the scalar evaluator, and `std.text.formatIntBase`,
//! which uses it, in packaged Cranelift and LLVM builds (bn-2khyj).
#![cfg(all(
    feature = "native-cranelift",
    target_os = "linux",
    target_arch = "x86_64",
    target_env = "gnu"
))]

#[path = "support/packaged.rs"]
mod packaged;

use packaged::{Packaged, each, text};
use serde_json::json;

#[test]
fn every_kind_of_item_is_reversed() {
    let seq = |item: &str| format!("main(xs) : Seq {item} → Seq {item} ← reverse(xs)\n");
    let cases: &[(&str, String, &[&str])] = &[
        ("int", seq("Int"), &["[[1,2,3]]", "[[7]]", "[[]]"]),
        ("bool", seq("Bool"), &["[[true,true,false]]", "[[]]"]),
        ("real", seq("Real"), &["[[1.5,-0.0]]", "[[]]"]),
        ("rune", seq("Rune"), &[r#"[["a","é","😀"]]"#]),
        ("text", seq("String"), &[r#"[["a","","日本","b"]]"#, "[[]]"]),
        (
            "pair",
            seq("(Int, Int)"),
            &["[[[1,2],[3,4],[5,6]]]", "[[]]"],
        ),
        ("bytes", seq("Bytes"), &["[[[0,255],[],[7]]]"]),
        ("nested", seq("(Seq Int)"), &["[[[1,2],[],[3]]]"]),
        (
            "record",
            seq("⟨name: String ∥ at: Option Int⟩"),
            &[r#"[[{"name":"x","at":null},{"name":"y","at":4}]]"#],
        ),
        (
            "vector",
            "main(a, s) : Vec Int n × String → (Seq Int, String) ← (map(x ↦ x, reverse(a)), s)\n"
                .into(),
            &[r#"[[1,2,3],"x"]"#, r#"[[],"x"]"#],
        ),
    ];
    let packaged = Packaged::new();
    each(cases, |(name, source, inputs)| {
        let inputs: Vec<_> = inputs.iter().map(|&input| ("", input)).collect();
        packaged.compare(&packaged.program(name, source), &inputs);
    });
}

/// The source is read again, the result replaces a loop state, and a reversed
/// vector has the length of its source.
#[test]
fn values_around_a_reversal_match() {
    let cases: &[(&str, &str, &[&str])] = &[
        (
            "again",
            "main(xs) : Seq String → (Seq String, Seq String, Seq String) ← (reverse(xs), xs, reverse(reverse(xs)))\n",
            &[r#"[["a","b","c"]]"#, "[[]]"],
        ),
        (
            "state",
            "main(xs, k) : Seq Int × Int → Seq Int ← iterate(s ↦ map(x ↦ x × 2, reverse(s)), k, xs)\n",
            &["[[1,2,3],3]", "[[1,2],0]"],
        ),
        (
            "arm",
            "main(xs, back) : Seq String × Bool → Seq String ← if back then reverse(xs) else xs\n",
            &[r#"[["a","b"],true]"#, r#"[["a","b"],false]"#],
        ),
        (
            "length",
            "main(a) : Vec Int n → Bool ← sum(reverse(a) × a) > 9\n",
            &["[[1,2,3]]", "[[]]"],
        ),
    ];
    let packaged = Packaged::new();
    each(cases, |(name, source, inputs)| {
        let inputs: Vec<_> = inputs.iter().map(|&input| ("", input)).collect();
        packaged.compare(&packaged.program(name, source), &inputs);
    });
}

#[test]
fn numbers_are_written_in_a_base() {
    let numbers = [0, 1, -1, 35, 36, -255, 1 << 40, i64::MAX, i64::MIN];
    let cases: Vec<_> = numbers
        .iter()
        .flat_map(|number| [2, 7, 10, 16, 36].map(|base| json!([number, base])))
        .collect();
    let packaged = Packaged::new();
    let program = packaged.program(
        "base",
        "use std.text (formatIntBase)\nmain(xs) : Seq (Int, Int) → Seq String ← map(((x, base)) ↦ formatIntBase(x, base), xs)\n",
    );
    let input = json!([cases]).to_string();
    // The last base is not allowed.
    let runs = packaged.compare(&program, &[("", &input), ("", "[[[5,10],[5,37]]]")]);
    let printed = text(&runs[0].stdout);
    assert!(printed.contains("\"-8000000000000000\""), "{printed}");
    assert!(!runs[1].status.success());
}
