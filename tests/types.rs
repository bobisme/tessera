use std::{fmt::Write, fs, process::Command};
use tessera::{composite::Workload, types::describe};

include!("support/typed.rs");

const HELPERS: &str = "identity(v) ← v
square(v) ← v²
apply(g, v) ← g(v)
twice(g, v) ← v → g → g
relay(h, v) ← v → apply(h, _)";

#[test]
fn documented_examples() {
    let mut blocks = include_str!("../TYPES.md")
        .split("```tessera\n")
        .skip(1)
        .map(|s| s.split("```").next().unwrap());
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("main.tes");
    fs::write(&path, blocks.next().unwrap()).unwrap();
    let counted = tessera::modules::Project::interface(&path)
        .unwrap()
        .link()
        .unwrap()
        .composite_program()
        .unwrap()
        .run_scalars(r#"[["a","b","a"]]"#, false);
    assert_eq!(counted.unwrap().0, "⟨result: 2⟩");
    fs::write(&path, blocks.next().unwrap()).unwrap();
    let linked = tessera::modules::Project::interface(&path)
        .unwrap()
        .link()
        .unwrap();
    assert!(linked.source.contains("Vec Int 256"));
    let mut snippets = blocks.map(|s| parse_typed(s).unwrap());
    let report = snippets.next().unwrap();
    assert_eq!(
        report.run(&[1, 2, 3, 4, 5, 6, 7, 8]).unwrap(),
        "⟨rows: [10, 26], power: 204⟩"
    );
    assert_eq!(
        snippets.next().unwrap().run(&[255]).unwrap(),
        "⟨result: 256⟩"
    );
    let total = snippets.next().unwrap();
    assert_eq!(
        total.run_scalars("[4,5,[1,2]]", false).unwrap().0,
        "⟨result: 12⟩"
    );
    let digit = snippets.next().unwrap();
    assert_eq!(digit.run_scalars("47", false).unwrap().0, "⟨result: -1⟩");
    let first_two = snippets.next().unwrap();
    assert_eq!(
        first_two.run_scalars("[[1,2,3]]", false).unwrap().0,
        "⟨result: Ok([2, 3])⟩"
    );
    let reciprocal = snippets.next().unwrap();
    assert_eq!(reciprocal.run_scalars("0", false).unwrap().0, "⟨result: 0⟩");
    let block = snippets.next().unwrap();
    assert_eq!(
        block.run_scalars("9", false).unwrap().0,
        r#"⟨result: "large"⟩"#
    );
    assert_eq!(
        block.run_scalars("3", false).unwrap().0,
        r#"⟨result: "3!"⟩"#
    );
    let area = snippets.next().unwrap();
    assert_eq!(area.run_scalars("2", false).unwrap().0, "⟨result: 8⟩");
    assert_eq!(
        snippets.next().unwrap().run(&[1, 2, 3]).unwrap(),
        "⟨fourth: [1, 16, 81], meanSquared: 4⟩"
    );
}

#[test]
fn scalar_helpers_accept_data_arguments_and_keep_piped_callbacks() {
    let program = parse_typed(
        "f : Int → Int\n\
         apply(g, x) ← g(x)\n\
         square(x) ← x × x\n\
         add(x, y) ← x + y\n\
         f(x) ← add(2, x → apply(square)) → add(3)",
    )
    .unwrap();
    assert_eq!(program.run_scalars("4", false).unwrap().0, "⟨result: 21⟩");
}

#[test]
fn typed_programs() {
    let work = tempfile::tempdir().unwrap();
    let mut main = String::new();
    let mut cases = vec![];
    for (i, row) in include_str!("../corpus/types.txt").lines().enumerate() {
        let [name, sig, body] = row.split('\t').collect::<Vec<_>>().try_into().unwrap();
        let src = format!(
            "report : {sig}\n{HELPERS}\nreport(x) ←\n  {}",
            body.replace("; ", "\n  ")
        );
        let p = parse_typed(&src).unwrap_or_else(|e| panic!("{src}: {e}"));
        describe(&src).unwrap();
        let mut code = p.rust().unwrap();
        writeln!(code, "#[test] fn compare_{name}(){{").unwrap();
        for xs in [
            vec![3, 1, 4, 1, 5, 9, 2, 6],
            vec![],
            vec![0; 8],
            vec![1; 7],
            vec![-1; 8],
            vec![256; 8],
            vec![i64::MAX; 8],
            vec![i64::MIN; 8],
        ] {
            let exact = p.reference(&xs).ok();
            if xs.first() == Some(&3) {
                assert!(exact.is_some(), "{src}")
            }
            assert_eq!(p.run(&xs).ok(), exact, "{src}");
            // Generated Rust stops where an I64 does.
            let words = parse_typed(&src.replace("Int", "I64"));
            let expected = words.map_or(exact, |words| words.reference(&xs).ok());
            writeln!(code, "assert_eq!(kernel(&{xs:?}).as_deref(),{expected:?});").unwrap();
        }
        code.push('}');
        fs::write(work.path().join(format!("m{i}.rs")), code).unwrap();
        writeln!(main, "mod m{i};").unwrap();
        cases.push(name);
    }
    cases.sort();
    cases.dedup();
    assert_eq!(cases.len(), 50);
    fs::write(work.path().join("corpus.rs"), main).unwrap();
    assert!(
        Command::new("rustc")
            .current_dir(work.path())
            .args(["--edition=2024", "--test", "-O", "-Awarnings", "corpus.rs"])
            .status()
            .unwrap()
            .success()
    );
    assert!(
        Command::new(work.path().join("corpus"))
            .status()
            .unwrap()
            .success()
    );
}

#[test]
fn failures() {
    for (src, why) in [
        (
            "f : Vec Int 4 → Vec Int 4\nf(x) ← x → lagDiff 1",
            "inferred Vec Int 3",
        ),
        ("f : Vec Int n → Vec Int n\nf(x) ← x → positive", "inferred"),
        ("f : Vec Int n → Vec Int[0..255] n\nf(x) ← x", "inferred"),
        (
            "f : Vec Int 8 → Vec Int _\nf(x) ← (x → take 2) + (x → take 3)",
            "incompatible lengths",
        ),
        (
            "f : Vec Int 2 → Vec Int 3\nf(x) ← x → take 3",
            "cannot take",
        ),
        (
            "f : Vec Int 0 → F64\nf(x) ← sum x ÷ length x",
            "division by zero",
        ),
        ("g : Vec Int n → Int\nf(x) ← sum x", "entry"),
        ("f(x) ←\n  p ← pair(x,sum(x))\n  p.third", "no field"),
        (
            "f(x) ←\n  v ← some(x)\n  getOr(v,length(x))",
            "incompatible Option",
        ),
        (
            "apply(g,x) ← g(x)\nf(x) ← x → apply(missing, _)",
            "unknown binding missing",
        ),
        (
            "twice(g,x) ← x → g → g\nf(x) ← x → twice(sum, _)",
            "expects Vector",
        ),
    ] {
        let err = describe(src).unwrap_err();
        assert!(err.contains(why), "{src}: {err}");
    }
}
#[test]
fn guards() {
    let compact = parse_typed(
        "f : Vec Int[100..163] n → Int\nf(x) ← x → frequencies → keysByCount(desc) → length",
    )
    .unwrap();
    assert!(compact.explain().contains("cardinality ≤ min(n,64)"));
    assert_eq!(compact.run(&[100, 163, 100]).unwrap(), "⟨result: 2⟩");
    assert!(compact.run(&[100, 164]).is_err());
    assert!(describe("f : Vec Int[10..1] n → Int\nf(x) ← sum x").is_err());
    assert!(describe("f : Vec Int[0..255] 2 → Int[0..255]\nf(x) ← sum x").is_err());
    let src = include_str!("../examples/bytes.tes");
    let p = parse_typed(src).unwrap();
    assert!(p.explain().contains("fused with sum"));
    assert_eq!(p.run(&[0, 255]).unwrap(), "⟨result: 255⟩");
    assert!(p.inspect(&[-1]).is_err());
    let mut live = p.live(
        vec![1, 2],
        Workload {
            reads: 1000,
            edits: 1,
            bytes: 4096,
        },
    );
    assert!(live.replace(0, 256).is_err());
    assert_eq!(live.values().unwrap(), "⟨result: 3⟩");
    assert!(
        describe(&typed(include_str!("../examples/typed-mean.tes")))
            .unwrap()
            .contains("n > 0")
    );
    let dynamic = parse_typed("f : Vec Int n → Vec Int n\nf(x) ← x + (x → positive)").unwrap();
    assert!(dynamic.run(&[-1, 2]).is_err());
}

#[test]
#[ignore = "requires Lean 4.36.0"]
fn lean() {
    let file = "verification/Types.lean";
    assert!(Command::new("lean").arg(file).status().unwrap().success());
    let src = fs::read_to_string(file).unwrap();
    let bad = src.replace("some (n - k)", "some (n + k)");
    assert_ne!(src, bad);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Bad.lean");
    fs::write(&path, bad).unwrap();
    let out = Command::new("lean").arg(path).output().unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("unsolved goals"));
}

/// Bounds that a type states are shown, also those of all 64-bit numbers. An
/// Int without bounds gets none from an operation that keeps its elements.
#[test]
fn the_bounds_of_64_bits_are_shown() {
    let all = "Int[-9223372036854775808..9223372036854775807]";
    for (source, shown) in [
        (format!("f(x: Vec {all} n) → Int ← sum(x)"), Some(all)),
        ("f(x: Vec Int n) → Int ← sum(x)".into(), None),
        (
            "f(x: Vec Int n) → Vec Int _ ← x → windowSum(1)".into(),
            None,
        ),
        ("f(x: Vec Int 1) → Vec Int 1 ← x → scanSum".into(), None),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("main.tes");
        std::fs::write(&file, format!("{source}\n")).unwrap();
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_tessera"))
            .arg("type")
            .arg(&file)
            .output()
            .unwrap();
        assert!(output.status.success(), "{source}: {output:?}");
        let text = String::from_utf8(output.stdout).unwrap();
        assert_eq!(text.contains("Int["), shown.is_some(), "{source}: {text}");
        assert!(shown.is_none_or(|shown| text.contains(shown)), "{text}");
    }
}
