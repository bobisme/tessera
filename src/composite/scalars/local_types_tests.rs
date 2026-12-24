//! A correct type inside a body changes nothing but what is checked.
use super::{embedded, files, program, ssa};
use crate::{modules::Project, source};
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

/// The program with the inferred type at each name that a body binds, and how
/// many types it got.
fn typed(path: &Path, text: &str) -> Option<(String, usize)> {
    let linked = Project::load(path).ok()?.link().ok()?;
    let bindings = linked.bindings().ok()?;
    let mut lines: Vec<_> = text.split('\n').map(str::to_owned).collect();
    let mut done = BTreeSet::new();
    for (name, line, ty) in bindings {
        let Some((file, line)) = linked.origin(line) else {
            continue;
        };
        let signature = source::scan(&ty).tokens.iter().any(|token| {
            ty[token.span.clone()].starts_with(char::is_lowercase)
                && !ty[token.span.end..].starts_with(':')
        });
        if file != path || signature || ty.contains(" | ") || ty.contains("Never") {
            continue;
        }
        let content = &mut lines[line - 1];
        let rest = content.trim_start();
        let start = content.len() - rest.len();
        let binds = rest
            .strip_prefix(&name)
            .is_some_and(|rest| rest.trim_start().starts_with('←'));
        if start > 0 && binds && done.insert(line) {
            content.insert_str(start + name.len(), &format!(" : {ty}"));
        }
    }
    Some((lines.join("\n"), done.len()))
}

/// Native code without the columns of what it comes from.
fn without_columns(dump: &str) -> String {
    let mut out = String::new();
    for word in dump.split_inclusive(' ') {
        let span = word.rsplit_once(':').filter(|(_, span)| {
            let span = span.trim_end();
            span.contains("..") && span.chars().all(|c| c.is_ascii_digit() || c == '.')
        });
        out.push_str(span.map_or(word, |(place, _)| place));
    }
    out
}

fn compare(name: &str, text: &str) -> usize {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let path = root.join("main.tes");
    fs::write(&path, text).unwrap();
    let Some((other, types)) = typed(&path, text).filter(|(_, types)| *types > 0) else {
        return 0;
    };
    let Some(plain) = ssa(&path, &root) else {
        return 0;
    };
    fs::write(&path, &other).unwrap();
    let found = ssa(&path, &root).unwrap_or_else(|| {
        let why = Project::load(&path)
            .and_then(|project| project.link()?.describe_types().map_err(|e| e.message));
        panic!("{name} is refused with types: {why:?}\n{other}")
    });
    let lines = |dump: &str| {
        dump.lines()
            .map(without_columns)
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert_eq!(lines(&plain), lines(&found), "{name}:\n{other}");
    types
}

fn compare_embedded(directory: &str, part: usize, parts: usize) -> usize {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut sources = vec![];
    files(&root.join(directory), "rs", &mut sources);
    let mut programs = BTreeSet::new();
    // The name of the checkout does not count.
    let native = |path: &&PathBuf| {
        let inside = path.strip_prefix(root).unwrap();
        inside.to_string_lossy().contains("native")
    };
    for path in sources.iter().filter(native) {
        for text in embedded(&fs::read_to_string(path).unwrap()) {
            programs.insert((text, path.clone()));
        }
    }
    let programs = programs.iter().skip(part).step_by(parts);
    programs
        .map(|(text, path)| compare(&path.to_string_lossy(), text))
        .sum()
}

#[test]
fn native_programs_of_src_keep_their_code() {
    let types = compare_embedded("src", 0, 2);
    println!("{types} types");
    assert!(types >= 10, "{types}");
}

#[test]
fn native_programs_of_tests_keep_their_code() {
    let types = compare_embedded("tests", 0, 4);
    println!("{types} types");
    assert!(types >= 10, "{types}");
}

#[test]
fn examples_keep_their_code() {
    let mut found = vec![];
    files(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("examples"),
        "tes",
        &mut found,
    );
    let compare = |path: &std::path::PathBuf| {
        compare(&path.to_string_lossy(), &fs::read_to_string(path).unwrap())
    };
    let types: usize = found.iter().map(compare).sum();
    println!("{types} types");
    assert!(types >= 10, "{types}");
}

/// Parameters and local functions, against the same program without types. The
/// linker takes them out, so even the columns are the same.
#[test]
fn parameters_and_functions_keep_the_code() {
    for text in [
        "main(xs: Seq Int) → Int ← fold((t: Int, x: Int) ↦ t + x, 0, xs)",
        "main(xs: Seq (Int, Int)) → Seq Int ← map(((a, b): (Int, Int)) ↦ a × b, xs)",
        "main(n: Int, k: Int) → Bool ←\n  free(j: Int) → Bool ← j < n + k\n  free(3) and free(k)",
        "main(n: Int) → Int ←\n  add : Int → Int ← x ↦ x + n\n  add(add(1))",
        // Nothing calls these, so they are checked apart from the program.
        "main(n: Int) → Int ←\n  f(x: Int, s: String) → Int ← quotient(x, length(s)) + n\n  g ← (x: Int) ↦ f(x, \"\")\n  n + 1",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let path = root.join("main.tes");
        let mut found = [text.into(), crate::modules::without_local_types(text)]
            .into_iter()
            .map(|text: std::borrow::Cow<'_, str>| {
                fs::write(&path, text.as_bytes()).unwrap();
                ssa(&path, &root).unwrap_or_else(|| panic!("no native code: {text}"))
            });
        let (typed, plain) = (found.next().unwrap(), found.next().unwrap());
        assert_eq!(typed, plain, "{text}");
    }
}

