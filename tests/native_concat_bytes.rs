//! Bytes made from sequences, and the functions of `std.text`, `std.bytes` and
//! `std.url` that make them, in packaged Cranelift and LLVM builds (bn-2khyj).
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

#[test]
fn sequences_of_bytes_convert_both_ways() {
    let import = "std.bytes as bytes\nuse std.seq as seq";
    let every = format!("[{:?}]", (0..=255).collect::<Vec<u8>>());
    let every: &'static str = every.leak();
    let inputs: &'static [&'static str] = vec![every, "[[]]", "[[7]]"].leak();
    compare(&[
        (
            "pack",
            import,
            "main(s) : Seq Byte → (Bytes, Seq Byte) ← (bytes.fromSeq(s), s)",
            inputs,
        ),
        (
            "unpack",
            import,
            "main(b) : Bytes → (Seq Byte, Bytes, Int) ← (bytes.toSeq(b), b, sum(map(x ↦ toInt(x), bytes.toSeq(b))))",
            inputs,
        ),
        (
            "both",
            import,
            "main(b) : Bytes → Bool ← bytes.fromSeq(bytes.toSeq(b)) = b",
            inputs,
        ),
        (
            "rows",
            import,
            "main(all) : Seq Bytes → (Seq (Seq Byte), Seq Bytes) ← (map(b ↦ bytes.toSeq(b), all), map(b ↦ bytes.fromSeq(reverse(bytes.toSeq(b))), all))",
            &["[[[1,2,3],[],[255]]]", "[[]]"],
        ),
        (
            "state",
            import,
            "main(b, k) : Bytes × Int → Bytes ← iterate(x ↦ bytes.fromSeq(seq.append(bytes.toSeq(x), bytes.toSeq(b))), k, b)",
            &["[[1,2],3]", "[[],2]", "[[9],0]"],
        ),
        (
            "arm",
            import,
            "main(b, k) : Bytes × Int → Option (Seq Byte) ← if k > 0 then Some(bytes.toSeq(b)) else None()",
            &["[[1,2],3]", "[[1,2],0]"],
        ),
    ]);
}

/// Every function, at the ends of its range and one beyond.
#[test]
fn whole_numbers_are_written() {
    let names = [
        "U16LE", "U16BE", "I16LE", "I16BE", "U32LE", "U32BE", "I32LE", "I32BE", "I64LE", "I64BE",
    ];
    let mut source = String::from(
        "use std.bytes as bytes\nmain(which, x) : Int × Int → Bytes ←\n  match which\n",
    );
    for (at, name) in names.iter().enumerate() {
        source += &format!("    {at} → bytes.write{name}(x)\n");
    }
    source += "    _ → encodeUtf8(\"\")\n";
    let mut inputs = Vec::new();
    for at in 0..names.len() {
        let bits = 16 << (at / 4).min(1) << (at / 8);
        let mut values = vec![0, 1, -1, 258, i64::MIN, i64::MAX];
        if bits < 64 {
            let (half, full) = (1_i64 << (bits - 1), 1_i64 << bits);
            values.extend([half - 1, half, -half, -half - 1, full - 1, full]);
        }
        inputs.extend(values.iter().map(|value| format!("[{at},{value}]")));
    }
    let inputs: Vec<_> = inputs.iter().map(|input| ("", input.as_str())).collect();
    let packaged = Packaged::new();
    let runs = packaged.compare(&packaged.program("write", &source), &inputs);
    let failed = runs.iter().filter(|run| !run.status.success()).count();
    // Of 12 values, 6 lie outside each range below 64 bits.
    assert_eq!(failed, 8 * 6);
}

#[test]
fn text_of_bytes_is_written_and_read() {
    compare(&[
        (
            "hex",
            "std.bytes (toHex)",
            "main(b) : Bytes → String ← toHex(b)",
            &["[[]]", "[[0,9,10,171,255]]"],
        ),
        (
            "unhex",
            "std.bytes (fromHex)",
            "main(s) : String → Option Bytes ← fromHex(s)",
            &[
                r#"[""]"#,
                r#"["00ffAb9F"]"#,
                r#"["abc"]"#,
                r#"["0g"]"#,
                r#"["é0"]"#,
            ],
        ),
        (
            "encode",
            "std.url (encode)",
            "main(s) : String → String ← encode(s)",
            &[r#"[""]"#, r#"["a-Z_0.~ /é日%"]"#],
        ),
        (
            "decode",
            "std.url (decode)",
            "main(s) : String → Option String ← decode(s)",
            &[
                r#"["a%20b%C3%A9"]"#,
                r#"["%"]"#,
                r#"["%FF"]"#,
                r#"[""]"#,
                r#"["plain"]"#,
            ],
        ),
        (
            "query",
            "std.url (parseQuery)",
            "main(s) : String → Seq (String, String) ← parseQuery(s)",
            &[r#"["a=1&b=%20x&c"]"#, r#"[""]"#, r#"["a=%"]"#],
        ),
        (
            "build",
            "std.url (buildQuery)",
            "main(s) : Seq (String, String) → String ← buildQuery(s)",
            &[r#"[[["a","1 &"],["é",""]]]"#, "[[]]"],
        ),
    ]);
}
