//! `std.regex` in packaged native programs (bn-yz57o).
#![cfg(all(
    feature = "native-cranelift",
    target_os = "linux",
    target_env = "gnu",
    target_arch = "x86_64"
))]

#[path = "std_regex/cases.rs"]
mod cases;
#[path = "support/packaged.rs"]
mod packaged;

use packaged::{Packaged, Program, backends, call, each, text};
use serde_json::{Value, json};
use std::{
    os::unix::process::ExitStatusExt,
    process::{Command, Output},
};

const MATCHES: &str = include_str!("fixtures/regex-1.13.2/matches.tes");

/// The Rust backend refuses regular expressions.
fn searching<'a>(packaged: &Packaged, name: &'a str, source: &str) -> Program<'a> {
    let mut program = packaged.program(name, source);
    program.stock = false;
    program
}

/// The nesting that takes the most stack to compile, and a text that it matches.
fn deepest() -> (String, String) {
    let pattern = format!("^{}é{}$", "(?:x|".repeat(62), "y)?".repeat(62));
    (pattern, format!("é{}", "y".repeat(62)))
}

#[test]
fn agrees_with_the_cases_of_the_crate() {
    let packaged = Packaged::new();
    let program = searching(&packaged, "matches", MATCHES);
    let cases = cases::read();
    let refused = cases.refused.iter().map(|it| one("a", it)).collect();
    let run = finds_and_refuses(&packaged, &program, &cases.input(), refused);
    let shown = text(&run.stdout).trim_end();
    let shown = shown.strip_prefix("⟨result: \"").unwrap();
    cases.check(&cases::unescaped(shown.strip_suffix("\"⟩").unwrap()));
}

/// The input of `matches.tes` for one text and pattern.
fn one(text: &str, pattern: &str) -> String {
    json!([[[text, pattern]], []]).to_string()
}

/// The first input has only valid patterns, and each of the others has none.
/// Returns the first run. All output was compared.
fn finds_and_refuses(
    packaged: &Packaged,
    program: &Program<'_>,
    good: &str,
    bad: Vec<String>,
) -> Output {
    let inputs = [good].into_iter().chain(bad.iter().map(String::as_str));
    let inputs: Vec<_> = inputs.map(|input| ("", input)).collect();
    let mut runs = packaged.compare(program, &inputs).into_iter();
    let found = runs.next().unwrap();
    assert!(found.status.success(), "{found:?}");
    for run in runs {
        let record = packaged::diagnostic(&run);
        assert_eq!(record["class"], "precondition", "{record}");
        assert_eq!(record["operation"], "regexSpans", "{record}");
        let message = record["message"].as_str().unwrap();
        assert!(message.starts_with("invalid regular expression \""));
    }
    found
}

#[test]
fn a_bad_pattern_has_the_same_message() {
    let packaged = Packaged::new();
    let program = searching(&packaged, "bad", MATCHES);
    let patterns = [
        "a(b".to_owned(),
        "[".into(),
        "*".into(),
        "a{2,1}".into(),
        r"\p{Nothing}".into(),
        r"(a)\1".into(),
        "(?=a)".into(),
        "é\n\t\"\\\u{7}\u{200b}(".into(),
        "(?P<a>x)(?P<a>y)".into(),
        r"(?-u:\xff)".into(),
        "((a{100}){100}){100}".into(),
        "(".repeat(251) + &")".repeat(251),
        "é".repeat(100_000) + "(",
    ];
    let bad = patterns.iter().map(|it| one("ab", it)).collect();
    finds_and_refuses(&packaged, &program, &one("ab", "b"), bad);
}

/// A small generator with a fixed seed.
struct Random(u64);

