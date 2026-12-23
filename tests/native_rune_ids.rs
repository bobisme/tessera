//! `runeIds`, and the parsers of `std.text` that use it, in packaged Cranelift
//! and LLVM builds (bn-2y85l).
#![cfg(all(
    feature = "native-cranelift",
    target_os = "linux",
    target_arch = "x86_64",
    target_env = "gnu"
))]

#[path = "support/packaged.rs"]
mod packaged;

use packaged::{Packaged, Program, text};
use serde_json::{Value, json};

/// A program that maps a function over one sequence, so that a run has many
/// cases. Returns what `run` printed.
fn agree(name: &str, source: &str, input: &Value) -> String {
    let packaged = Packaged::new();
    let program = packaged.program(name, source);
    let input = input.to_string();
    let runs = packaged.compare(&program, &[("", &input)]);
    assert!(runs[0].status.success(), "{name}: {:?}", runs[0]);
    text(&runs[0].stdout).into()
}

/// `rune` before, between and after the runes of `word`, and in place of each.
fn with_rune(word: &str, rune: char) -> Vec<String> {
    let runes: Vec<_> = word.chars().collect();
    (0..=runes.len())
        .flat_map(|at| {
            [at, (at + 1).min(runes.len())].map(|rest| {
                let (before, after) = (&runes[..at], &runes[rest..]);
                before.iter().chain([&rune]).chain(after).collect()
            })
        })
        .collect()
}

#[test]
fn parse_int_matches() {
    let mut words: Vec<String> = [
        "0",
        "-0",
        "+7",
        "007",
        "9223372036854775807",
        "9223372036854775808",
        "-9223372036854775808",
        "-9223372036854775809",
        "99999999999999999999999",
        "",
        "-",
        "+",
        "--1",
        "1-",
        " 1",
        "1 ",
        "12a",
        "٣",
    ]
    .map(String::from)
    .into();
    for rune in ['é', '日', '😀'] {
        words.extend(with_rune("-120", rune));
    }
    let printed = agree(
        "int",
        "use std.text (parseInt, NumberError)\nmain(xs) : Seq String → Seq (Result Int NumberError) ← map(parseInt, xs)\n",
        &json!([words]),
    );
    for expected in [
        "Ok(9223372036854775807)",
        "Ok(-9223372036854775808)",
        "OutOfRange",
        "ExpectedEnd",
        "ExpectedDigit",
    ] {
        assert!(printed.contains(expected), "{expected}: {printed}");
    }
}

#[test]
fn parse_int_base_matches() {
    let mut words: Vec<String> = [
        "ff",
        "-FF",
        "zZ",
        "1010",
        "7fffffffffffffff",
        "8000000000000000",
        "-8000000000000000",
        "-8000000000000001",
        "",
        "-",
        // A sign for kelvin, whose lowercase form is the letter k.
        "K",
    ]
    .map(String::from)
    .into();
    words.extend(with_rune("-1a", 'é'));
    let bases = [2, 10, 16, 36, 1, 37, 0, -5];
    let cases: Vec<_> = words
        .iter()
        .flat_map(|word| bases.map(|base| json!([word, base])))
        .collect();
    let printed = agree(
        "base",
        "use std.text (parseIntBase, NumberError)\nmain(xs) : Seq (String, Int) → Seq (Result Int NumberError) ← map(((x, base)) ↦ parseIntBase(x, base), xs)\n",
        &json!([cases]),
    );
    assert!(printed.contains("Ok(255)") && printed.contains("Ok(-9223372036854775808)"));
}

