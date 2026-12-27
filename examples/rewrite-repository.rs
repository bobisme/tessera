//! Give all programs of this repository their new forms (bn-3lzjl).
//!
//!   cargo run --example rewrite-repository             name the files that would change
//!   cargo run --example rewrite-repository -- --write  change them
//!
//! Reads the files that git tracks: programs, pages, and the strings of Rust tests. The
//! last line says how many files changed. A second run changes none. `--skipped` lists
//! each string with the notation of a program that is none, or that a mark keeps.
use std::{collections::BTreeMap, fs, process::Command};
use tessera::rewrite::{Left, Rewritten, Rule, places};

/// Records of what was run, other people's code, and pages about the new forms.
const ALONE: [&str; 5] = [
    "notes/investigations/",
    "notes/language/stable/",
    "notes/brainstorm.md",
    "third_party/",
    ".bones/",
];

/// Whether the strings of a Rust file are for tests. Those that the compiler writes or
/// prints are changed by hand.
fn tests(path: &str, text: &str) -> Option<usize> {
    let whole = path.starts_with("tests/")
        || path.starts_with("examples/")
        || path.contains("/tests/")
        || path.ends_with("tests.rs");
    if whole {
        return Some(0);
    }
    let module = text.find("#[cfg(test)]\nmod ")?;
    text[module..].contains(" {\n").then_some(module)
}

fn main() {
    let option = |name: &str| std::env::args().any(|argument| argument == name);
    let (write, list_skipped) = (option("--write"), option("--skipped"));
    let list = Command::new("git")
        .args(["ls-files", "-z"])
        .output()
        .unwrap();
    assert!(list.status.success());
    let list = String::from_utf8(list.stdout).unwrap();
    let mut sites = BTreeMap::<Rule, usize>::new();
    let (mut changed, mut unread, mut skipped_strings) = (0, 0, 0);
    // The programs before and after, and the Rust files, to look for patterns.
    let mut programs = BTreeMap::new();
    let mut rust = vec![];
    for path in list.split_terminator('\0') {
        if ALONE.iter().any(|start| path.starts_with(start)) {
            continue;
        }
        let Some((_, kind)) = path.rsplit_once('.') else {
            continue;
        };
        if !matches!(kind, "tes" | "md" | "mdx" | "rs") {
            continue;
        }
        let Ok(text) = fs::read_to_string(path) else {
            continue;
        };
        let new = match kind {
            "tes" => places::program(&text),
            "rs" => match tests(path, &text) {
                None => continue,
                Some(start) => {
                    let mut new = places::rust(&text[start..]);
                    new.text.insert_str(0, &text[..start]);
                    let before = text[..start].matches('\n').count();
                    let lines = new.left.iter_mut().chain(&mut new.skipped);
                    lines.for_each(|left| left.line += before);
                    Ok(new)
                }
            },
            _ => Ok(places::page(&text, "")),
        };
        let Rewritten {
            text: new,
            sites: here,
            left,
            skipped,
        } = match new {
            Ok(new) => new,
            Err(Left { line, why }) => {
                println!("{path}:{line}: not read: {why}");
                unread += 1;
                continue;
            }
        };
        for Left { line, why } in left {
            println!("{path}:{line}: left as it is: {why}");
        }
        skipped_strings += skipped.len();
        if list_skipped {
            for Left { line, why } in skipped {
                println!("{path}:{line}: skipped, {why}");
            }
        }
        for (rule, count) in here {
            *sites.entry(rule).or_default() += count;
        }
        if new != text {
            changed += 1;
            if write {
                fs::write(path, &new).unwrap();
            } else {
                println!("{path}");
            }
        }
        match kind {
            "tes" => drop(programs.insert(path, (text, new))),
            "rs" => rust.push((path, text, new)),
            _ => {}
        }
    }
    for (path, old, new) in &rust {
        let named = |program: &&str| {
            let name = program.rsplit('/').next().unwrap();
            old.contains(name)
        };
        let others: Vec<_> = programs
            .iter()
            .filter(|(program, _)| named(program))
            .map(|(_, (old, new))| (&**old, &**new))
            .collect();
        for Left { line, why } in places::lost_patterns(old, new, &others) {
            println!("{path}:{line}: look at this test, {why}");
        }
    }
    let verb = if write { "changed" } else { "would change" };
    println!("{skipped_strings} strings skipped");
    println!("{changed} files {verb}, {unread} not read, places by rule: {sites:?}");
}
