//! Every example, signature and refusal in WRITING.md is run here.
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

const GUIDE: &str = include_str!("../WRITING.md");

/// Run `tessera ARGS` in `dir`. Returns the status, and both outputs together.
fn tessera(dir: &Path, args: &[&str], input: &str) -> (bool, String) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .current_dir(dir)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // A program that is refused does not read its input.
    let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
    let output = child.wait_with_output().unwrap();
    let text = [output.stdout, output.stderr].concat();
    (output.status.success(), String::from_utf8(text).unwrap())
}

fn command(name: &str, source: &str) -> (bool, String) {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("p.tes"), source).unwrap();
    let args: &[&str] = match name {
        "check" => &["check", "p.tes", "--no-lean"],
        "test" => &["test", "p.tes"],
        _ => panic!("{name}"),
    };
    tessera(dir.path(), args, "")
}

fn blocks(language: &str) -> Vec<&'static str> {
    GUIDE
        .split(&format!("```{language}\n"))
        .skip(1)
        .map(|rest| rest.split("\n```").next().unwrap())
        .collect()
}

/// `expression ⇒ value` lines become assertions after the rest of the block.
fn with_assertions(block: &str) -> (String, usize) {
    let (mut source, mut tests, mut count) = (String::new(), String::new(), 0);
    for line in block.lines() {
        match line.split_once(" ⇒ ") {
            Some((expression, value)) if !line.starts_with(' ') => {
                count += 1;
                tests += &format!("\ntest \"{count}\"\n  assert ({expression}) = {value}\n");
            }
            _ => source += &format!("{line}\n"),
        }
    }
    (source + &tests, count)
}

#[test]
fn the_guide_stays_short() {
    let size = GUIDE.chars().count();
    assert!(size <= 16_000, "WRITING.md has {size} characters");
}

#[test]
fn every_block_checks_and_gives_the_stated_results() {
    let blocks = blocks("tessera");
    assert_eq!(blocks.len(), 7);
    let mut results = 0;
    for block in blocks {
        let (source, count) = with_assertions(block);
        results += count;
        let (ok, output) = command("check", &source);
        assert!(ok, "{output}\n{source}");
        let (ok, output) = command("test", &source);
        assert!(ok && !output.contains("0 passed"), "{output}\n{source}");
    }
    assert_eq!(results, 20);
}

#[test]
fn the_complete_program_prints_the_stated_report() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("p.tes"), blocks("tessera")[0]).unwrap();
    let start = GUIDE.find("For the lines `").unwrap();
    let sentence = &GUIDE[start..start + GUIDE[start..].find("it returns").unwrap()];
    let lines: Vec<_> = sentence.split('`').skip(1).step_by(2).collect();
    assert_eq!(lines.len(), 4);
    let input = serde_json::to_string(&[lines.join("\n") + "\n"]).unwrap();
    let (ok, output) = tessera(dir.path(), &["run", "p.tes", "-"], &input);
    let report = blocks("text")[0].replace('\n', "\\n");
    assert!(ok);
    assert_eq!(output.trim(), format!("⟨result: \"{report}\"⟩"));
}

#[test]
fn the_complete_program_takes_text_and_passes_its_examples() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("p.tes"), blocks("tessera")[0]).unwrap();
    let input = "owl forest 2\nheron marsh 4\nheron lake 11\nowl desert 1\n";
    let (ok, output) = tessera(dir.path(), &["run", "p.tes", "--text"], input);
    assert!(ok);
    assert_eq!(output, blocks("text")[0]);
    let cases = blocks("json");
    assert_eq!(cases.len(), 1);
    fs::write(dir.path().join("cases.json"), cases[0]).unwrap();
    let args = ["test", "p.tes", "--examples", "cases.json"];
    let (ok, output) = tessera(dir.path(), &args, "");
    // A busy machine may stop before all 1,000 variations.
    assert!(ok, "{output}");
    assert!(output.starts_with("examples of main: 1 passed; 0 failed; properties on "));
    assert!(
        output.ends_with(": 2 passed; 0 failed; test blocks not run: 2\n"),
        "{output}"
    );
}

#[test]
fn a_program_can_print_and_import_an_older_version() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("p.tes"),
        "use std.io as io\n\nmain(s: String) → Unit ←\n  report ← f\"<{s}>\"\n  io.printOrFail(report)\n",
    )
    .unwrap();
    let (ok, output) = tessera(
        dir.path(),
        &["run", "p.tes", "-", "--stdout"],
        r#"["a\nb"]"#,
    );
    assert!(ok && output.starts_with("<a\nb>\n"), "{output}");
    fs::write(
        dir.path().join("old.tes"),
        "pub main(n: Int) → Int ← n × 2\n",
    )
    .unwrap();
    fs::write(
        dir.path().join("new.tes"),
        "use old (main as before)\n\nmain(n: Int) → Int ← n + n\n\nproperty \"same\"\n  for n: Int\n    requires -9 < n < 99\n    assert before(n) = main(n)\n",
    )
    .unwrap();
    let (ok, output) = tessera(dir.path(), &["test", "new.tes"], "");
    assert!(ok && output.contains("1 passed"), "{output}");
}

