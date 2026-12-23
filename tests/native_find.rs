//! `find`, `contains` and `cut` in packaged native programs and in programs
//! built with Rust (bn-1k07y).
#![cfg(all(
    feature = "native-cranelift",
    target_os = "linux",
    target_env = "gnu",
    target_arch = "x86_64"
))]

#[path = "support/packaged.rs"]
mod packaged;

use packaged::Packaged;

/// Texts whose matches lie in and across the sixteen bytes that are read at a
/// time, and at both ends.
fn texts() -> Vec<String> {
    let mut texts: Vec<String> = ["", "a", "ab", "aab", "xéy", "日本語本", "a\u{0}b", "Ã"]
        .map(String::from)
        .to_vec();
    for before in [0, 7, 8, 15, 16, 17, 40] {
        texts.push(format!("{}ab{}", "-".repeat(before), "-".repeat(20)));
        texts.push(format!("{}aé", "a".repeat(before)));
    }
    texts
}

#[test]
fn searches_in_text_match() {
    let packaged = Packaged::new();
    let source = "use std.text as text
main(xs, q) : Seq String × String → Seq (Option text.ByteSpan, Bool, Option (String, String)) ←
  map(x ↦ (text.find(x, q), text.contains(x, q), text.cut(x, q)), xs)
";
    let program = packaged.program("text", source);
    let texts = texts();
    let needles = [
        "",
        "a",
        "ab",
        "aab",
        "é",
        "本",
        "©",
        "\u{0}",
        "aaaaaaaaaaaaaaaaaé",
    ];
    let inputs: Vec<_> = needles
        .iter()
        .map(|needle| serde_json::to_string(&(&texts, needle)).unwrap())
        .collect();
    let inputs: Vec<_> = inputs.iter().map(|input| ("", input.as_str())).collect();
    let runs = packaged.compare(&program, &inputs);
    assert!(runs.iter().all(|run| run.status.success()), "{runs:?}");
}

#[test]
fn searches_in_views_match() {
    let packaged = Packaged::new();
    let source = "use std.bytes as bytes
main(a, b, start, end) : Bytes × Bytes × Int × Int → Result (Option Int, Bytes) bytes.Error ←
  part ← bytes.subview(bytes.view(a), start, end)?
  Ok((bytes.find(part, b), bytes.copy(part)))
";
    let program = packaged.program("views", source);
    let inputs = [
        "[[1,2,3,2],[2],0,4]",
        "[[1,2,3,2],[2],2,4]",
        "[[1,2,3,2],[2],2,3]",
        "[[1,2,3,2],[3,2],0,3]",
        "[[1,2,3,2],[],4,4]",
        "[[],[],0,0]",
        "[[],[1],0,0]",
        "[[255,128,255],[128,255],0,3]",
        "[[195,169],[169],0,2]",
        "[[1],[1],1,0]",
        "[[1],[1],0,2]",
        "[[1],[1],-1,1]",
        "[[1],[256],0,1]",
    ];
    let runs = packaged.compare(&program, &inputs.map(|input| ("", input)));
    let failed = runs.iter().filter(|run| !run.status.success()).count();
    assert_eq!(failed, 4, "{runs:?}");
}

/// The text and needle live in the state of a loop that also replaces them.
#[test]
fn searches_in_loops_match() {
    let packaged = Packaged::new();
    let source = "use std.text as text
step(state, x) : (String, Int) × String → (String, Int) ←
  match text.cut(state.0, x)
    None → (f\"{state.0}{x}\", state.1 - 1)
    Some((before, after)) → (f\"{after}{before}\", state.1 + (if text.contains(after, x) then 10 else 1))
main(first, xs) : String × Seq String → (String, Int) ← fold(step, (first, 0), xs)
";
    let program = packaged.program("loops", source);
    let inputs = [
        r#"["a=b=c",["=","=","é","é","","c"]]"#,
        r#"["",[]]"#,
        r#"["",["","x","x"]]"#,
    ];
    let runs = packaged.compare(&program, &inputs.map(|input| ("", input)));
    assert!(runs.iter().all(|run| run.status.success()), "{runs:?}");
}

/// Quadratic work would reach the time limit of the harness.
#[test]
fn repetitive_text_takes_linear_time() {
    let packaged = Packaged::new();
    let source = "use std.text as text
doubled(part: String, times: Int) → String ← iterate(t ↦ f\"{t}{t}\", times, part)
main(a, b, n, k) : String × String × Int × Int → (Option text.ByteSpan, Bool) ←
  needle ← f\"{doubled(a, k)}{b}\"
  (text.find(f\"{doubled(a, n)}{b}\", needle), text.contains(doubled(a, n), needle))
";
    let program = packaged.program("repetitive", source);
    let inputs = [r#"["a","b",22,20]"#, r#"["ab","a",21,19]"#];
    let runs = packaged.compare(&program, &inputs.map(|input| ("", input)));
    assert!(runs.iter().all(|run| run.status.success()), "{runs:?}");
}
