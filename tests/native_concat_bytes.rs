//! `concatSeq` of Bytes, and the functions of `std.text` that use it, in
//! packaged Cranelift and LLVM builds (bn-2khyj).
#![cfg(all(
    feature = "native-cranelift",
    target_os = "linux",
    target_arch = "x86_64",
    target_env = "gnu"
))]

#[path = "support/packaged.rs"]
mod packaged;

use packaged::{Packaged, each, text};

type Case = (
    &'static str,
    &'static str,
    &'static str,
    &'static [&'static str],
);

fn compare(cases: &[Case]) {
    let packaged = Packaged::new();
    each(cases, |(name, import, body, inputs)| {
        let inputs: Vec<_> = inputs.iter().map(|&input| ("", input)).collect();
        let program = packaged.program(name, &format!("use {import}\n{body}\n"));
        packaged.compare(&program, &inputs);
    });
}

#[test]
fn bytes_are_joined_wherever_they_come_from() {
    let seq = "std.seq as seq";
    compare(&[
        (
            "argument",
            seq,
            "main(s) : Seq Bytes → (Bytes, Seq Bytes) ← (seq.concat(s), s)",
            &[
                "[[]]",
                "[[[]]]",
                "[[[],[]]]",
                "[[[0,255,128]]]",
                "[[[1],[],[2,3],[254]]]",
            ],
        ),
        (
            "literal",
            seq,
            "main(a, b) : Bytes × Bytes → Bytes ← seq.concat([a, b, a])",
            &["[[],[]]", "[[1,200],[3]]"],
        ),
        (
            "made",
            seq,
            "main(s) : Seq String → Bytes ← seq.concat(map(x ↦ seq.append(encodeUtf8(x), encodeUtf8(\"é\")), s))",
            &["[[]]", r#"[["a","","日本"]]"#],
        ),
        (
            "helper",
            seq,
            "main(rows) : Seq ⟨n: Int ∥ b: Seq Bytes⟩ → Seq ⟨n: Int ∥ b: Bytes⟩ ← map(r ↦ ⟨n: r.n ∥ b: joined(r.b)⟩, rows)

joined(parts) : Seq Bytes → Bytes ← seq.concat(parts)",
            &[r#"[[{"n":1,"b":[[1],[2]]},{"n":2,"b":[]}]]"#, "[[]]"],
        ),
        (
            "nested",
            seq,
            "main(s) : Seq (Seq Bytes) → Bytes ← seq.concat(seq.concat(s))",
            &["[[]]", "[[[[1],[255]],[],[[3,4]]]]"],
        ),
        (
            "state",
            seq,
            "main(s, k) : Seq Bytes × Int → Bytes ← iterate(b ↦ seq.concat([b, seq.concat(s)]), k, seq.concat(s))",
            &["[[[1],[2]],3]", "[[],2]", "[[[9]],0]"],
        ),
        (
            "arm",
            seq,
            "main(s, k) : Seq Bytes × Int → Result Bytes Int ← if k > 0 then Ok(seq.concat(s)) else Err(length(seq.concat(s)))",
            &["[[[1],[2]],3]", "[[[1],[2]],0]"],
        ),
    ]);
}

#[test]
fn the_library_joins_and_replaces() {
    compare(&[
        (
            "join",
            "std.text (joinWith)",
            "main(by, s) : String × Seq String → String ← joinWith(by, s)",
            &[
                r#"["-",[]]"#,
                r#"["-",["a"]]"#,
                r#"["é",["a","","日"]]"#,
                r#"["",["a","b"]]"#,
            ],
        ),
        (
            "replace",
            "std.text (replaceAll)",
            "main(s, a, b) : String × String × String → String ← replaceAll(s, a, b)",
            &[
                r#"["banana","an","é"]"#,
                r#"["abc","","-"]"#,
                r#"["","x","y"]"#,
                r#"["aaa","a",""]"#,
            ],
        ),
        (
            "split",
            "std.text (splitOn)",
            "main(s, by) : String × String → (Seq String, Int, Int) ← (splitOn(s, by), length(splitOn(s, by)), length(splitOn(s, \"\")))",
            &[
                r#"["aé日",""]"#,
                r#"["",""]"#,
                r#"["",","]"#,
                r#"["a,b",","]"#,
            ],
        ),
    ]);
}

/// 200,000 parts: a copy of the result for each one would take minutes.
#[test]
fn many_parts_are_joined_in_one_pass() {
    let packaged = Packaged::new();
    let program = packaged.program(
        "many",
        "use std.seq (range)
use std.text (joinWith)
main(n) : Int → (Int, String) ←
  s ← joinWith(\", \", map(i ↦ f\"part {i}\", range(0, n)))
  (length(s), slice(length(s) - 12, length(s), s))
",
    );
    let runs = packaged.compare(&program, &[("", "[200000]")]);
    assert!(text(&runs[0].stdout).contains("part 199999"));
}