/// As `std.bytes.fromHex` reads digits. Native builds refuse the rest of that
/// function, `bytePack`.
#[test]
fn a_helper_reads_hexadecimal_digits() {
    let source = "value(id: Int) → Int ← if id > 15 then id - 6 else id

digits(text) : String → Option (Seq Int) ←
  match runeIds(\"0123456789abcdefABCDEF\", text)
    Ok(ids) if length(ids) = quotient(length(ids), 2) × 2 → Some(map(value, ids))
    _ → None()

main(xs) : Seq String → Seq (Option (Seq Int)) ← map(digits, xs)
";
    let printed = agree(
        "hex",
        source,
        &json!([["", "0", "00", "fF", "DEADbeef", "g0", "0g", "0é", "é"]]),
    );
    assert!(printed.contains("Some([13, 14, 10, 13, 11, 14, 14, 15])"));
}

#[test]
fn tasks_parse_numbers() {
    let source = "use std.task as task
use std.text (parseInt)

parsed(text) : String → Int ← match parseInt(text)
  Ok(value) → value
  Err(error) → -1 - error.offset

main(xs) : Seq String → (Seq Int, Int) ←
  task.both(unit ↦ task.mapConcurrent(2, parsed, xs, []), unit ↦ parsed(\"4x\"), [])
";
    let packaged = Packaged::new();
    let program = Program {
        effects: true,
        ..packaged.program("tasks", source)
    };
    let input = r#"[["12","-7","","1é","x","300"]]"#;
    let runs = packaged.compare(&program, &[("", input)]);
    assert_eq!(
        text(&runs[0].stdout).trim(),
        "⟨result: ([12, -7, -1, -2, -1, 300], -2)⟩"
    );
}

/// Splitmix64, as the other generated tests use.
struct Random(u64);

impl Random {
    fn below(&mut self, bound: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) % bound as u64) as usize
    }

    fn word(&mut self, runes: &[char], longest: usize) -> String {
        let len = self.below(longest + 1);
        (0..len).map(|_| runes[self.below(runes.len())]).collect()
    }
}

/// Alphabets with repeated runes, of every width in UTF-8, and texts that they
/// cover, or miss at any place.
#[test]
fn generated_alphabets_match() {
    const RUNES: [char; 12] = [
        '\0',
        '0',
        'a',
        '\x7f',
        '\u{80}',
        'é',
        '\u{301}',
        '\u{7ff}',
        '日',
        '\u{ffff}',
        '😀',
        '\u{10ffff}',
    ];
    let mut random = Random(0x2985);
    let mut cases = vec![("".to_string(), "".to_string())];
    for _ in 0..600 {
        let alphabet = random.word(&RUNES, 14);
        let letters: Vec<_> = alphabet.chars().collect();
        let mut covered = String::new();
        if !letters.is_empty() {
            covered = random.word(&letters, 10);
        }
        if random.below(3) == 0 {
            covered.push_str(&random.word(&RUNES, 3));
        }
        cases.push((alphabet, covered));
    }
    let expected: Vec<_> = cases
        .iter()
        .map(|(alphabet, text)| {
            let place = |rune| alphabet.chars().position(|letter| letter == rune);
            let ids: Vec<_> = text.chars().map(place).collect();
            match ids.iter().position(Option::is_none) {
                Some(at) => format!("Err({at})"),
                None => format!("Ok({:?})", ids.into_iter().flatten().collect::<Vec<_>>()),
            }
        })
        .collect();
    let failed = expected
        .iter()
        .filter(|case| case.starts_with("Err"))
        .count();
    assert!((100..500).contains(&failed), "{failed} of 601 fail");
    let printed = agree(
        "generated",
        "main(xs) : Seq (String, String) → Seq (Result (Seq Int) Int) ← map(((alphabet, x)) ↦ runeIds(alphabet, x), xs)\n",
        &json!([cases]),
    );
    assert_eq!(
        printed.trim(),
        format!("⟨result: [{}]⟩", expected.join(", "))
    );
}

/// The result, or its ids alone, leaves the step that made it.
#[test]
fn ids_outlive_the_step() {
    let source = "ids(alphabet, x) : String × String → Seq Int ←
  match runeIds(alphabet, x)
    Ok(found) → found
    Err(at) → [at, -1]

main(alphabet, xs) : String × Seq String → (Seq Int, Bool, Seq (Seq Int)) ←
  last ← fold((known, x) ↦ if length(x) > 2 then ids(alphabet, x) else known, [0], xs)
  same ← runeIds(alphabet, xs[0]) = runeIds(alphabet, xs[1])
  (last, same, map(x ↦ ids(alphabet, x), xs))
";
    let packaged = Packaged::new();
    let program = packaged.program("outlive", source);
    packaged.compare(
        &program,
        &[
            ("", r#"["abc",["abc","cab","a","bbbb","b"]]"#),
            ("", r#"["abc",["xa","xb"]]"#),
            ("", r#"["abc",["aax","aay","abd"]]"#),
            ("", r#"["",["",""]]"#),
        ],
    );
}

/// Stock Rust refuses this example, so the coverage gate can not have it.
#[test]
fn the_text_format_example_matches() {
    let reports = [
        r#"[["β",2],["a",1],["a b",-9223372036854775808]]"#,
        r#"[["x",9223372036854775808]]"#,
        r#"[["x",1],["x",2]]"#,
        "{}",
        r#"[["x", 1,]]"#,
    ]
    .map(str::as_bytes);
    let lines = [
        "B is +1,-2 from A",
        "β is +0,+9223372036854775807 from é",
        "B is 1,-2 from A",
        "B is +x,-2 from A",
        "B is +1é,-2 from A",
        "B is +9223372036854775808,-2 from A",
    ];
    let least = i64::MIN;
    let positions = json!([
        {"name": "B", "dx": 0, "dy": least, "base": "A"},
        {"name": "a b", "dx": 1, "dy": 2, "base": "c"},
    ]);
    let packaged = Packaged::new();
    let program = Program {
        source: concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/examples/text-format-roundtrips.tes"
        )
        .into(),
        stock: false,
        ..packaged.program("formats", "")
    };
    let input = json!([reports, lines, positions]).to_string();
    let runs = packaged.compare(&program, &[("", &input)]);
    let printed = text(&runs[0].stdout);
    for expected in [
        "integerOverflow",
        "ExpectedCount(0)",
        "dy: 9223372036854775807",
    ] {
        assert!(printed.contains(expected), "{expected}: {printed}");
    }
}