impl Random {
    fn below(&mut self, end: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 20) as usize % end
    }

    fn of<'a>(&mut self, items: &[&'a str]) -> &'a str {
        items[self.below(items.len())]
    }

    fn pattern(&mut self, depth: usize) -> String {
        // Separated by "¦".
        const ATOMS: &str = r"a¦b¦é¦ß¦😀¦ ¦.¦\w¦\d¦\s¦\W¦[ab]¦[^a]¦[a-zé]¦\b¦\B¦^¦$¦¦\p{L}¦(?-u:\w)¦\n¦(?i:SS|É)¦[\w&&[^b]]¦(?s:.)¦ab";
        if depth == 0 || self.below(4) == 0 {
            let atoms: Vec<_> = ATOMS.split('¦').collect();
            return self.of(&atoms).into();
        }
        let inner = self.pattern(depth - 1);
        match self.below(6) {
            0 => format!("({inner})"),
            1 => format!("(?:{inner})"),
            2 => format!("{inner}|{}", self.pattern(depth - 1)),
            3 => {
                let count = self.of(&["*", "+", "?", "*?", "+?", "??", "{2}", "{0,2}", "{1,}?"]);
                format!("(?:{inner}){count}")
            }
            _ => format!("{inner}{}", self.pattern(depth - 1)),
        }
    }

    fn text(&mut self) -> String {
        const PARTS: &[&str] = &[
            "a", "b", "ab", "é", "É", "ß", "ss", "😀", " ", "\n", "1", "٣", "_", "aaa", "e\u{301}",
        ];
        (0..self.below(12)).map(|_| self.of(PARTS)).collect()
    }
}

