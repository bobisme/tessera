//! Loops that add to a text or to bytes copy it a few times and not once for
//! each step, and nothing else can tell. These tests count copied bytes.
use super::super::{
    items::{Items, LONG, live},
    runtime::Scalar,
    value_ops,
};
use super::Text;
use crate::modules::{Capability, EffectBindings, EffectGrants, EffectProvider, Project};

struct Pure;
impl EffectProvider for Pure {
    fn supports(&self, _: Capability) -> bool {
        false
    }
}

/// The output or failure of `main`, and how many bytes its appends copied.
fn run(source: &str, input: &str) -> (Result<String, String>, usize) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("main.tes");
    std::fs::write(&file, source).unwrap();
    let linked = Project::load(&file).and_then(|p| p.link_entry(Some("main"), false));
    let linked = linked.unwrap_or_else(|e| panic!("{e}\n{source}"));
    let plan = linked
        .scalar_plan()
        .unwrap_or_else(|e| panic!("{e}\n{source}"));
    let grants = EffectGrants::default();
    let mut pure = Pure;
    let mut bindings = EffectBindings::new(&mut pure, &grants, &grants, &grants);
    live::take_work();
    let output = plan.run(input, false, &mut bindings);
    let [copied, _] = live::take_work();
    let output = output.map(|(output, _)| output);
    (output.map_err(|failure| format!("{failure:?}")), copied)
}

/// The same, where every append copies.
fn run_with_copies(source: &str, input: &str) -> (Result<String, String>, usize) {
    live::always_copy(true);
    let result = run(source, input);
    live::always_copy(false);
    result
}

/// Bytes with the contents of a text.
fn bytes(text: &str) -> Items<u8> {
    text.as_bytes().into()
}

#[test]
fn versions_of_a_text_stay_apart() {
    let start = "é".repeat(LONG);
    let base = Text::from(start.as_str()).followed_by("a").followed_by("b");
    let left = base.followed_by("left");
    let more = left.followed_by("λ");
    let right = base.followed_by("right");
    // Only the newest version grows. The other one is a copy.
    assert_eq!(base.as_ptr(), left.as_ptr());
    assert_eq!(left.as_ptr(), more.as_ptr());
    assert_ne!(base.as_ptr(), right.as_ptr());
    assert_eq!(*base, *format!("{start}ab"));
    assert_eq!(*left, *format!("{start}ableft"));
    assert_eq!(*more, *format!("{start}ableftλ"));
    assert_eq!(*right, *format!("{start}abright"));
    assert_eq!(base.followed_by("").as_ptr(), base.as_ptr());
    // The key of a table is on its own.
    assert_eq!(&*more.shared(), &*more);
    assert_ne!(more.shared().as_ptr(), more.as_ptr());
    let short = Text::from("key");
    assert_eq!(short.shared().as_ptr(), short.as_ptr());
    drop((base, left, right));
    assert_eq!(*more, *format!("{start}ableftλ"));
}

/// Joining does the same whether the first piece is long, has grown or is short.
#[test]
fn joined_pieces_are_those_of_plain_code() {
    let long = "é".repeat(LONG);
    let grown = Text::from(long.as_str()).followed_by("1").followed_by("2");
    let firsts = [
        Text::from(""),
        Text::from("ab"),
        Text::from(long.as_str()),
        grown,
    ];
    let rests: [&[&str]; 5] = [&[], &[""], &["x"], &["λ", "", "y"], &[&long, &long, "z"]];
    for (first, rest) in firsts
        .iter()
        .flat_map(|first| rests.map(|rest| (first, rest)))
    {
        let all: Vec<&str> = [&**first].into_iter().chain(rest.iter().copied()).collect();
        let texts: Vec<_> = [first.clone()]
            .into_iter()
            .chain(rest.iter().map(|&text| text.into()))
            .collect();
        for separator in ["", ", "] {
            let pieces: Vec<_> = texts.iter().cloned().map(Scalar::String).collect();
            let joined = value_ops::join_literal(&pieces, separator);
            assert_eq!(joined, Scalar::String(all.join(separator).into()));
        }
        let parts: Vec<_> = texts
            .iter()
            .map(|text| Scalar::Bytes(text.bytes()))
            .collect();
        let joined = value_ops::concat_bytes(&parts).unwrap();
        assert_eq!(joined, Scalar::Bytes(all.concat().into_bytes().into()));
        assert_eq!(*texts[0], *all[0]);
    }
}

