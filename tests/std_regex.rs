//! Searching text with regular expressions.
use std::{fs, path::Path, process::Command};

#[path = "std_regex/cases.rs"]
mod cases;

fn tessera(dir: &Path, args: &[&str]) -> (bool, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_tessera"))
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    let text = String::from_utf8([output.stdout, output.stderr].concat()).unwrap();
    (output.status.success(), text.trim().into())
}

fn run(body: &str, input: &str) -> (bool, String) {
    run_with(body, input, &[])
}

fn run_with(body: &str, input: &str, options: &[&str]) -> (bool, String) {
    let dir = tempfile::tempdir().unwrap();
    let source = format!(
        "use std.regex as r\n\nmain(s: String) → String ←\n  found ← {body}\n  f\"{{found}}\"\n"
    );
    fs::write(dir.path().join("main.tes"), source).unwrap();
    let input = serde_json::to_string(&[input]).unwrap();
    fs::write(dir.path().join("input"), input).unwrap();
    let args = [&["run", "main.tes", "input"], options].concat();
    tessera(dir.path(), &args)
}

#[test]
fn searches() {
    for (body, input, expected) in [
        (r#"r.matches(s, "^[aeiou]")"#, "apple", "true"),
        (r#"r.matches(s, "^[aeiou]")"#, "pear", "false"),
        (r#"r.matches(s, "^\\d+$")"#, "12a", "false"),
        (r#"r.replace(s, "s+", "S")"#, "mississippi", "miSiSippi"),
        (r#"r.replace(s, "a", "$0")"#, "banana", "b$0n$0n$0"),
        (r#"r.replace(s, "x", "y")"#, "", ""),
        (r#"r.replace(s, "x*", "-")"#, "abc", "-a-b-c-"),
        (r#"r.replace(s, "é+", "e")"#, "éé→é", "e→e"),
        (
            r#"r.replaceWith(s, "(\\w+)@(\\w+)", m ↦ f"{r.group(m, 2)} at {r.group(m, 1)}")"#,
            "a@b, c@d!",
            "b at a, d at c!",
        ),
        (r#"r.replaceWith(s, "z", m ↦ m.text)"#, "abc", "abc"),
        (
            r#"r.split(s, " *, *")"#,
            "a , b,,c",
            r#"["a", "b", "", "c"]"#,
        ),
        (r#"r.split(s, ",")"#, "", r#"[""]"#),
        (
            r#"r.find(s, "b(x)?(c)")"#,
            "ébc",
            r#"Some(⟨text: "bc" ∥ start: 2 ∥ end: 4 ∥ groups: [None, Some("c")]⟩)"#,
        ),
        (r#"r.find(s, "q")"#, "abc", "None"),
        (
            r#"map(m ↦ m.text, r.findAll(s, "[a-z]+|[0-9]+"))"#,
            "1.20rc3",
            r#"["1", "20", "rc", "3"]"#,
        ),
        (
            r#"r.group(getOr(r.find(s, "b(x)?"), ⟨text: "" ∥ start: 0 ∥ end: 0 ∥ groups: [None()]⟩), 1)"#,
            "abc",
            "",
        ),
    ] {
        let expected = format!("⟨result: {}⟩", serde_json::to_string(expected).unwrap());
        assert_eq!(run(body, input), (true, expected), "{body}");
    }
}

#[test]
fn refuses_an_invalid_pattern() {
    let (ok, text) = run(r#"r.matches(s, "a(b")"#, "ab");
    assert!(!ok, "{text}");
    assert!(
        text.contains("invalid regular expression \"a(b\": unclosed group"),
        "{text}"
    );
    let (_, record) = run_with(r#"r.matches(s, "a(b")"#, "ab", &["--json"]);
    assert!(record.contains(r#""class":"precondition""#), "{record}");
}

#[test]
fn compiles_the_most_deeply_nested_pattern() {
    // Of 7,201 ways to nest, this one needs the most stack.
    let pattern = format!("{}é{}", "(?:x|".repeat(62), "y)?".repeat(62));
    let text = format!("é{}", "y".repeat(62));
    let found = run(&format!("r.matches(s, \"^{pattern}$\")"), &text);
    assert_eq!(found, (true, "⟨result: \"true\"⟩".into()));
    let (ok, text) = run(&format!("r.matches(s, \"((({pattern})))\")"), "é");
    assert!(!ok, "{text}");
    let limit = "exceed the maximum number of nested parentheses/brackets (250)";
    assert!(text.contains(limit), "{text}");
}

#[test]
fn agrees_with_the_cases_of_the_crate() {
    let cases = cases::read();
    // Another number means that the cases are read in another way.
    let counts = [cases.all.len(), cases.first.len(), cases.refused.len()];
    assert_eq!(counts, [477, 363, 5]);
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("input"), cases.input()).unwrap();
    let program = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/regex-1.13.2/matches.tes"
    );
    let (ok, shown) = tessera(dir.path(), &["run", program, "input"]);
    assert!(ok, "{shown}");
    let shown = shown.strip_prefix("⟨result: \"").unwrap();
    cases.check(&cases::unescaped(shown.strip_suffix("\"⟩").unwrap()));
    for pattern in cases.refused {
        let body = format!("r.matches(s, {})", serde_json::json!(pattern));
        let (ok, text) = run(&body, "a");
        assert!(!ok, "{pattern}: {text}");
        assert!(
            text.contains("invalid regular expression"),
            "{pattern}: {text}"
        );
    }
}

/// `run` and native programs compile the same source, so they agree if they also
/// have the same crates with the same features.
#[test]
fn native_programs_have_the_same_version_of_the_crate() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let read = |file: &str| -> toml::Table {
        let text = fs::read_to_string(root.join(file)).unwrap();
        text.parse().unwrap()
    };
    let locks = ["Cargo.lock", "runtime/native_cpu/Cargo.lock"].map(read);
    let packages = [&locks[0], &locks[1]].map(|lock| lock["package"].as_array().unwrap());
    for name in [
        "regex",
        "regex-automata",
        "regex-syntax",
        "aho-corasick",
        "memchr",
    ] {
        let [ours, theirs] = packages.map(|packages| {
            let mut of = packages.clone();
            of.retain(|it| it["name"].as_str() == Some(name));
            assert_eq!(of.len(), 1, "{name}");
            ["version", "checksum"].map(|key| of[0][key].clone())
        });
        assert_eq!(ours, theirs, "{name}");
    }
    // Another user of these could turn on features of its own.
    for packages in packages {
        for package in packages {
            let name = package["name"].as_str().unwrap();
            let uses = package.get("dependencies").and_then(|it| it.as_array());
            for used in uses.into_iter().flatten() {
                let used = used.as_str().unwrap();
                let inner = ["regex-automata", "regex-syntax", "aho-corasick"].contains(&used);
                assert!(!inner || name.starts_with("regex"), "{name} uses {used}");
                let ours = ["tessera", "tessera-native-launcher"].contains(&name);
                assert!(used != "regex" || ours, "{name} uses {used}");
            }
        }
    }
    let [ours, theirs] = ["Cargo.toml", "runtime/native_cpu/Cargo.toml"].map(read);
    let version = ours["dependencies"]["regex"].as_str().unwrap();
    let theirs = theirs["dependencies"]["regex"].as_table().unwrap();
    assert_eq!(theirs["version"].as_str(), Some(version));
    let keys: Vec<_> = theirs.keys().collect();
    assert_eq!(keys, ["optional", "version"], "the default features");
    // The test cases belong to a version too.
    let version = version.trim_start_matches('=');
    let cases = root.join(format!("tests/fixtures/regex-{version}/matches.tes"));
    assert!(cases.exists(), "{}", cases.display());
}

#[test]
fn a_hostile_pattern_takes_linear_time() {
    let start = std::time::Instant::now();
    let found = run(r#"r.matches(s, "^(a+)+$")"#, &("a".repeat(50_000) + "b"));
    assert_eq!(found, (true, "⟨result: \"false\"⟩".into()));
    assert!(start.elapsed().as_secs() < 20);
}
