//! What GUIDE.md and the capability matrix say about native builds is tried here,
//! so that a program which starts to build also changes the documents.
#![cfg(all(
    feature = "native-images",
    target_os = "linux",
    target_env = "gnu",
    target_arch = "x86_64"
))]

#[path = "support/packaged.rs"]
mod packaged;

use serde_json::Value;
use std::{fs, path::Path, process::Command};

const GUIDE: &str = include_str!("../GUIDE.md");
const MATRIX: &str = include_str!("../notes/language/capability-matrix.md");
const FIXTURES: &str = include_str!("fixtures/backends/matrix.json");

/// Whether it succeeds, and both outputs.
fn tessera(args: &[&str]) -> (bool, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args(args)
        .output()
        .unwrap();
    let text = [output.stdout, output.stderr].concat();
    (output.status.success(), String::from_utf8(text).unwrap())
}

fn cells(line: &str) -> Vec<&str> {
    let line = line.trim().trim_matches('|');
    line.split(" | ").map(str::trim).collect()
}

/// `; ` starts a new line, which is indented unless it starts a definition. More
/// spaces indent it further.
fn program(cell: &str) -> String {
    let mut source = String::new();
    for line in cell.trim_matches('`').split("; ") {
        let word = line.split(['(', ' ']).next().unwrap();
        let named = line[word.len()..].starts_with('(') && (line.contains('←') || word == "main");
        let top = matches!(word, "use" | "type" | "pub") || named;
        source += &format!("{}{line}\n", if top { "" } else { "  " });
    }
    source
}

/// Check the items on several threads, and report every failure.
fn each<T: Sync>(items: &[T], check: impl Fn(&T, &Path) -> Option<String> + Sync) {
    let wrong = packaged::spread(items, 8, |item| {
        let dir = tempfile::tempdir().unwrap();
        check(item, dir.path())
    });
    let wrong: Vec<_> = wrong.into_iter().flatten().collect();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn native_builds_refuse_what_the_guide_says() {
    let heading = "### What native builds refuse\n";
    let (_, section) = GUIDE.split_once(heading).unwrap();
    let lines = section.lines().skip_while(|line| !line.starts_with("|---"));
    let rows: Vec<_> = (lines.skip(1).take_while(|line| line.starts_with('|')))
        .map(cells)
        .collect();
    assert!(rows.len() > 5, "{rows:?}");
    each(&rows, |row, dir| {
        let [what, code, name] = row[..] else {
            panic!("{row:?}")
        };
        let source = program(code);
        let (file, out) = (dir.join("p.tes"), dir.join("out"));
        fs::write(&file, &source).unwrap();
        let (file, output) = (file.to_str().unwrap(), out.to_str().unwrap());
        let (runs, said) = tessera(&["check", file, "--no-lean"]);
        if !runs {
            return Some(format!("{what}: the example is wrong\n{said}\n{source}"));
        }
        let (built, said) = tessera(&["build", file, "-o", output]);
        if built {
            return Some(format!(
                "{what}: this builds now, so correct '{}' in GUIDE.md and the text that links to it\n{source}",
                heading.trim()
            ));
        }
        let named = said.contains(&format!("'{}'", name.trim_matches('`')));
        (!named || out.exists()).then(|| format!("{what}: expected {name}, got\n{said}"))
    });
}

/// `A` in a column "CPU build" means that the fixture of that row builds. A debug
/// build of `tessera` needs up to half a minute for these.
const LARGE: [&str; 2] = ["billing_recovery", "http_queue_machine"];

#[test]
fn the_capability_matrix_says_what_builds() {
    matrix(|name| !LARGE.contains(&name));
}

#[test]
#[ignore = "slow"]
fn the_capability_matrix_says_which_large_programs_build() {
    matrix(|name| LARGE.contains(&name));
}

fn matrix(chosen: impl Fn(&str) -> bool) {
    let fixtures: Value = serde_json::from_str(FIXTURES).unwrap();
    let (mut column, mut rows) = (None, vec![]);
    for (number, line) in (1..).zip(MATRIX.lines()) {
        if !line.starts_with('|') {
            column = None;
            continue;
        }
        let cells = cells(line);
        if let Some(at) = cells.iter().position(|cell| *cell == "CPU build") {
            column = Some(at);
        } else if let Some(at) = column
            && !line.starts_with("|---")
        {
            rows.push((number, cells[0].trim_matches('`'), cells[at]));
        }
    }
    assert!(rows.len() > 80, "{rows:?}");
    rows.retain(|(_, name, _)| chosen(name));
    each(&rows, |&(number, name, cell), dir| {
        let place = format!("capability-matrix.md:{number}: {name}");
        let Some(source) = fixtures[name]["source"].as_str() else {
            return Some(format!("{place} is not in matrix.json"));
        };
        let out = dir.join("out");
        let (built, said) = tessera(&["build", source, "-o", out.to_str().unwrap()]);
        (built != cell.starts_with('A')).then(|| {
            let result = if built { "it builds" } else { &said };
            format!("{place}: the CPU build cell is {cell}, but {result}")
        })
    });
}