#[test]
fn random_patterns_find_the_same() {
    let packaged = Packaged::new();
    let program = searching(&packaged, "random", MATCHES);
    let mut random = Random(0x5eed_7e55_e7a1);
    let (mut good, mut bad) = (vec![], vec![]);
    while good.len() < 3000 {
        let mut pattern = random.pattern(4);
        if random.below(40) == 0 {
            // Often no pattern any more.
            let at = random.below(pattern.chars().count() + 1);
            let mut left = pattern.chars();
            let start: String = left.by_ref().take(at).collect();
            pattern = start + random.of(&["(", ")", "[", "*", "{", r"\"]) + left.as_str();
        }
        let text = random.text();
        match regex::Regex::new(&pattern) {
            Ok(_) => good.push(json!([text, pattern])),
            Err(_) => bad.push(one(&text, &pattern)),
        }
    }
    assert!(bad.len() > 20, "{}", bad.len());
    let halves = good.split_at(good.len() / 2);
    let input = json!([halves.0, halves.1]).to_string();
    bad.truncate(20);
    finds_and_refuses(&packaged, &program, &input, bad);
}

/// Every function of the module, with matches in records, lists and callbacks.
#[test]
fn the_whole_module_builds() {
    const SOURCE: &str = r#"use std.regex as r

type Line ← ⟨name: String ∥ found: Option r.Match ∥ parts: Seq String⟩

line(pattern: String, text: String) → Line ←
  ⟨name: r.replace(text, pattern, "$1") ∥ found: r.find(text, pattern) ∥ parts: r.split(text, pattern)⟩

vowel() ← "[aeiou]"

main(texts: Seq String, pattern: String) → (Seq Line, Seq String, Seq Bool, Int, String) ←
  lines ← map(text ↦ line(pattern, text), texts)
  turned ← map(text ↦ r.replaceWith(text, r"(\w)(\w)", m ↦ f"{r.group(m, 2)}{r.group(m, 1)}{m.start}"), texts)
  literal ← map(text ↦ r.matches(f"<{text}>", f"^<{r.escape(text)}>$"), texts)
  many ← fold((n, text) ↦ n + length(r.findAll(text, vowel())), 0, texts)
  last ← fold((last, text) ↦ if r.matches(text, pattern) then text else last, "none", texts)
  (lines, turned, literal, many, last)
"#;
    let packaged = Packaged::new();
    let program = searching(&packaged, "module", SOURCE);
    let inputs = [
        r#"[["a.b*c","","[x]\\^$","née 12, ok"],"[a-z]"]"#,
        r#"[["one two","two"],"(o)|(t)"]"#,
        r#"[[],"("]"#,
        r#"[["",""],""]"#,
        r#"[["fine","fine"],"("]"#,
    ];
    let runs = packaged.compare(&program, &inputs.map(|input| ("", input)));
    let good: Vec<_> = runs.iter().map(|run| run.status.success()).collect();
    // Without a text, nobody looks at the pattern.
    assert_eq!(good, [true, true, true, true, false]);
}

/// More patterns than are kept, and again after they were forgotten.
#[test]
fn many_patterns_are_compiled_again() {
    const SOURCE: &str = "use std.math (modulo)
use std.regex (findAll)
use std.seq (range)
main(n: Int, s: String) → Seq Int ←
  map(i ↦ length(findAll(s, f\"{modulo(i, 100)}|{modulo(i, 7)}\")), range(0, n))\n";
    let packaged = Packaged::new();
    let program = searching(&packaged, "many", SOURCE);
    let runs = packaged.compare(&program, &[("", r#"[450,"1 22 63 64 65 99 7 0 5"]"#)]);
    assert!(runs[0].status.success(), "{runs:?}");
}

/// Compiling needs more stack than a task may have left, or a recursive function
/// at its deepest call. Between two searches, other tasks run.
#[test]
fn tasks_and_recursion_compile_any_pattern() {
    let packaged = Packaged::new();
    let (pattern, matching) = deepest();
    let tasks = "use std.io (printOrFail)
use std.regex (matches, replace)
use std.task as task
part(p, ts, name, unit) ←
  printOrFail(f\"{name} {map(t ↦ matches(t, p), ts)}\")
  _ ← task.yield()
  printOrFail(f\"{name} {map(t ↦ matches(t, f\"{p}|{name}\"), ts)}\")
work(p, ts, unit) ←
  _ ← task.spawn(part(p, ts, \"a\"), [\"io.stdout\"])
  _ ← task.spawn(part(p, ts, \"b\"), [\"io.stdout\"])
  replace(\"a-b\", \"-\", \"+\")
main(p: String, ts: Seq String) → String ← task.scope(work(p, ts))\n";
    let mut program = searching(&packaged, "tasks", tasks);
    program.effects = true;
    let good = json!([pattern, [matching, "é", "a", "x"]]).to_string();
    let bad = json!([pattern.clone() + ")", ["a"]]).to_string();
    let runs = packaged.compare(&program, &[("", &good), ("", &bad)]);
    let shown = text(&runs[0].stdout);
    assert!(shown.contains("a [true, false, false, true]"), "{runs:?}");
    assert!(!runs[1].status.success(), "{runs:?}");

    // The first search has to leave the stack for recursion again: a task has too
    // little for so many calls. `p` is new at the last one.
    let deep = "use std.regex (matches)
use std.seq (range)
use std.task as task
walk(ns: Seq Int, t: String, p: String) → Bool ← match ns
  [] → matches(t, p)
  [n, ..rest] → if matches(\"b\", \"^a\") then false else walk(rest, t, p)
work(n, t, p, unit) ←
  one ← task.spawn(unit ↦ matches(\"b\", \"^b\") and walk(range(0, n), t, p), [])
  task.join(one)
main(n: Int, t: String, p: String) → Option Bool ← task.scope(work(n, t, p))\n";
    let mut program = searching(&packaged, "deep", deep);
    program.flags = &["--native-tasks"];
    let input = json!([9990, matching, pattern]).to_string();
    let runs = packaged.compare(&program, &[("", &input)]);
    assert_eq!(text(&runs[0].stdout), "⟨result: Some(true)⟩\n", "{runs:?}");
}

/// What was printed before a bad pattern stays, and nothing after it runs.
#[test]
fn a_bad_pattern_fails_where_it_is_used() {
    const SOURCE: &str = "use std.io (printOrFail)
use std.regex (matches)
main(ps: Seq String) → Int ←
  printOrFail(f\"{length(ps)} patterns\")
  first ← matches(\"abc\", ps[0])
  printOrFail(f\"first {first}\")
  second ← matches(\"abc\", ps[1])
  printOrFail(f\"second {second}\")
  1\n";
    let packaged = Packaged::new();
    let mut program = searching(&packaged, "order", SOURCE);
    program.effects = true;
    let inputs = [r#"[["b","("]]"#, r#"[["(","b"]]"#, r#"[["b","c"]]"#];
    let runs = packaged.compare(&program, &inputs.map(|input| ("", input)));
    let lines: Vec<_> = runs
        .iter()
        .map(|run| text(&run.stdout).lines().count())
        .collect();
    assert_eq!(lines, [2, 1, 4], "{runs:?}");
}

/// The rows of a result can be refused, and the stack for compiling. Then the
/// program says so. What the crate itself needs ends the process, as in `run`.
#[test]
fn refused_memory_is_reported() {
    const SOURCE: &str = "use std.io (printOrFail)
use std.regex (findAll)
main(s: String, p: String) → Int ←
  before ← length(findAll(s, p))
  printOrFail(\"armed\")
  length(findAll(s, p)) - before\n";
    let packaged = Packaged::new();
    let library = packaged.preload("refuse", include_str!("support/refuse.c"));
    let mut program = searching(&packaged, "refused", SOURCE);
    program.effects = true;
    let known = json!(["ab".repeat(40), "(a)(b)?"]).to_string();
    for backend in backends() {
        let (built, binary) = packaged.build(&program, backend);
        assert!(built.status.success(), "{backend}: {built:?}");
        let mut seen = [0; 3];
        // One allocation for each match and more, and few of them for the rows.
        for refused in (0..80).chain([1000, 100_000]) {
            let mut command = Command::new(&binary);
            command.arg("--stdout").env("LD_PRELOAD", &library);
            command.env("REFUSE", refused.to_string());
            let output = call(&mut command, &known);
            let (shown, error) = (text(&output.stdout), text(&output.stderr));
            let at = format!("{backend} {refused}: {output:?}");
            let kind = match output.status.code() {
                Some(0) => {
                    assert_eq!(shown, "armed\n⟨result: 0⟩\n", "{at}");
                    0
                }
                Some(1) => {
                    assert!(error.contains("allocator refused"), "{at}");
                    1
                }
                _ => {
                    assert_eq!(output.status.signal(), Some(libc::SIGABRT), "{at}");
                    assert!(error.contains("memory allocation of"), "{at}");
                    2
                }
            };
            seen[kind] += 1;
        }
        println!("{backend}: finished, reported, ended: {seen:?}");
        assert!(seen[0] > 0 && seen[1] > 0, "{backend}: {seen:?}");

        let mut command = Command::new("sh");
        let limits = "ulimit -v 200000 && exec \"$0\" --stdout";
        command.args(["-c", limits]).arg(&binary);
        let output = call(&mut command, r#"["a","a"]"#);
        let error = text(&output.stderr);
        assert_eq!(output.status.code(), Some(1), "{backend}: {output:?}");
        assert!(error.contains("allocator refused"), "{output:?}");
    }
}

/// One launcher serves all programs with regular expressions.
#[test]
fn such_programs_have_a_launcher_of_their_own() {
    const SEARCH: &str = "use std.regex (matches)\n";
    let packaged = Packaged::new();
    let programs = [
        (
            "plain",
            "main(s: String) → Int ← length(s)\n",
            "native-launcher-v1",
            None,
        ),
        (
            "pure",
            "main(s: String) → Bool ← matches(s, \"a\")\n",
            "native-regex-v1",
            None,
        ),
        (
            "printing",
            "use std.io (printOrFail)\nmain(s: String) → Unit ← printOrFail(f\"{matches(s, \"a\")}\")\n",
            "native-regex-v1",
            Some(json!(["io.stdout"])),
        ),
        (
            "asking",
            "use std.http (get)
main(url: String) → Bool
  effects
    net.connect
    net.resolve
  ← matches(url, \"^http:\") and isOk(get(url, 10))\n",
            "native-regex-v1",
            Some(json!(["net.connect", "net.resolve"])),
        ),
    ];
    each(&programs, |(name, body, launcher, effects)| {
        let source = if *name == "plain" {
            (*body).to_owned()
        } else {
            format!("{SEARCH}{body}")
        };
        let mut program = searching(&packaged, name, &source);
        program.effects = effects.is_some();
        program.flags = &["--dependency-inventory"];
        for backend in backends() {
            let (built, _) = packaged.build(&program, backend);
            assert!(built.status.success(), "{name} {backend}: {built:?}");
            let inventory: Value = serde_json::from_slice(&built.stdout).unwrap();
            assert_eq!(inventory["launcher"], *launcher, "{name}");
            assert_eq!(inventory.get("host_effects"), effects.as_ref(), "{name}");
        }
    });
}

/// The rows of a result grow.
#[test]
fn a_large_result_is_whole() {
    const SOURCE: &str = "use std.regex (findAll, replace, group)
main(s: String, n: Int) → (Int, Int, Int, String) ←
  t ← replace(s, \"x\", \"ab1 \")
  found ← findAll(t, r\"([a-z]+)(\\d)?\")
  (length(t), length(found), fold((a, m) ↦ a + m.end, 0, found), group(found[n], 2))\n";
    let packaged = Packaged::new();
    let program = searching(&packaged, "large", SOURCE);
    let input = json!(["x".repeat(20_000), 19_999]).to_string();
    let runs = packaged.compare(&program, &[("", &input)]);
    // The match with number i ends at 4 i + 3.
    let shown = "⟨result: (80000, 20000, 800020000, \"1\")⟩\n";
    assert_eq!(text(&runs[0].stdout), shown);
}