/// Most texts are extended once or never. They get no spare room.
#[test]
fn a_first_append_and_a_fork_have_no_spare_room() {
    let grows = |items: &Items<u8>| items.followed_by(b"x").as_ptr() == items.as_ptr();
    let start = bytes(&"s".repeat(LONG));
    let once = start.followed_by(b"1");
    assert!(!grows(&once), "a copy without room");
    let twice = once.followed_by(b"2");
    assert!(!grows(&start) && !grows(&once));
    let fork = twice.followed_by(b"3");
    assert_eq!(fork.as_ptr(), twice.as_ptr());
    let other = twice.followed_by(b"4");
    assert!(!grows(&other), "a second append to one version");
    assert_eq!((&fork[LONG..], &other[LONG..]), (&b"123"[..], &b"124"[..]));
    // Short ones are plain copies.
    let short = bytes("ab").followed_by(b"c").followed_by(b"d");
    assert!(matches!(short, Items::Exact(_)) && *short == *b"abcd");
}

#[test]
fn appending_copies_a_bounded_number_of_bytes_for_each() {
    let count = if cfg!(miri) { 300 } else { 100_000 };
    let mut text = Text::from("");
    live::take_work();
    for n in 0..count {
        text = text.followed_by(["a", "é", "λλ"][n % 3]);
    }
    let [copied, _] = live::take_work();
    assert_eq!(text.chars().count(), count / 3 * 4 + count % 3);
    assert!(copied < 4 * text.len() + LONG * LONG, "{copied}");
}

#[test]
fn concurrent_appends_to_one_version_stay_apart() {
    for _ in 0..if cfg!(miri) { 3 } else { 1000 } {
        let base = bytes(&"b".repeat(LONG)).followed_by(b"1").followed_by(b"2");
        let barrier = std::sync::Barrier::new(4);
        std::thread::scope(|scope| {
            for worker in 0..4u8 {
                let (mut mine, base, barrier) = (base.clone(), &base, &barrier);
                scope.spawn(move || {
                    barrier.wait();
                    for step in 0..10 {
                        mine = mine.followed_by(&[worker, step]);
                    }
                    let own: Vec<_> = (0..10).flat_map(|step| [worker, step]).collect();
                    assert_eq!(mine[base.len()..], own);
                    assert_eq!(mine[..base.len()], **base);
                });
            }
        });
    }
}

const STATE: &str = r#"use std.collections as c
use std.seq as seq
use std.text as text
type S ← ⟨t: String ∥ b: Bytes ∥ n: Int⟩
type T ← One(Int) | Many(Seq T)
start : S ← ⟨t: "" ∥ b: encodeUtf8("") ∥ n: 0⟩
add(s: S, i: Int) → S ← ⟨s ∥ t: f"{s.t}line {i}\n" ∥ n: s.n + 1⟩
visit(s: S, t: T) → S ← match t
  One(i) → add(s, i)
  Many(ts) → fold(visit, s, ts)
size(s: S) → Int ← length(s.t) + length(s.b)
"#;