#[test]
fn types_complete_a_value_as_a_signature_does() {
    for body in [
        "x : F64 ← 3\n  y : F64 ← x × x\n  length([y])",
        "m : I64 ← length([1, 2])\n  k : I64 ← 3\n  toInt(m + k)",
        "p : (I64, Seq Int) ← (1, [])\n  length(p.1)",
        "xs : Seq I64 ← [1, 2]\n  toInt(sum(xs))",
        "x : U8 ← 3\n  f(y: U8) → U8 ← y + 1\n  toInt(f(x))",
        "x : I64 ← 3\n  y ← x\n  z : I64 ← y\n  toInt(x + z)",
        "x : F64 ← 3\n  y ← x\n  f(z: F64) → F64 ← z × y\n  length([f(x)])",
        "start : Map String Int ← mapFromEntries([])\n  counts ← fold((m, w) ↦ mapInsert(w, 1, m), start, [\"a\"])\n  length(mapEntries(counts))",
        "best : Option Int ← None()\n  best → getOr(3)",
        "xs : Seq Int ←\n    ys : Seq Int ← []\n    ys\n  length(xs)",
        "x: Int ← 1\n  _ : Int ← 2\n  x",
    ] {
        let text = format!("main() → Int ←\n  {body}");
        assert_eq!(program(&text), Ok(()), "{text}");
    }
}

/// A body that nothing calls is checked with the types of its parameters, and
/// left alone if one of them is open.
#[test]
fn bodies_without_a_call_can_be_right() {
    for body in [
        "f(x: Int) → Int ← quotient(1, x) + [1, 2][x]",
        "f(x: Int, (a, b): (Int, String), m: Map Int F64) → Option Int ←\n    s : Seq Int ← [a, length(b), quotient(3, x)]\n    Some(s[0])",
        "f ← (x: F64, y: I64) ↦ (x + 1, y + 1)",
        "f(t: Option Int) → Result Int String ← match t\n    Some(q) → Ok(q)\n    None() → Err(\"\")",
        "f(v: Vec Int _) → String ← v[0]",
        "f(k: (Int → Int)) → String ← k(1)",
    ] {
        let text = format!("main() → Int ←\n  {body}\n  1");
        assert_eq!(program(&text), Ok(()), "{text}");
    }
}

#[test]
fn a_wrong_type_has_one_message() {
    for (body, expected) in [
        (
            // As on a constant.
            "p : (F64, Int) ← (1, 2)\n  p.1",
            ": 'p' is declared (F64, Int), but its value is (Int, Int)",
        ),
        (
            "x : String ← 3\n  x + 1",
            ": 'x' is declared String, but its value is Int",
        ),
        (
            "xs : Seq Int ← [1.5]\n  1",
            ": 'xs' is declared Seq Int, but its value is Vec F64 1",
        ),
        (
            "n ← length([1])\n  m : I64 ← n\n  1",
            ": 'm' is declared I64, but its value is Int; write toI64(…)",
        ),
        (
            "n ← 3\n  m : F64 ← n\n  1",
            ": 'm' is declared F64, but its value is Int",
        ),
        (
            "n ← 3\n  m : U8 ← n\n  1",
            ": 'm' is declared U8, but its value is Int; write toU8(…)",
        ),
        (
            "x : I64 ← 3\n  f(y: Int) → Int ← y\n  f(x)",
            ": 'y' is declared Int, but it gets I64; write toInt(…)",
        ),
        (
            "x : U8 ← 300\n  1",
            ": 'x' is declared U8, but its value is Int; 300 does not fit U8",
        ),
        (
            "x : F64 ← length([1])\n  1",
            ": 'x' is declared F64, but its value is Int",
        ),
        (
            "map((x: String) ↦ x, [1])\n    → length",
            ": 'x' is declared String, but it gets Int",
        ),
        (
            "f(x: Int) → String ← x\n  f(1)",
            ": the result of 'f' is declared String, but it is Int",
        ),
        (
            "f(x: String) → Int ← 1\n  f(1)",
            ": 'x' is declared String, but it gets Int",
        ),
        (
            "f : String → Int ← x ↦ 1\n  f(1)",
            ": argument 1 of 'f' is declared String, but it gets Int",
        ),
        // Nothing calls the next ones.
        (
            "f(x: Int) → String ← x\n  1",
            ": the result of 'f' is declared String, but it is Int",
        ),
        (
            "f() → String ← 1\n  1",
            ": the result of 'f' is declared String, but it is Int",
        ),
        (
            "f ← (x: Int) ↦ x + \"a\"\n  1",
            ": add needs numbers, got Int and String",
        ),
        (
            "f : Int → Int ← x ↦ x + \"a\"\n  1",
            ": add needs numbers, got Int and String",
        ),
        (
            "f(x: Int) → Int ←\n    g(y: Int) → String ← y\n    x\n  1",
            ": the result of 'g' is declared String, but it is Int",
        ),
        ("x : Missing ← 1\n  x", ":2:7: unknown name 'Missing'"),
    ] {
        let text = format!("main() → Int ←\n  {body}");
        let error = program(&text).expect_err(&text);
        assert!(error.contains(expected), "{text}\n{error}");
        assert!(error.matches("is declared").count() <= 1, "{error}");
    }
}
