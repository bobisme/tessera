//! `std.json` in packaged builds against the interpreter: every error code and
//! where it is, limits at every size, and damage at every byte.
use super::{HEAP_CHECK, TESSERA, bytes, call, flat, success};
use serde_json::{Value, json};
use std::{collections::BTreeSet, fs, path::Path, process::Command};

const SOURCE: &str = include_str!("../fixtures/native-json.tes");
const LARGE: i64 = i64::MAX;

/// Byte, depth, node and token limits.
type Limits = [i64; 4];
const ROOMY: Limits = [LARGE, 128, LARGE, LARGE];

/// Every kind of value, escape and character width, and white space.
const RICH: &str = " {\"z\": [ null, false, true, -0, 9223372036854775808123, 1.2300E+0009, 5e-3 ],\n\
    \t\"\\uD834\\uDD1E\\u0001\\\"\\\\\\/\\b\\f\\n\\r\\t\": {\"é€𝄞\u{7f}\": [[], {}, [[\"\"]], {\"\": \"\\u00e9\"}]}, \"a\":[1,[2,{\"b\":3}],4] } ";

/// Input, the limits of both directions and the exact outcome, before it is
/// printed.
fn pinned() -> Vec<(Vec<u8>, Limits, Limits, String)> {
    let mut cases: Vec<(Vec<u8>, Limits, Limits, String)> = Vec::new();
    let mut decoded = |input: &[u8], limits: Limits, outcome: &str| {
        cases.push((input.to_vec(), limits, ROOMY, outcome.into()));
    };
    for (input, outcome) in [
        (&b" [ ] "[..], "Ok []"),
        (b"{\"b\":1,\"a\":[{}]}", "Ok {\"b\":1,\"a\":[{}]}"),
        (b"\"\\ud834\\uDD1E\\u0041\"", "Ok \"\u{1d11e}A\""),
        (b"\"\\u0000\\u001f\\u007f\"", "Ok \"\\u0000\\u001f\u{7f}\""),
        (
            b"-9223372036854775808999.000E-0099",
            "Ok -9223372036854775808999.000E-0099",
        ),
        (b"", "0 unexpectedEnd"),
        (b"[1", "2 unexpectedEnd"),
        (b"[1,", "3 unexpectedEnd/1"),
        (b"{\"a\":[1,{\"b\"", "12 unexpectedEnd/=a/1/=b"),
        (b"[1 2]", "3 syntax"),
        (b"[01]", "2 syntax/0"),
        (b"{a:1}", "1 syntax"),
        (b"{\"a\":\"\n\"}", "6 syntax/=a"),
        (b"[1] 2", "4 trailingData"),
        (
            b"{\"a\":1,\"b\":{\"c\":0,\"\\u0063\":1}}",
            "18 duplicateKey/=b/=c",
        ),
        (b"[\"\xff\"]", "2 invalidUtf8/0"),
        (b"[\"\xed\xa0\x80\"]", "2 invalidUtf8/0"),
        (b"[\"a\xf0\x9f\x99\"]", "3 invalidUtf8/0"),
        (b"[0,\"\\ud800x\"]", "4 invalidScalar/1"),
        (b"\"\\udc00\"", "1 invalidScalar"),
        (b"\"\\ud834\\u0041\"", "1 invalidScalar"),
    ] {
        decoded(input, ROOMY, outcome);
    }
    decoded(b"[10,20]", [4, 128, 99, 99], "4 byteLimit");
    decoded(b"[10,2000]", [99, 128, 99, 3], "7 tokenLimit/1");
    decoded(b"[[1]]", [99, 1, 99, 99], "2 depthLimit/0/0");
    decoded(b"[1,2]", [99, 128, 2, 99], "3 nodeLimit/1");
    decoded(b"1", [99, 129, 99, 99], "0 invalidLimits");
    decoded(b"1", [-1, 9, 99, 99], "0 invalidLimits");
    for depth in [1, 127, 128, 129] {
        let input = ["[".repeat(depth), "]".repeat(depth)].concat();
        decoded(input.as_bytes(), ROOMY, &format!("Ok {input}"));
        let input = [&"[".repeat(depth), "1", &"]".repeat(depth)].concat();
        let outcome = if depth == 129 {
            format!("129 depthLimit{}", "/0".repeat(129))
        } else {
            format!("Ok {input}")
        };
        decoded(input.as_bytes(), ROOMY, &outcome);
    }
    // Reading succeeds and writing meets its own limits.
    for (input, limits, outcome) in [
        ("{\"a\":[1,2]}", [7, 9, 9, 9], "encode 7 byteLimit/=a"),
        ("{\"a\":[1,234]}", [99, 9, 9, 3], "Ok {\"a\":[1,234]}"),
        (
            "{\"a\":[1,2345]}",
            [99, 9, 9, 3],
            "encode 11 tokenLimit/=a/1",
        ),
        ("{\"a\":[1,2]}", [99, 1, 9, 9], "encode 6 depthLimit/=a/0"),
        ("{\"a\":[1,2]}", [99, 9, 3, 9], "encode 8 nodeLimit/=a/1"),
        ("1", [99, 9, -1, 9], "encode 0 invalidLimits"),
    ] {
        cases.push((input.into(), ROOMY, limits, outcome.into()));
    }
    cases
}