/// Each of these adds 8 or more bytes to a text 400 times. A copy for each
/// would copy 600,000 bytes.
#[test]
fn a_growing_text_is_not_copied_for_each_step() {
    let folds = [
        ("text", "\"\"", r#"f"{s}line {i};""#, "length(s)"),
        ("only texts", "\"\"", r#"f"{s}{"abcdefgh"}""#, "length(s)"),
        (
            "joined",
            "\"start\"",
            r#"getOr(text.join(100000, ", ", [s, f"line {i}"]), "")"#,
            "length(s)",
        ),
        ("record", "start", "add(s, i)", "size(s)"),
        (
            "tuple",
            "(\"\", 0)",
            r#"(f"{s.0}line {i};", s.1 + i)"#,
            "length(s.0)",
        ),
        (
            "two texts",
            "(\"\", \"\")",
            r#"(f"{s.0}line {i};", f"{s.1}line {i}.")"#,
            "length(s.0) + length(s.1)",
        ),
        (
            "option",
            "Some(\"\")",
            r#"match s { Some(t) → Some(f"{t}line {i};"); None() → None() }"#,
            "length(getOr(s, \"\"))",
        ),
        (
            "if",
            "\"\"",
            r#"if i < 0 then s else f"{s}line {i};""#,
            "length(s)",
        ),
        (
            "kept if refused",
            "start",
            "\n  next ← add(s, i)\n  if length(next.t) < 0 then s else next",
            "size(s)",
        ),
        ("called helper", "start", "visit(s, One(i))", "size(s)"),
        (
            "loop in a called helper",
            "start",
            "visit(s, Many([One(i), One(i)]))",
            "size(s)",
        ),
        (
            "inner loop",
            "\"\"",
            r#"fold((t, j) ↦ f"{t}line {j};", s, [i, i])"#,
            "length(s)",
        ),
        (
            "in a map",
            "c.mapFromEntries([(0, \"\")])",
            r#"c.mapInsert(0, f"{c.mapGet(0, s)}line {i};", s)"#,
            "length(c.mapGet(0, s))",
        ),
        (
            "in a list",
            "[\"\", \"\"]",
            r#"[f"{s[0]}line {i};", s[1]]"#,
            "length(s[0])",
        ),
        (
            "bytes",
            "encodeUtf8(\"\")",
            r#"seq.append(s, encodeUtf8(f"line {i};"))"#,
            "length(s)",
        ),
        (
            "bytes of a text",
            "\"\"",
            r#"f"{s}{length(encodeUtf8(s))} and more;""#,
            "length(s)",
        ),
        (
            "several bytes",
            "encodeUtf8(\"\")",
            r#"seq.concat([s, encodeUtf8("line"), encodeUtf8(f"{i};;;;")])"#,
            "length(s)",
        ),
    ];
    let mut cases = Vec::new();
    for (name, start, step, size) in folds {
        // A step with its own lines cannot stand inside of a call.
        let step = if step.contains("match") {
            step.replace("{ ", "\n  ")
                .replace("; None", "\n  None")
                .replace(" }", "")
        } else {
            step.to_owned()
        };
        let step = format!("begin() ← {start}\nstep(s, i) ← {step}\n");
        for (kind, main) in [
            ("fold", format!("fold(step, begin(), 0..<n)")),
            ("scan", format!("scan(step, begin(), 0..<n)[n - 1]")),
        ] {
            cases.push((
                format!("{name}, {kind}"),
                format!("{STATE}{step}size2(s) ← {size}\nmain(n: Int) → Int ← size2({main})\n"),
            ));
        }
    }
    cases.extend([
        ("tryFold", "main(n: Int) → Int ←\n  match tryFold((s, i) ↦ if s.n < 0 then Err(s) else Ok(add(s, i)), start, 0..<n)\n    Ok(s) → size(s)\n    Err(s) → s.n\n"),
        ("question mark", "checked(s: S, i: Int) → Result S String ← if i < 0 then Err(\"negative\") else Ok(add(s, i))\nstep(s: S, i: Int) → Result S String ←\n  t ← checked(s, i)?\n  Ok(⟨t ∥ n: 1⟩)\nmain(n: Int) → Int ←\n  match tryFold(step, start, 0..<n)\n    Ok(s) → size(s)\n    Err(_) → 0\n"),
        ("foldWhile", "main(n: Int) → Int ← size(foldWhile((s, i) ↦ if s.n < 0 then Stop(s) else Continue(add(s, i)), start, 0..<n))\n"),
        ("iterate", "main(n: Int) → Int ← size(iterate(s ↦ add(s, s.n), n, start))\n"),
    ].map(|(name, main)| (name.to_owned(), format!("{STATE}{main}"))));
    for (name, source) in cases {
        let (output, copied) = run(&source, "[400]");
        let (expected, whole) = run_with_copies(&source, "[400]");
        assert_eq!(output, expected, "{name}");
        assert!(output.is_ok(), "{name}: {output:?}");
        assert!(whole > 600_000, "{name}: {whole}");
        assert!(
            copied < 40_000,
            "{name}: {copied} bytes, {whole} with copies"
        );
    }
}

/// Whatever still holds an older text sees that text.
#[test]
fn an_older_text_stays_as_it_is() {
    let long = "x".repeat(LONG);
    for (name, body, expected) in [
        (
            "read after",
            "  t ← f\"{s}1\"\n  [s, t, s]",
            ["", "1", ""].as_slice(),
        ),
        (
            "two from one",
            "  a ← f\"{s}1\"\n  b ← f\"{s}2\"\n  [a, b, s]",
            &["1", "2", ""],
        ),
        (
            "captured",
            "  old ← _ ↦ s\n  t ← f\"{s}1\"\n  [t, ..map(old, [0])]",
            &["1", ""],
        ),
        (
            "in a list",
            "  all ← [s, f\"{s}1\", s]\n  [..all, f\"{all[1]}2\", f\"{all[1]}3\"]",
            &["", "1", "", "12", "13"],
        ),
        (
            "twice in itself",
            "  t ← f\"{s}{s}\"\n  [f\"{t}1\", t, s]",
            &["+1", "+", ""],
        ),
        (
            "every step",
            "  scan((t, i) ↦ f\"{t}{i}\", s, [1, 2, 3])",
            &["1", "12", "123"],
        ),
        (
            "a key",
            "  m ← mapInsert(s, 1, mapFromEntries([(\"k\", 0)]))\n  t ← f\"{s}1\"\n  slice(1, 3, map(e ↦ e.0, mapEntries(mapInsert(t, 2, m))))",
            &["", "1"],
        ),
        (
            "cut",
            "  t ← f\"{s}12\"\n  u ← slice(0, length(t) - 1, t)\n  [f\"{u}3\", t, u]",
            &["13", "12", "1"],
        ),
    ] {
        // The state has grown before, so there is room behind it.
        let source = format!(
            "use std.collections as c\nchange(s: String) → Seq String ←\n{body}\n\
             main(s: String) → Seq (Seq String) ← map(change, scan((t, i) ↦ f\"{{t}}{{i}}\", s, [7, 8, 9]))\n"
        );
        let (output, _) = run(&source, &format!("[{long:?}]"));
        let list = |state: &str| {
            let state = format!("{long}{state}");
            let text = |end: &&str| format!("{:?}", format!("{state}{}", end.replace('+', &state)));
            format!(
                "[{}]",
                expected.iter().map(text).collect::<Vec<_>>().join(", ")
            )
        };
        let expected = ["7", "78", "789"].map(list).join(", ");
        assert_eq!(
            output.as_deref(),
            Ok(&*format!("⟨result: [{expected}]⟩")),
            "{name}"
        );
    }
}

/// A small generator of folds over texts and bytes that keep, return, cut and
/// extend older versions.
struct Rng(u64);

impl Rng {
    fn below(&mut self, limit: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 33) as usize % limit
    }

    fn pick(&mut self, from: &[String]) -> String {
        from[self.below(from.len())].clone()
    }

    fn text(&mut self, texts: &[String], depth: u32) -> String {
        let old = self.pick(texts);
        if depth == 0 {
            return old;
        }
        let inner = self.text(texts, depth - 1);
        match self.below(13) {
            0..=2 => format!("f\"{{{inner}}}{{x}}é\""),
            3 => format!("f\"{{{old}}}{{{inner}}}\""),
            4 => format!("f\"<{{{inner}}}>\""),
            5 => format!("joinWith(\"λ\", [{inner}, f\"{{x}}\", {old}])"),
            6 => format!("(if x > 2 then {inner} else {old})"),
            7 => format!("fold((t, y) ↦ f\"{{t}}{{y}},\", {inner}, [x, 5])"),
            8 => format!("cut({inner}, x)"),
            9 => format!("getOr(decodeUtf8(encodeUtf8({inner})), \"\")"),
            10 => format!("grow({inner}, {old}, x)"),
            11 => format!("held({inner}, x)"),
            _ => format!("f\"{{{inner}}}\""),
        }
    }

    fn bytes(&mut self, texts: &[String], bytes: &[String], depth: u32) -> String {
        let old = self.pick(bytes);
        if depth == 0 {
            return old;
        }
        let inner = self.bytes(texts, bytes, depth - 1);
        match self.below(6) {
            0 | 1 => format!("append({inner}, encodeUtf8(f\"{{x}};\"))"),
            2 => format!("append({inner}, {old})"),
            3 => format!("concat([{inner}, encodeUtf8(\"ab\"), encodeUtf8(f\"{{x}}\")])"),
            4 => format!("encodeUtf8({})", self.text(texts, 1)),
            _ => format!("(if x > 3 then {inner} else {old})"),
        }
    }

    fn program(&mut self) -> String {
        let mut texts = ["s.a", "s.b", "base"].map(String::from).to_vec();
        let mut bytes = ["s.c"].map(String::from).to_vec();
        let mut body = String::new();
        for i in 0..1 + self.below(4) {
            if self.below(3) == 0 {
                body += &format!("  c{i} ← {}\n", self.bytes(&texts, &bytes, 2));
                bytes.push(format!("c{i}"));
            } else {
                body += &format!("  t{i} ← {}\n", self.text(&texts, 2));
                texts.push(format!("t{i}"));
            }
        }
        let state = format!(
            "⟨a: {} ∥ b: {} ∥ c: {} ∥ kept: {}⟩",
            self.text(&texts, 1),
            self.pick(&texts),
            self.bytes(&texts, &bytes, 1),
            if self.below(2) == 0 {
                "s.kept".into()
            } else {
                format!("[..s.kept, {}]", self.pick(&texts))
            },
        );
        // Texts can double in each step, so a long state starts again.
        let state = format!(
            "if length(s.a) + length(s.b) + length(s.c) > 4000 then ⟨first ∥ kept: s.kept⟩ else {state}"
        );
        let (result, last, run, output) = match self.below(3) {
            0 => (
                "S",
                state,
                "fold((s, x) ↦ step(s, x, base, first), first, xs)",
                "S",
            ),
            1 => (
                "S",
                state,
                "scan((s, x) ↦ step(s, x, base, first), first, xs)",
                "Seq S",
            ),
            _ => (
                "Result S S",
                format!(
                    "if x = 6 then Err(⟨s ∥ b: {}⟩) else Ok({state})",
                    self.pick(&texts)
                ),
                "tryFold((s, x) ↦ step(s, x, base, first), first, xs)",
                "Result S S",
            ),
        };
        format!(
            "use std.text (joinWith)
use std.seq (append, concat)
type S ← ⟨a: String ∥ b: String ∥ c: Bytes ∥ kept: Seq String⟩
cut(t: String, n: Int) → String ← if length(t) > n + 2 then slice(0, length(t) - n - 1, t) else t
grow(t: String, old: String, n: Int) → String ←
  next ← f\"{{t}}{{n}}\"
  if length(next) > 100 and n > 1 then f\"{{old}}|{{n}}\" else next
held(t: String, n: Int) → String ←
  all ← [t, f\"{{t}}{{n}}\", f\"{{t}}.\"]
  f\"{{all[1]}}{{length(all[2])}}\"
step(s: S, x: Int, base: String, first: S) → {result} ←
{body}  {last}
main(base, xs) : String × Seq Int → {output} ←
  first ← ⟨a: base ∥ b: f\"{{base}}b\" ∥ c: encodeUtf8(base) ∥ kept: []⟩
  {run}
"
        )
    }
}

fn compare(seeds: std::ops::Range<u64>) {
    let (mut saved, mut failures, mut runs) = (0, 0, 0);
    let programs = seeds.end - seeds.start;
    for seed in seeds {
        let mut rng = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15));
        let source = rng.program();
        for _ in 0..3 {
            let base = "aé".repeat(rng.below(50));
            let xs: Vec<_> = (0..rng.below(12)).map(|_| rng.below(7)).collect();
            let input = serde_json::to_string(&(base, xs)).unwrap();
            let (output, copied) = run(&source, &input);
            let (expected, whole) = run_with_copies(&source, &input);
            assert_eq!(output, expected, "{source}{input}");
            assert!(copied <= whole);
            runs += 1;
            saved += usize::from(copied < whole);
            failures += usize::from(output.is_err_and(|e| !e.is_empty()));
        }
    }
    println!("{programs} programs, {runs} runs, {saved} saved copies, {failures} failures");
    // Guard against passing only because nothing grew.
    assert!(saved as u64 > programs / 2, "{saved} of {runs}");
}

macro_rules! random_folds {
    ($($name:ident: $seeds:expr),* $(,)?) => {
        $(#[test] fn $name() { compare($seeds) })*
    };
}

random_folds! {
    random_folds_0: 0..15,
    random_folds_1: 15..30,
    random_folds_2: 30..45,
    random_folds_3: 45..60,
}

#[test]
#[ignore = "longer run of the same comparison"]
fn many_random_folds_do_not_change() {
    compare(1_000..2_000);
}