struct Entry {
    module: String,
    name: String,
    /// The part from `(` to the result type.
    parameters: String,
    result: String,
    example: Option<(String, String)>,
}

/// The lines of the library blocks. Each names its module, or the text above it does.
fn library() -> Vec<Entry> {
    let mut entries = vec![];
    for (block, module) in blocks("text")[1..].iter().zip(["", "text", "seq", "?"]) {
        for line in block.lines() {
            let (signature, comment) = match line.split_once('#') {
                Some((signature, comment)) => (signature, Some(comment)),
                None => (line, None),
            };
            let open = signature.find('(').unwrap();
            let (parameters, result) = signature[open..].rsplit_once(") → ").unwrap();
            let (module, name) = signature[..open]
                .split_once('.')
                .unwrap_or((module, &signature[..open]));
            let example = comment
                .and_then(|c| c.split_once(" ⇒ "))
                .map(|(left, right)| (left.trim().to_string(), right.trim().to_string()));
            entries.push(Entry {
                module: module.into(),
                name: name.into(),
                parameters: format!("{parameters})"),
                result: result.trim().into(),
                example,
            });
        }
    }
    entries
}

/// Put concrete types in place of `a`, `b`, `e` and `k`, but not of parameter names.
fn concrete(types: &str) -> String {
    let words: Vec<_> = types
        .split_inclusive(|c: char| !c.is_alphanumeric())
        .collect();
    let mut out = String::new();
    for word in words {
        let name = word.trim_end_matches(|c: char| !c.is_alphanumeric());
        let rest = &word[name.len()..];
        out += match name {
            "a" if rest != ":" => "String",
            "b" if rest != ":" => "Bool",
            "e" if rest != ":" => "Rune",
            "k" if rest != ":" => "Int",
            "Date" => "dateM.Date",
            "NumberError" => "textM.NumberError",
            _ => name,
        };
        out += rest;
    }
    out
}

fn arguments(parameters: &str) -> String {
    let mut names = vec![];
    for piece in parameters[1..].split(": ") {
        let name = piece.rsplit([' ', '(']).next().unwrap();
        names.push(name);
    }
    names.pop();
    names.join(", ")
}

const WRONG: &str = "Map Rune Rune";

/// The names end in `M` because a parameter `text` would hide a module `text`.
const IMPORTS: &str = "use std.collections as collectionsM\nuse std.date as dateM\nuse std.math as mathM\nuse std.option as optionM\nuse std.regex as regexM\nuse std.seq as seqM\nuse std.text as textM\n\n";

fn called(entry: &Entry) -> String {
    if entry.module.is_empty() {
        entry.name.clone()
    } else {
        format!("{}M.{}", entry.module, entry.name)
    }
}

#[test]
fn every_library_function_has_the_stated_signature() {
    let entries = library();
    assert_eq!(entries.len(), 78);
    let program = |wrong: bool, entries: &[Entry]| {
        let mut source = IMPORTS.to_string();
        for (i, entry) in entries.iter().enumerate() {
            let result = if wrong {
                WRONG.into()
            } else {
                concrete(&entry.result)
            };
            source += &format!(
                "probe{i}{} → {result} ← {}({})\n",
                concrete(&entry.parameters),
                called(entry),
                arguments(&entry.parameters)
            );
        }
        // `check` checks a function that takes a record only where it is called.
        for (i, entry) in entries.iter().enumerate() {
            if entry.parameters == "(date: Date)" {
                let result = if wrong { WRONG } else { &entry.result };
                source +=
                    &format!("call{i}() → {result} ← probe{i}(⟨year: 2024 ∥ month: 1 ∥ day: 2⟩)\n");
            }
        }
        source
    };
    let source = program(false, &entries);
    let (ok, output) = command("check", &source);
    assert!(ok, "{output}\n{source}");
    // The check above means something only if a wrong result type is refused.
    for some in entries.chunks(15) {
        let (ok, output) = command("check", &program(true, some));
        assert!(!ok);
        for (i, entry) in some.iter().enumerate() {
            let refused = output.lines().any(|line| {
                line.contains("expected")
                    && (line.contains(&format!(":probe{i}: "))
                        || line.contains(&format!(":call{i}: ")))
            });
            assert!(refused, "{} accepts any result:\n{output}", entry.name);
        }
    }
}