/// Enough closed containers below open ones that the reader drops what is left
/// of them, and then an end that depends on what it kept.
pub fn verify_long(root: &Path, backend: &str, tools: &Path) {
    const COUNT: usize = 3500;
    // Built by `verify`.
    let source = root.join("json.tes");
    let binary = root.join(format!("{backend}-json"));
    let item = "{\"a\":1,\"b\":[2],\"c\":3}";
    let open = format!("{{\"x\":0,\"y\":[4,[{}", vec![item; COUNT].join(","));
    let end = open.len();
    let cases = [
        ("]]}", format!("Ok {open}]]}}")),
        (
            "],5],\"z\":{\"x\":6},\"x\":7}",
            format!("{} duplicateKey/=x", end + 17),
        ),
        (
            ",{\"a\":[8",
            format!("{} unexpectedEnd/=y/1/{COUNT}/=a", end + 8),
        ),
        ("],}", format!("{} syntax/=y/2", end + 2)),
    ];
    let documents = cases
        .iter()
        .map(|(rest, _)| (format!("{open}{rest}").into(), ROOMY, ROOMY));
    let input = input(&documents.collect::<Vec<_>>()).to_string();
    let expected: String = cases.iter().map(|(_, text)| format!("{text}§")).collect();
    let expected = format!("⟨result: {expected:?}⟩\n");
    for command in [
        &mut Command::new(&binary),
        Command::new(TESSERA).arg("run").arg(&source),
    ] {
        let output = call(command, tools, &input);
        success(&output);
        let text = String::from_utf8(output.stdout).unwrap();
        // The documents are too long to print.
        let same = text
            .bytes()
            .zip(expected.bytes())
            .take_while(|(a, b)| a == b);
        let at = same.count();
        assert!(text == expected, "{backend} {command:?} differs at {at}");
    }
}

/// The rich document cut or damaged at every byte and under every limit that
/// it meets, in both directions.
fn swept() -> Vec<(Vec<u8>, Limits, Limits)> {
    let rich = RICH.as_bytes();
    let mut cases = Vec::new();
    for at in 0..=rich.len() {
        cases.push((rich[..at].to_vec(), ROOMY, ROOMY));
        for damage in [
            &b"\xff"[..],
            b"\xe2\x82",
            b"\"",
            b"\\",
            b"\x00",
            b",",
            b"]",
            b"1",
        ] {
            let input = [&rich[..at], damage, &rich[at..]].concat();
            cases.push((input, ROOMY, ROOMY));
        }
        if at < rich.len() {
            let input = [&rich[..at], &rich[at + 1..]].concat();
            cases.push((input, ROOMY, ROOMY));
        }
    }
    for lane in 0..4 {
        let most = [rich.len() + 1, 8, 32, 32][lane];
        for limit in 0..=most {
            let mut limits = ROOMY;
            limits[lane] = limit as i64;
            cases.push((rich.to_vec(), limits, ROOMY));
            cases.push((rich.to_vec(), ROOMY, limits));
        }
    }
    cases
}

