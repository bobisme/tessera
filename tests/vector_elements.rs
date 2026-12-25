//! An entry on a `Vec I64` keeps that type in every step (bn-9iso2).
use std::{fs, path::Path, process::Command};

fn cli(command: &str, entry: &Path, args: &[&str]) -> (bool, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .arg(command)
        .arg(entry)
        .args(args)
        .output()
        .unwrap();
    let text = [output.stdout, output.stderr].concat();
    (
        output.status.success(),
        String::from_utf8(text).unwrap().trim().into(),
    )
}

fn on(source: &str, input: &str, command: &str) -> (bool, String) {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("main.tes");
    let file = dir.path().join("input");
    fs::write(&entry, source).unwrap();
    fs::write(&file, input).unwrap();
    let args = [file.to_str().unwrap()];
    let args: &[&str] = if matches!(command, "run" | "inspect") {
        &args
    } else {
        &[]
    };
    cli(command, &entry, args)
}

/// The type of each step that `inspect` shows, without the length.
fn steps(source: &str, input: &str) -> Vec<String> {
    let (ran, text) = on(source, input, "inspect");
    assert!(ran, "{source}: {text}");
    text.lines()
        .filter(|line| line.starts_with('%'))
        .map(|line| {
            let ty = line.split(" : ").nth(1).unwrap();
            ty.split(['[', ' ']).next().unwrap().into()
        })
        .collect()
}

#[test]
fn inspect_names_the_element() {
    let body = "\n  t ← total(xs)\n  n ← length xs\n  d ← xs → sort → abs → lagDiff 1\n  ⟨ t: t\n    n: n\n    m: t ÷ n\n    d: d ⟩\n";
    for ty in ["Int", "I64"] {
        for length in ["n", "3"] {
            let source = format!(
                "total(ys) ← sum ys\nmain(xs) : Vec {ty} {length} → ⟨t: {ty} ∥ n: Int ∥ m: F64 ∥ d: Vec {ty} _⟩ ←{body}"
            );
            let found = steps(&source, "3 1 2");
            assert_eq!(found, [ty, ty, "Int", ty, ty, ty, "F64"], "{source}");
        }
        let source = format!("main(xs, ys) : Vec {ty} n × Vec {ty} n → Vec {ty} n ← xs + ys\n");
        assert_eq!(steps(&source, "1 2 3 4"), [ty; 3], "{source}");
    }
    let source = "main(xs) : Vec Int[0..9] n → Int ← sum(xs)\n";
    assert_eq!(steps(source, "1 2"), ["Int"; 2]);
}

#[test]
fn check_and_plan_name_the_element() {
    for ty in ["Int", "I64"] {
        let source = format!("main(xs) : Vec {ty} 3 → {ty} ← xs → abs → sum\n");
        let (_, text) = on(&source, "", "type");
        assert!(text.contains(&format!("%0 excludes {ty}.min")), "{text}");
        let (_, text) = on(&source, "", "plan");
        assert!(text.contains(&format!("→ sum : {ty} ")), "{text}");
    }
}

/// Arithmetic on lengths has the type of its use, as for single values.
#[test]
fn lengths_take_the_type_of_their_use() {
    for (signature, body, expected) in [
        (
            "Vec I64 n → I64",
            "length(xs) × length(xs)",
            vec!["I64", "Int", "Int", "I64"],
        ),
        (
            "Vec I64 n → Int",
            "length(xs) × length(xs)",
            vec!["I64", "Int", "Int", "Int"],
        ),
        (
            "Vec Int n → Int",
            "length(xs) × length(xs)",
            vec!["Int", "Int", "Int", "Int"],
        ),
        // The linked source has no signature for this one.
        (
            "Vec Int n → I64",
            "length(xs) × length(xs)",
            vec!["Int", "Int", "Int", "I64"],
        ),
        (
            "Vec Int 2 → I64",
            "length(xs) × length(xs)",
            vec!["Int", "Int", "Int", "I64"],
        ),
        (
            "Vec I64 n → I64",
            "sum(xs) + length(xs) × length(xs)",
            vec!["I64", "I64", "Int", "Int", "I64", "I64"],
        ),
    ] {
        let source = format!("main(xs) : {signature} ← {body}\n");
        assert_eq!(steps(&source, "1 2"), expected, "{source}");
    }
}

#[test]
fn one_number_is_not_both() {
    for element in ["I64", "Int"] {
        let source = format!(
            "main(xs) : Vec {element} n → ⟨a: I64 ∥ b: Int⟩ ←\n  n ← length(xs) × length(xs)\n  ⟨ a: n\n    b: n ⟩\n"
        );
        let (ran, text) = on(&source, "1 2", "run");
        assert!(
            !ran && text.contains("inferred ⟨a: I64 ∥ b: I64⟩; write toInt"),
            "{text}"
        );
        let (ran, text) = on(&source.replace("b: n ⟩", "b: toInt(n) ⟩"), "1 2", "run");
        assert!(ran && text.contains("⟨a: 4, b: 4⟩"), "{text}");
        // A length alone always fits.
        let (ran, text) = on(&source.replace(" × length(xs)", ""), "1 2", "run");
        assert!(ran && text.contains("⟨a: 2, b: 2⟩"), "{text}");
    }
}