#[test]
fn every_library_example_gives_the_stated_result() {
    let mut source = IMPORTS.to_string();
    let mut count = 0;
    for entry in library() {
        let Some((expression, value)) = &entry.example else {
            continue;
        };
        let start = expression.find(&format!("{}(", entry.name)).unwrap();
        let expression = format!(
            "{}{}",
            called(&entry),
            &expression[start + entry.name.len()..]
        );
        count += 1;
        source += &format!("test \"{count}\"\n  assert {expression} = {value}\n\n");
    }
    let (ok, output) = command("test", &source);
    assert!(
        ok && output.contains(&format!("{count} passed")),
        "{output}\n{source}"
    );
    assert!(count >= 20, "{count}");
}

/// The names that the comments mention as "also".
#[test]
fn the_other_names_exist() {
    let mut source = String::new();
    for (module, names) in [
        (
            "text",
            "removeSuffix, upper, isLetter, isUpper, isLower, isSpace",
        ),
        (
            "seq",
            "any, first, last, drop, takeLast, dropLast, min, minBy",
        ),
        ("math", "min"),
    ] {
        for name in names.split(", ") {
            assert!(GUIDE.contains(name), "{name}");
            source += &format!("use std.{module} ({name} as {module}{name})\n");
        }
    }
    source += "\nmain(n: Int) → Int ← n\n";
    let (ok, output) = command("check", &source);
    assert!(ok, "{output}");
}

/// A cell is a `use` line, definitions, or an expression. `; ` starts a new line,
/// which is indented unless it starts a definition.
fn cell(code: &str) -> String {
    if code.starts_with("use ") {
        return format!("{code}\n\nmain(n: Int) → Int ← quotient(n, 2)\n");
    }
    if !code.contains('←') {
        return format!("test \"cell\"\n  value ← {code}\n  assert value = value\n");
    }
    let mut source = String::new();
    for line in code.split("; ") {
        let top = line.starts_with("type ") || line.starts_with("f(");
        source += &format!("{}{line}\n", if top { "" } else { "  " });
    }
    source + "\ntest \"other\"\n  assert 1 = 1\n"
}

#[test]
fn every_refusal_is_the_stated_one_and_its_fix_works() {
    let rows: Vec<Vec<&str>> = GUIDE
        .lines()
        .skip_while(|line| *line != "|---|---|---|")
        .skip(1)
        .take_while(|line| line.starts_with('|'))
        .map(|line| line.trim_matches('|').split(" | ").map(str::trim).collect())
        .collect();
    assert_eq!(rows.len(), 9);
    for row in rows {
        let [wrong, message, fix] = row[..] else {
            panic!("{row:?}")
        };
        let run = |code: &str| {
            let source = cell(code.trim_matches('`'));
            let name = if source.starts_with("test") {
                "test"
            } else {
                "check"
            };
            (command(name, &source), source)
        };
        let ((ok, output), source) = run(wrong);
        assert!(
            !ok && output.contains(message.trim_matches('`')),
            "{message}\n{output}\n{source}"
        );
        if fix.starts_with('`') {
            let ((ok, output), source) = run(fix);
            assert!(ok, "{output}\n{source}");
        }
    }
}

#[test]
fn the_formatter_adds_the_missing_import() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("p.tes");
    fs::write(&path, "f(n: Int) → Int ← remainder(n, 2)\n").unwrap();
    assert!(tessera(dir.path(), &["fmt", "p.tes"], "").0);
    let source = fs::read_to_string(path).unwrap();
    assert!(source.starts_with("use std.math (remainder)\n"), "{source}");
}

#[test]
fn operators_have_an_ascii_form_and_arrows_do_not() {
    let good = "f(n: Int) → Bool ← map(x ↦ x * 2, [n]) == [n × 2] and n / 2 = n ÷ 2 and n != n + 1 and n <= n and n >= n\n\ntest f\n  5 ⇒ true\n";
    let (ok, output) = command("test", good);
    assert!(ok, "{output}");
    for (arrow, ascii) in [("←", "<-"), ("→", "->"), ("↦", "|->")] {
        let (ok, output) = command("test", &good.replace(arrow, ascii));
        assert!(!ok, "{ascii} is accepted: {output}");
    }
}

#[test]
fn a_parameter_hides_a_module_with_the_same_name() {
    let source = "use std.text as text\n\nf(text: String) → String ← text.trim(text)\n";
    let (ok, output) = command("check", source);
    assert!(!ok && output.contains("unexpected '('"), "{output}");
}