fn input(cases: &[(Vec<u8>, Limits, Limits)]) -> Value {
    let limits = |[bytes, depth, nodes, tokens]: Limits| json!({"bytes": bytes, "depth": depth, "nodes": nodes, "tokenBytes": tokens});
    let mut raw: Vec<u8> = Vec::new();
    let mut parts = Vec::new();
    for (bytes, first, second) in cases {
        let start = raw.len();
        raw.extend(bytes);
        parts.push(json!([start, raw.len(), limits(*first), limits(*second)]));
    }
    json!([raw, parts])
}

pub fn verify(root: &Path, backend: &str, tools: &Path, build: &flat::Build<'_>) {
    let source = root.join("json.tes");
    let binary = root.join(format!("{backend}-json"));
    fs::write(&source, SOURCE).unwrap();
    success(&build(backend, &source, &binary, tools).output().unwrap());

    let pinned = pinned();
    let mut cases: Vec<_> = pinned
        .iter()
        .map(|(input, first, second, _)| (input.clone(), *first, *second))
        .collect();
    cases.extend(swept());
    let input = input(&cases).to_string();
    let run = |command: &mut Command| {
        let output = call(command, tools, &input);
        success(&output);
        let text = String::from_utf8(output.stdout).unwrap();
        let text = text.strip_prefix("⟨result: \"").unwrap();
        let text = text.strip_suffix("\"⟩\n").unwrap();
        let found: Vec<_> = text.split_terminator('§').map(str::to_owned).collect();
        assert_eq!(found.len(), cases.len());
        found
    };
    let mut native = Command::new(&binary);
    // A double or early release fails under a checking allocator.
    if Path::new(HEAP_CHECK).exists() {
        native.env("LD_PRELOAD", HEAP_CHECK);
        let tunables = "glibc.malloc.check=3:glibc.malloc.perturb=165";
        native.env("GLIBC_TUNABLES", tunables);
    }
    let actual = run(&mut native);
    let expected = run(Command::new(TESSERA).arg("run").arg(&source));
    for ((actual, expected), case) in actual.iter().zip(&expected).zip(&cases) {
        assert_eq!(actual, expected, "{backend} {case:?}");
    }
    let wrong: Vec<_> = actual
        .iter()
        .zip(&pinned)
        .filter(|(actual, (.., outcome))| format!("\"{actual}\"") != format!("{outcome:?}"))
        .map(|(actual, (input, .., outcome))| (String::from_utf8_lossy(input), outcome, actual))
        .collect();
    assert!(wrong.is_empty(), "{backend}: {wrong:#?}");
    let codes = |encode: bool| -> BTreeSet<_> {
        let errors = actual.iter().filter(|text| !text.starts_with("Ok "));
        errors
            .filter(|text| text.starts_with("encode ") == encode)
            .map(|text| {
                text.trim_start_matches("encode ")
                    .split(['/', ' '])
                    .nth(1)
                    .unwrap()
            })
            .collect()
    };
    assert_eq!(codes(false).len(), 11, "{:?}", codes(false));
    assert_eq!(codes(true).len(), 5, "{:?}", codes(true));
}

/// Packages without the new helpers refuse only the programs that need them.
pub fn verify_packages(root: &Path, backend: &str, tools: &Path) {
    let missing = "does not advertise joined text and JSON tokens";
    let read = "use std.json (decodeText, defaults)
main(text) : String → Bool ← isOk(decodeText(text, defaults()))
";
    let joined = "use std.text (Error, join)
main(parts) : Seq String → Result String Error ← join(100, \", \", parts)
";
    let plain = "main(text) : String → String ← f\"{text}{text}\"\n";
    let programs = [
        ("read", read, "", missing),
        ("joined", joined, "", missing),
        ("plain", plain, "", ""),
    ];
    bytes::older_package(root, backend, tools, "text-tokens", &programs);
    let replaced = "main(raw) : Bytes → String ← decodeUtf8Lossy(raw)
";
    let missing = "does not advertise replacement of malformed UTF-8";
    let programs = [
        ("replaced", replaced, "", missing),
        ("plain", plain, "", ""),
    ];
    bytes::older_package(root, backend, tools, "utf8-lossy", &programs);
    let digest = "main(raw) : Bytes → String ← sha256Hex(raw)
";
    let missing = "does not advertise SHA-256 digests";
    let programs = [
        ("digest", digest, "", missing),
        ("replaced", replaced, "", ""),
        ("plain", plain, "", ""),
    ];
    bytes::older_package(root, backend, tools, "sha256", &programs);
    let missing = "does not advertise upper case, letters, normal forms or graphemes";
    let upper = "use std.text (upper)
main(s) : String → String ← upper(s)
";
    let letter = "use std.text (isLetter)
main(r) : Rune → Bool ← isLetter(r)
";
    let graphemes = "main(s) : String → Int ← length(graphemes(s))
";
    // Older packages had this one.
    let lower = "use std.text (lower)
main(s) : String → String ← lower(s)
";
    let programs = [
        ("upper", upper, "", missing),
        ("letter", letter, "", missing),
        ("graphemes", graphemes, "", missing),
        ("lower", lower, "", ""),
    ];
    bytes::older_package(root, backend, tools, "unicode-text", &programs);
    // The first only passes a key on, and the second calls a helper.
    let passed = "main(root, s) : RandomKey × String → (RandomKey, String) ← (root, s)
";
    let drawn = "use std.random (uniformIntAt)
main(root, n) : RandomKey × Int → Int ← uniformIntAt(root, 0, 9, n)
";
    // Its entry has no key, so only the helpers that it calls need the feature.
    let own = "use std.random (key, uniformInt)
main(seed) : Int → Int ← uniformInt(key(seed), 0, 9)
";
    let saved = "use std.random (key, saveKey)
main(seed) : Int → String ← saveKey(key(seed))
";
    let missing = "does not advertise random keys";
    let programs = [
        ("passed", passed, "", missing),
        ("drawn", drawn, "", missing),
        ("own", own, "", missing),
        ("digest", digest, "", ""),
        ("plain", plain, "", ""),
    ];
    bytes::older_package(root, backend, tools, "random-keys", &programs);
    let missing = "does not advertise making, splitting and saving random keys";
    let programs = [
        ("own", own, "", missing),
        ("saved", saved, "", missing),
        ("drawn", drawn, "", ""),
        ("plain", plain, "", ""),
    ];
    bytes::older_package(root, backend, tools, "random-operations", &programs);
    let equal = "main(a) : Seq Int → Int ← g(a, 1) + g(a, 2)\ng(a, k) ← f(a, k) + 1\nf(a, k) ← a[k] × a[0]\n";
    let once = "main(a) : Seq Int → Int ← a[1] × a[2]\n";
    let refused = "does not advertise failure sites that are stored once";
    let programs = [("equal", equal, "", refused), ("different", once, "", "")];
    bytes::older_package(root, backend, tools, "repeated-sites", &programs);
    let searched = "use std.text (contains)
main(a, b) : String × String → Bool ← contains(a, b)
";
    let missing = "does not advertise a search in Bytes or String";
    let programs = [
        ("searched", searched, "", missing),
        ("plain", plain, "", ""),
    ];
    bytes::older_package(root, backend, tools, "bytes-find", &programs);
    let missing = "does not advertise Bytes in collections";
    let programs = [
        (
            "given",
            "main(rows) : Seq Bytes → Int ← length(rows)\n",
            "",
            missing,
        ),
        (
            "made",
            "main(raw) : Bytes → Option (Seq (Int, Bytes)) ← Some([(1, raw)])\n",
            "",
            missing,
        ),
        // No row of the entry holds Bytes.
        (
            "inside",
            "main(raw) : Bytes → Int ← fold((n, b) ↦ n + length(b), 0, [raw, raw])\n",
            "",
            missing,
        ),
        (
            "taken",
            "use std.fs (streamFile)\nmain(n) : Int → Result Int IOError ←\n  chunks ← takeUpTo(n, streamFile(1, \"a\"))?\n  Ok(length(chunks))\n",
            "native-effects",
            missing,
        ),
        (
            "sent",
            "use std.task as task\nmain(raw) : Bytes → Option Bytes ← task.scope(unit ↦ task.join(task.spawn(unit ↦ raw, [])))\n",
            "native-tasks",
            missing,
        ),
        (
            "alone",
            "main(raw) : Bytes → (Int, Bytes) ← (length(raw), raw)\n",
            "",
            "",
        ),
    ];
    bytes::older_package(root, backend, tools, "bytes-rows", &programs);
}

/// Joined text with every shape of input.
pub fn verify_text(root: &Path, backend: &str, tools: &Path, build: &flat::Build<'_>) {
    let joined = "use std.text (Error, join)
main(limit, separator, parts, raw) : Int × String × Seq String × Bytes → (Result String Error, String, String) ←
  replaced ← decodeUtf8Lossy(raw)
  (join(limit, separator, parts), replaced, f\"{replaced}{separator}\")
";
    let mut inputs = Vec::new();
    for parts in [
        &[][..],
        &[""],
        &["é"],
        &["", ""],
        &["a", "", "𝄞b"],
        &[
            "x",
            "y",
            "z",
            "wwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwww",
        ],
    ] {
        for separator in ["", ",", "é𝄞"] {
            for limit in [-1, 0, 1, 2, 3, 8, 1000] {
                inputs.push(json!([limit, separator, parts, [0xff, 0x61, 0xe2, 0x82]]).to_string());
            }
        }
    }
    for raw in [
        &b""[..],
        b"plain",
        b"\xff",
        b"a\xe2\x82",
        b"\xf0\x9f\x99\x82\xf0\x9f",
        b"\xed\xa0\x80x\xc0\xaf",
    ] {
        inputs.push(json!([9, "-", ["a"], raw]).to_string());
    }
    let case = ("joined-text", joined, &inputs[..]);
    flat::compare(root, backend, tools, build, &[(case, false)]);
}

/// Number tokens and `decimalF64` in both directions. Every text that is a
/// JSON number keeps its spelling and is the F64 that Rust reads.
pub fn verify_numbers(root: &Path, backend: &str, tools: &Path, build: &flat::Build<'_>) {
    let mut texts: Vec<String> = ["inf", "NaN", "1_0", " 7", "7 ", "0x1", "١", "1e5.0", "- 1"]
        .map(str::to_owned)
        .into();
    for sign in ["", "-", "+"] {
        for whole in ["", "0", "7", "00", "01", "9007199254740993"] {
            for part in ["", ".", ".0", ".50", ".30000000000000004"] {
                for power in [
                    "", "e", "e0", "E+2", "e-0007", "e308", "e309", "e-324", "e-400",
                ] {
                    texts.push(format!("{sign}{whole}{part}{power}"));
                }
            }
        }
    }
    let source = include_str!("../fixtures/native-json-numbers.tes");
    let inputs: Vec<_> = texts
        .chunks(200)
        .map(|part| json!([part]).to_string())
        .collect();
    let case = ("json-numbers", source, &inputs[..]);
    flat::compare(root, backend, tools, build, &[(case, false)]);

    // The interpreter is no witness of its own, so Rust reads them too.
    let binary = root.join(format!("{backend}-numbers"));
    let file = root.join(format!("{backend}-numbers.tes"));
    fs::write(&file, source).unwrap();
    success(&build(backend, &file, &binary, tools).output().unwrap());
    let output = call(
        &mut Command::new(&binary),
        tools,
        &json!([texts]).to_string(),
    );
    success(&output);
    let printed = String::from_utf8(output.stdout).unwrap();
    let list = printed.strip_prefix("⟨result: ").unwrap();
    let list = list.strip_suffix("⟩\n").unwrap();
    let lines: Vec<String> = serde_json::from_str(list).unwrap();
    assert_eq!(lines.len(), texts.len());
    let mut numbers = 0;
    for (text, line) in texts.iter().zip(&lines) {
        let raw = serde_json::from_str::<&serde_json::value::RawValue>(text);
        let strict = raw.is_ok_and(|raw| raw.get() == text);
        let words: Vec<_> = line.split(' ').collect();
        assert_eq!(words[0] == text, strict, "{text}: {line}");
        if strict {
            let value: f64 = text.parse().unwrap();
            if value.is_finite() {
                let read = words[1].parse::<f64>().unwrap();
                assert_eq!(read.to_bits(), value.to_bits(), "{text}: {line}");
            } else {
                assert_eq!(words[1], "outOfRange", "{text}: {line}");
            }
            numbers += 1;
        }
    }
    assert!(numbers > 100, "{numbers}");
}
